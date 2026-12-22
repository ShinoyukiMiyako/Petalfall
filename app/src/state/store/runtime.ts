import { ACTION_ERROR, BOOT_SLICE_ERROR, TOAST_COPY } from "../../copy/flows";
import { instanceFromDto, settingsFromDto, taskFromRecord } from "../../domain/adapt";
import { INSTANCE_RESCAN_MIN_MS } from "../../domain/limits";
import type { Task } from "../../domain/types";
import * as accountsIpc from "../../ipc/accounts";
import type { UnlistenFn } from "../../ipc/bridge";
import * as configIpc from "../../ipc/config";
import { type IpcError, isIpcError } from "../../ipc/errors";
import * as instancesIpc from "../../ipc/instances";
import type { InstanceDto } from "../../ipc/instances";
import * as launchIpc from "../../ipc/launch";
import * as packGateIpc from "../../ipc/pack-gate";
import * as pluginsIpc from "../../ipc/plugins";
import { isFirstRun } from "../../ipc/system";
import * as tasksIpc from "../../ipc/tasks";
import { describeError, gameDirDataRejectionOf } from "../errors";
import type { NetworkMonitor } from "../online";
import { invalidate as invalidateResources, resources } from "../resource";
import { batchRetryable, exportDestination, isActiveTask, restoreJournal, trimHistory, type CompositeProgress } from "../tasks";
import { expireToasts, nextToastDeadline, pushToast, type ToastAction, type ToastTone } from "../toasts";
import type { Slice, SliceStatus, RawState, LauncherState, LauncherActions } from "./types";
import { createInstanceState } from "./instance-state";
import { createAccountSettings, createAccountActions, createSettingsActions } from "./account-settings";
import { createInstanceActions } from "./instances";
import { createResourceActions } from "./resources";
import { createLaunch, createLaunchActions } from "./launch";
import { createEvents } from "./events";
import { createTaskQueue, createTaskActions } from "./task-queue";
import { createTaskResults } from "./task-results";

/** load_task_journal 在日志文件损坏或版本不符时的错误码。 */
const TASK_JOURNAL_INVALID_CODE = "task_journal_invalid";

/** 两个错误是不是游戏目录的同一个数据格式拒绝：错误码相同，detail 也相同。 */
function sameRejection(a: Error, b: Error): boolean {
  const x = gameDirDataRejectionOf(a);
  const y = gameDirDataRejectionOf(b);
  // 同一种拒绝的 detail 由同一个解析函数按固定键序造出，序列化后可以直接比
  return x !== null && y !== null && x.kind === y.kind && JSON.stringify(x.detail) === JSON.stringify(y.detail);
}

/** 读到列表时，出错的实例切片回到就绪（目录因数据格式打不开之后换了目录、或记号修好了）；加载中由 loadSlice 收尾，不动。 */
function readyAgain(raw: RawState): Partial<RawState> {
  return raw.status.instances.kind === "error" ? { status: { ...raw.status, instances: { kind: "ready" } } } : {};
}

/**
 * 动作失败时旁听一下错误（原样抛给调用方）：联网状态据此判断要不要探测连通性。
 * 动作内部互相调用走的是未包装的那一份，同一个错误不会被记两遍。
 */
function observeFailures(actions: LauncherActions, observe: (error: unknown) => void): LauncherActions {
  const wrapped: Record<string, unknown> = {};
  for (const [name, fn] of Object.entries(actions) as [string, (...args: unknown[]) => unknown][]) {
    wrapped[name] = (...args: unknown[]) => {
      let result: unknown;
      try {
        result = fn(...args);
      } catch (error) {
        observe(error);
        throw error;
      }
      if (result instanceof Promise) {
        return result.catch((error: unknown) => {
          observe(error);
          throw error;
        });
      }
      return result;
    };
  }
  return wrapped as unknown as LauncherActions;
}

/** 每个启动器独立持有订阅、计时器和任务上下文。各组动作共用同一份状态，组装完成后统一观察失败。 */
export class StoreRuntime {
  private started = false;
  private booted = false;
  private unlisteners: UnlistenFn[] = [];
  disposed = false;
  private subscriptionGen = 0;

  private toastTimer: ReturnType<typeof setTimeout> | null = null;
  /** 已结束（stopped）的会话各自的停留计时，按会话 id 记（见 scheduleLingers）。 */
  readonly lingerTimers = new Map<string, ReturnType<typeof setTimeout>>();
  deviceTimer: ReturnType<typeof setTimeout> | null = null;
  journalTimer: ReturnType<typeof setTimeout> | null = null;
  private lastScanAt = 0;
  /** 实例重扫的发出序号与已采纳的最晚序号（见 fetchInstances）。 */
  scanIssued = 0;
  scanApplied = 0;
  /** 重扫又撞上的、实例库已经原位说着的同一个数据格式拒绝（见 adoptScanRefusal）：report 不再为它们发通知。 */
  private readonly repeatedRefusals = new WeakSet<IpcError>();
  /** 全局设置与侧栏固定读取的发出序号与已采纳的最晚序号（见 fetchSettings、fetchPins）。 */
  settingsIssued = 0;
  settingsApplied = 0;
  pinsIssued = 0;
  pinsApplied = 0;
  /**
   * 最近一次写入的当前实例，以及写入发出时设置读取已发出到第几次（见 selectInstance、fetchSettings）。
   * 写入没有返回整份配置，晚到的旧读取不能整份丢掉（里面可能有改设置之后读到的别的字段），只把当前实例按写入改正。
   */
  selectionWrite: { id: string; readsIssued: number } | null = null;
  /** 这次运行里落盘过的改名，按先后：等着 IPC 的流程把手里的 id 跟到现在的名字（见 renamedSince）。 */
  readonly renames: { from: string; to: string }[] = [];
  /**
   * 任务日志读没读出来。unread 期间（首查进行中，或读失败、还可能读出来）不写回：写回会用内存里的表覆盖那份没读到的历史。
   * invalid 是文件损坏或版本不符，内容本来就救不回来，照常写回，免得任务表从此再也存不下来。
   */
  journalState: "unread" | "read" | "invalid" = "unread";
  /** 最近一次写任务日志用的序号；读到日志后从盘上那份的序号之后接着编（见 saveJournal）。 */
  journalSeq = 0;
  /** 运行中组合任务的进度游标（按 attemptTaskId）：它的下载进度按整体折算，见 CompositeProgress。 */
  readonly composites = new Map<string, CompositeProgress>();
  /**
   * 实例正在被删除、完成后不再落地的任务（任务 id）。删除前取消它们，但取消可能没赶上：任务在取消宽限期内照常做完时，
   * 写封面、写固定、弹「已就绪」都是对一个马上要删掉的实例做的，提示也会和结果对不上。
   */
  readonly discardLanding = new Set<string>();
  /** 首次读取实例列表后触发一次后台预取；整个运行期只触发一次。 */
  private packPrefetched = false;
  /** 正在检查的实例对应的启动上下文，供「跳过检查」立刻切换为本地核对。 */
  readonly packCheckContext = new Map<string, { accountUuid: string; quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean }>();
  /** 正在展示门禁卡或执行门禁后续动作的实例集合，防止等待期间同实例重入启动。 */
  readonly packGatePending = new Set<string>();

  readonly actions: LauncherActions;
  private unobserveResources: (() => void) | null = null;

  readonly instances = createInstanceState(this);
  readonly events = createEvents(this);
  readonly queue = createTaskQueue(this);
  readonly results = createTaskResults(this);
  readonly launch = createLaunch(this);
  readonly account = createAccountSettings(this);

  constructor(
    readonly net: NetworkMonitor,
    private readonly read: () => RawState,
    readonly set: (patch: Partial<RawState> | ((raw: RawState) => Partial<RawState>)) => void,
    readonly getState: () => LauncherState,
    readonly subscribe: (listener: () => void) => () => void,
    private readonly journalTask: (task: Task) => Task,
    readonly cancelledError: () => IpcError,
    readonly deviceTimeoutMessage: () => string,
  ) {
    const actions: LauncherActions = {
      ...createAccountActions(this),
      ...createInstanceActions(this),
      ...createLaunchActions(this),
      ...createResourceActions(this),
      ...createTaskActions(this),
      ...createSettingsActions(this),
    };
    this.actions = observeFailures(actions, (error) => this.net.reportFailure(error));
  }

  get raw(): RawState {
    return this.read();
  }

  // ---------------------------------------------------------------- 生命周期

  start(): void {
    if (this.started) return;
    this.started = true;
    this.disposed = false;
    const gen = ++this.subscriptionGen;
    const subscriptions = [
      tasksIpc.onCoreEvent((e) => this.events.onCoreEvent(e)),
      accountsIpc.onDeviceCode((code) => this.events.onDeviceCode(code)),
      accountsIpc.onAccountChanged((e) => this.events.onAccountChanged(e)),
      launchIpc.onLaunchPhase((e) => this.events.onLaunchPhase(e)),
      launchIpc.onGameLog((e) => this.events.onGameLog(e)),
      launchIpc.onGameExit((e) => this.events.onGameExit(e)),
      launchIpc.onWorldBackup((e) => this.events.onWorldBackup(e)),
      pluginsIpc.onPluginEvent((e) => this.events.onPluginEvent(e)),
    ];
    for (const sub of subscriptions) {
      sub.then(
        (unlisten) => {
          if (this.disposed || gen !== this.subscriptionGen) unlisten();
          else this.unlisteners.push(unlisten);
        },
        (error: unknown) => this.report(ACTION_ERROR.subscribe, error),
      );
    }
    window.addEventListener("focus", this.onWindowFocus);
    this.net.start({ onRecovered: () => this.onNetworkRecovered(), onProbeError: (error) => this.report(ACTION_ERROR.probeNetwork, error) });
    this.unobserveResources = resources.observeErrors((error) => this.net.reportFailure(error));
    void Promise.allSettled(subscriptions).then(() => {
      // 先订阅再首查：首查期间到达的事件不会漏掉
      if (this.booted || this.disposed || gen !== this.subscriptionGen) return;
      this.booted = true;
      void this.boot();
    });
  }

  stop(): void {
    this.started = false;
    this.disposed = true;
    for (const unlisten of this.unlisteners) unlisten();
    this.unlisteners = [];
    window.removeEventListener("focus", this.onWindowFocus);
    this.net.stop();
    if (this.unobserveResources !== null) this.unobserveResources();
    this.unobserveResources = null;
    for (const timer of [this.toastTimer, this.deviceTimer, ...this.lingerTimers.values()]) if (timer !== null) clearTimeout(timer);
    this.toastTimer = null;
    this.lingerTimers.clear();
    this.deviceTimer = null;
  }

  private async boot(): Promise<void> {
    await Promise.all([
      this.loadSlice("settings"),
      this.loadSlice("accounts"),
      this.loadSlice("instances"),
      this.loadSlice("pins"),
      this.loadSlice("tasks"),
      this.loadSlice("firstRun"),
      this.events.recoverRunningGame(),
    ]);
  }

  private setStatus(slice: Slice, status: SliceStatus): void {
    this.set((raw) => ({ status: { ...raw.status, [slice]: status } }));
  }

  /** 加载一个切片；失败记进该切片的状态（页面原位呈现）并发一条通知，不往外抛。 */
  async loadSlice(slice: Slice): Promise<void> {
    this.setStatus(slice, { kind: "loading" });
    const loaders: Record<Slice, () => Promise<void>> = {
      settings: () => this.fetchSettings(),
      accounts: () => this.account.fetchAccounts(),
      instances: () => this.fetchInstances(),
      pins: () => this.fetchPins(),
      tasks: () => this.fetchJournal(),
      firstRun: async () => this.set({ firstRun: await isFirstRun() }),
    };
    await loaders[slice]().then(
      () => this.setStatus(slice, { kind: "ready" }),
      (raw: unknown) => {
        const error = raw instanceof Error ? raw : new Error(String(raw));
        this.setStatus(slice, { kind: "error", error });
        this.report(BOOT_SLICE_ERROR[slice], error);
      },
    );
  }

  /**
   * 读全局设置。启动加载、改设置、换游戏目录、删除与改名都会读，先发出的那次可能后回来，读到的是更早的配置，
   * 照单采纳会把当前实例等设置改回去：与实例重扫一样只采纳比已采纳的那次更晚发出的结果。
   */
  async fetchSettings(): Promise<void> {
    const seq = ++this.settingsIssued;
    const read = settingsFromDto(await configIpc.getConfig());
    if (seq <= this.settingsApplied) return;
    this.settingsApplied = seq;
    // 当前实例写入发出之前发出的读取可能读在写入之前
    const written = this.selectionWrite;
    const settings = written !== null && seq <= written.readsIssued ? { ...read, selectedVersion: written.id } : read;
    this.set({ settings });
  }

  /**
   * 重扫实例列表。几处会同时发起重扫（窗口获得焦点、游戏退出、任务落地、删除与改名），先发出的那次可能后回来：
   * 它读的是更早的盘面，照单采纳会让刚删掉的实例回到列表、刚改名的实例变回旧名。所以只采纳比已采纳的那次更晚发出的结果；
   * 晚到的旧结果丢掉，但 extra（撤占位项）照样套在已采纳的那份更新的列表上。被拒的结果同样参与排序（见 adoptScanRefusal）。
   */
  async fetchInstances(extra?: (raw: RawState) => Partial<RawState>): Promise<void> {
    const seq = ++this.scanIssued;
    const dtos: InstanceDto[] = await instancesIpc.listInstances().catch((error: unknown) => {
      this.adoptScanRefusal(seq, error);
      throw error;
    });
    const fresh = seq > this.scanApplied;
    if (fresh) {
      this.scanApplied = seq;
      this.lastScanAt = Date.now();
    }
    const scanned = fresh ? { scanned: dtos.map((dto) => instanceFromDto(dto, { pins: [], busyTaskInstanceIds: new Set() })) } : {};
    this.set((raw) => ({ ...scanned, ...(fresh ? readyAgain(raw) : {}), ...(extra === undefined ? {} : extra(raw)) }));
    if (fresh && !this.packPrefetched && !this.disposed) {
      this.packPrefetched = true;
      void packGateIpc.packGatePrefetch(null).catch((error: unknown) => {
        console.warn("预取整合包更新失败", error);
      });
    }
  }

  /**
   * 列实例因游戏目录的数据格式被拒（目录被更新的版本用过，或记号读不懂）：换目录或修好记号之前怎么重扫都一样，手里的旧列表
   * 也不能留着给人操作，否则实例页上的改动照样发到后端、写进更新版本用过的目录。所以切片置为出错、列表清空：实例库换成
   * 「打不开」，当前实例随之失效。与读到的列表一样按发出序号排先后，晚到的旧结果不盖过更新的那次。
   * 已经停在同一个拒绝上时状态原样不动（获焦、游戏退出、任务落地都会重扫，界面不能跟着一遍遍重画），这次的错误记进
   * repeatedRefusals，不再发通知。别的失败（网络盘一时连不上等）重试就可能好，留着旧列表，失败照常交给调用方。
   */
  private adoptScanRefusal(seq: number, error: unknown): void {
    if (!isIpcError(error) || gameDirDataRejectionOf(error) === null) return;
    const shown = this.raw.status.instances;
    const repeated = shown.kind === "error" && sameRejection(shown.error, error);
    if (repeated) this.repeatedRefusals.add(error);
    if (seq <= this.scanApplied) return;
    this.scanApplied = seq;
    this.lastScanAt = Date.now();
    if (repeated) return;
    this.set((raw) => ({ scanned: [], status: { ...raw.status, instances: { kind: "error", error } } }));
  }

  /** 读侧栏固定。与 fetchSettings 同理，只采纳比已采纳的那次更晚发出的结果。 */
  async fetchPins(): Promise<void> {
    const seq = ++this.pinsIssued;
    const pins = await instancesIpc.getSidebarPins();
    if (seq <= this.pinsApplied) return;
    this.pinsApplied = seq;
    this.set({ pins });
  }

  /**
   * 写入侧栏固定并采纳后端返回的整份列表。写入发出之前已在路上的读取可能读在写入之前，晚到时会把刚写下的固定改回去，
   * 所以一并作废；写入发出之后才发出的读取照常按序号采纳。
   */
  async writePins(pins: string[]): Promise<void> {
    const issuedBefore = this.pinsIssued;
    const written = await instancesIpc.setSidebarPins(pins);
    this.pinsApplied = Math.max(this.pinsApplied, issuedBefore);
    this.set({ pins: written });
  }

  /**
   * 读任务日志并恢复上次的任务：上次没完成的记为「关闭时中断」。日志读不出来时用户照样能入队，所以重试读取时
   * 内存里已有的任务优先，原样保留，只把日志里内存没有的那些并进来；读到过一次之后内存就是准的，再读不改任务表。
   */
  private async fetchJournal(): Promise<void> {
    const journal = await tasksIpc.loadTaskJournal().catch((error: unknown) => {
      if (isIpcError(error) && error.code === TASK_JOURNAL_INVALID_CODE) this.journalState = "invalid";
      throw error;
    });
    // 只往前不往回：日志读不出期间照常写回过的话，内存里的序号可能已经超过这次读到的
    this.journalSeq = Math.max(this.journalSeq, journal.seq);
    if (this.journalState === "read") return;
    const now = Date.now();
    const loaded = journal.tasks.map((record) => this.journalTask(taskFromRecord(record)));
    this.journalState = "read";
    let changed = false;
    let interrupted: Task[] = [];
    this.set((raw) => {
      const inMemory = new Set(raw.tasks.map((t) => t.id));
      const previous = loaded.filter((t) => !inMemory.has(t.id));
      const restored = restoreJournal(previous, now);
      interrupted = previous.filter(isActiveTask);
      // 内存里的任务是日志读不出期间入队的，还没写进去过
      changed = raw.tasks.length > 0 || restored.some((t, i) => t !== previous[i]);
      return { tasks: trimHistory([...restored, ...raw.tasks]) };
    });
    if (changed) this.queue.scheduleJournal();
    // 进程没了收尾代码跑不到，写到一半的文件还留在玩家选的目录里，不重试就一直占着
    for (const task of interrupted) {
      const dest = exportDestination(task.spec);
      if (dest !== null) this.background(ACTION_ERROR.discardExportLeftovers, tasksIpc.discardExportLeftovers(dest));
    }
  }

  private readonly onWindowFocus = (): void => {
    // 玩家手动往 mods 文件夹里放了 jar：概览的数字和 Mod 页读的是同一份，都要重扫；自动内存按启用的 Mod 估算，也跟着重读
    invalidateResources("mods");
    invalidateResources("memory-advice");
    const slice = this.raw.status.instances;
    // 目录因数据格式打不开时照样重扫：目录恢复能读（例如读不懂的记号修好了）就回到列表，还是同一个拒绝时不再发通知
    if (slice.kind === "loading" || (slice.kind === "error" && gameDirDataRejectionOf(slice.error) === null)) return;
    if (Date.now() - this.lastScanAt < INSTANCE_RESCAN_MIN_MS) return;
    // 本机 Java 也可能被挪走：探测要起进程，跟着实例重扫一起节流
    invalidateResources("java");
    this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
  };

  // ---------------------------------------------------------------- 错误与通知

  /** 后台工作的失败：没有调用方可抛，写控制台并发 error 通知。实例库已经原位说着的同一个拒绝只写控制台。 */
  report(title: string, error: unknown): void {
    if (isIpcError(error) && this.repeatedRefusals.has(error)) {
      console.warn(title, error);
      return;
    }
    console.error(title, error);
    this.pushToast("error", title, describeError(error));
    this.net.reportFailure(error);
  }

  /**
   * 由离线转回在线。正版与外置账户的皮肤断网时没下下来就画默认皮肤，后端不记这次失败，重查一次就再下：所以让皮肤查询全部失效。
   * 后端按皮肤地址把下到的图缓存在本机，已经拿到真皮肤的账户重查只读本机缓存，不重新下载。
   */
  private onNetworkRecovered(): void {
    invalidateResources("skin");
    void packGateIpc.packGateForgetUnreachable().catch((error: unknown) => {
      console.warn("清除平台不可达记忆失败", error);
    });
    this.announceRecovered();
  }

  /** 发「网络已恢复」；有失败的下载时正文写个数，操作为全部重试。 */
  private announceRecovered(): void {
    const current = this.queue.currentGameDir();
    const moving = this.instances.movingInstances();
    const failed = this.raw.tasks.filter((t) => batchRetryable(t, current, moving)).length;
    const copy = TOAST_COPY.networkRestored(failed);
    const action: ToastAction | undefined =
      failed === 0 ? undefined : { label: TOAST_COPY.retryAllAction, run: () => void this.actions.retryFailedTasks(), errorTitle: ACTION_ERROR.install };
    this.pushToast("info", copy.title, "body" in copy ? copy.body : undefined, action);
  }

  background(title: string, work: Promise<unknown>): void {
    work.catch((error: unknown) => this.report(title, error));
  }

  pushToast(tone: ToastTone, title: string, body?: string, action?: ToastAction): string {
    const input = { tone, title, ...(body === undefined ? {} : { body }), ...(action === undefined ? {} : { action }) };
    const { state, id } = pushToast(this.raw.toasts, input, Date.now());
    this.set({ toasts: state });
    return id;
  }

  scheduleToastExpiry(): void {
    if (this.toastTimer !== null) clearTimeout(this.toastTimer);
    this.toastTimer = null;
    const deadline = nextToastDeadline(this.raw.toasts);
    if (deadline === null) return;
    this.toastTimer = setTimeout(() => {
      this.toastTimer = null;
      this.set({ toasts: expireToasts(this.raw.toasts, Date.now()) });
    }, Math.max(0, deadline - Date.now()));
  }
}
