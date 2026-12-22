import { ACTION_ERROR, isCrashCategory, TOAST_COPY, crashClueLine, SESSION_COPY, type CrashCategoryName } from "../../copy/flows";
import { PLUGIN_COPY } from "../../copy/plugins";
import { STATE_ERROR_COPY } from "../../copy/state-errors";
import { accountKindFromDto, installPhasesFromDto, logLineFromDto, sessionDownloadFromDto } from "../../domain/adapt";
import { SESSION_LOG_LIMIT, STOP_TIMEOUT_MS, STOPPED_LINGER_MS } from "../../domain/limits";
import type * as accountsIpc from "../../ipc/accounts";
import { lastCrash, lastLaunchLog } from "../../ipc/diagnostics";
import * as launchIpc from "../../ipc/launch";
import type * as pluginsIpc from "../../ipc/plugins";
import type { CoreEvent } from "../../ipc/tasks";
import { errorRecordText } from "../errors";
import type { DeviceLogin } from "../login";
import { invalidatePluginOverview, PLUGIN_PANEL_RESOURCE } from "../queries/plugins";
import { invalidate as invalidateResources, resources } from "../resource";
import { screenshotsChanged } from "../screenshots";
import { activeSession, sessionById, sessionOf } from "../selectors";
import {
  appendSessionLogs,
  applyPhase,
  backfillSessionLogs,
  isSessionActive,
  reattachedSession,
  sessionCrashClue,
  sessionExited,
  type SessionCrash,
  type SessionState,
} from "../session";
import {
  applyCompositeDownload,
  applyTaskDownload,
  applyTaskPhase,
  MODPACK_SYNC_COMMANDS,
  MOVE_TASK_COMMAND,
  taskByAttempt,
  type DownloadSnapshot,
} from "../tasks";
import type { ToastAction } from "../toasts";
import { BASE_HOLDING_COMMANDS } from "./task-spec";
import { WORLD_BACKUPS_RESOURCE } from "./instance-state";
import type { StoreRuntime } from "./runtime";

let idSeq = 0;
export function freshId(prefix: string): string {
  idSeq += 1;
  return `${prefix}-${Date.now().toString(36)}-${idSeq}`;
}

/** 把一条新会话排到末尾，先拿掉同一实例已结束还停着的那条：同一实例最多一条，再开一局时换掉它自己的结束态。 */
export function withSession(sessions: readonly SessionState[], session: SessionState): readonly SessionState[] {
  return [...sessions.filter((s) => s.instanceId !== session.instanceId || isSessionActive(s)), session];
}

/** 等 predicate 成立；超时以 timeoutError 拒绝。 */
export function waitUntil(subscribe: (listener: () => void) => () => void, predicate: () => boolean, timeoutMs: number, timeoutError: () => Error): Promise<void> {
  if (predicate()) return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => {
      unsubscribe();
      reject(timeoutError());
    }, timeoutMs);
    const unsubscribe = subscribe(() => {
      if (!predicate()) return;
      clearTimeout(timer);
      unsubscribe();
      resolve();
    });
  });
}

export function createEvents(store: StoreRuntime) {
  /** 已经为之重扫过的各次启动（见 onLaunchPhase）。 */
  const launchScanned = new Set<string>();
  /** 收到过几次游戏退出，以及每个实例最近一次退出是第几次（见 adoptRunningGame）。 */
  let exitSeq = 0;
  const lastExitSeq = new Map<string, number>();

  /** 找回此刻已经在运行的游戏；失败与首查的切片一样发通知，不往外抛。 */
  async function recoverRunningGame(): Promise<void> {
    await adoptRunningGame().catch((error: unknown) => store.report(ACTION_ERROR.recoverGame, error));
  }

  /**
   * 会话只在内存里，开机与渲染进程重载后都是空的：问后端此刻有哪些已经跑起来的游戏（关闭前启动、这次打开后接回的，
   * 或这个后端进程自己启动的），逐局建运行态会话，会话 id 用后端给的。表里已有这个会话 id 的、玩家在这期间点了
   * 同一实例的启动（已有活动会话）的、查询途中已经退出的，都跳过。
   */
  async function adoptRunningGame(): Promise<void> {
    const exitsBefore = exitSeq;
    const { games, broken_records: broken } = await launchIpc.runningGame();
    for (const record of broken) announceBrokenRecord(record);
    // 账户类型不合契约是发布缺陷：先全部换算一遍，抛出时一局都不建，不留下只建了一半的列表
    const found = games.map((game) => ({ game, account: { uuid: game.account.uuid, name: game.account.name, kind: accountKindFromDto(game.account.account_type) } }));
    for (const { game, account } of found) {
      // 查询在路上时这一局已经退出：退出事件到的时候还没有会话，只做了失效与崩溃通知；再建运行态就会一直卡在运行中
      const exited = lastExitSeq.get(game.version_id);
      if (exited !== undefined && exited > exitsBefore) continue;
      if (sessionById(store.raw, game.session_id) !== null || activeSession(store.raw, game.version_id) !== null) continue;
      const session = reattachedSession(game.version_id, game.session_id, account, { startedAt: game.started_at, runningSince: game.running_since }, Date.now());
      store.set((raw) => ({ sessions: withSession(raw.sessions, session) }));
      if (game.reattached) store.pushToast("info", TOAST_COPY.gameReattached(game.version_id));
      store.background(ACTION_ERROR.backfillSessionLog, backfillReattachedLogs(game.version_id, game.session_id, game.started_at));
    }
  }

  /**
   * 日志面板与状态岛只看会话里的日志，找回的会话是空的：读这一局的会话日志，把尾部垫在前面。
   * 读回来时这一局已从列表里拿掉就不写；读到的不是这一局的日志（开始时刻对不上）也不垫，免得把上一局的输出当成这一局的。
   */
  async function backfillReattachedLogs(instanceId: string, taskId: string, startedAt: number): Promise<void> {
    const log = await lastLaunchLog(instanceId);
    if (log === null) return;
    if (log.started_at !== startedAt) {
      console.warn(`「${instanceId}」最近一次的会话日志不是接回的这一局，不垫进日志面板`, { log: log.started_at, game: startedAt });
      return;
    }
    const lines = log.lines.slice(-SESSION_LOG_LIMIT).map(logLineFromDto);
    updateSession(taskId, (s) => backfillSessionLogs(s, taskId, lines));
  }

  /** 按会话 id 改那一条；查不到、或改完与原来是同一个对象时不动。 */
  function updateSession(taskId: string, change: (s: SessionState) => SessionState): void {
    const cur = sessionById(store.raw, taskId);
    if (cur === null) return;
    const next = change(cur);
    if (next !== cur) store.set((raw) => ({ sessions: raw.sessions.map((s) => (s === cur ? next : s)) }));
  }

  /** 按会话 id 拿掉那一条；查不到时不动。 */
  function removeSession(taskId: string): void {
    if (sessionById(store.raw, taskId) === null) return;
    store.set((raw) => ({ sessions: raw.sessions.filter((s) => s.taskId !== taskId) }));
  }

  /** 上次关闭前在跑的一局记录读不出来：这一局的时长与诊断补不上了。原文与两个路径交给「复制错误信息」。 */
  function announceBrokenRecord(broken: launchIpc.BrokenRecordDto): void {
    console.warn(broken.message, broken);
    const raw = [broken.message, broken.path, ...(broken.moved_to === null ? [] : [broken.moved_to])].join("\n");
    const copy = TOAST_COPY.brokenGameRecord(broken.path, broken.moved_to);
    store.pushToast("warning", copy.title, copy.body, { label: TOAST_COPY.copyErrorAction, run: () => navigator.clipboard.writeText(raw), errorTitle: TOAST_COPY.copyFailed });
  }

  // ---------------------------------------------------------------- 事件

  function onCoreEvent(event: CoreEvent): void {
    // 不带 task_id 的事件属于启动会话或非任务命令（离线用户名告警）；启动的进度走 launch-phase，日志走 game-log
    if (event.task_id === null) return;
    // 换源只出现在启动器自更新的下载里，状态归更新状态机管（state/updater）；它不是任务，也不能当阶段事件去重扫基底
    if (event.kind === "source") return;
    // 基底的占用随阶段事件重扫（见 rescanHoldingBases），步骤事件不再多扫一遍
    if (event.kind === "phase") {
      const attemptId = event.task_id;
      const index = event.index;
      const plan = installPhasesFromDto(event.plan);
      store.set((raw) => ({ tasks: applyTaskPhase(raw.tasks, attemptId, plan, index) }));
      if (index === 0) rescanMovingBases(attemptId);
      return;
    }
    if (event.kind === "download") {
      const attemptId = event.task_id;
      const snapshot: DownloadSnapshot = { batch: event.batch, total: event.total, finished: event.finished, bytes: event.bytes, totalBytes: event.total_bytes, transferred: event.transferred, speed: event.speed };
      const cursor = store.composites.get(attemptId);
      if (cursor === undefined) {
        store.set((raw) => ({ tasks: applyTaskDownload(raw.tasks, attemptId, snapshot) }));
        return;
      }
      // 组合任务的每一项都带着序号调用，后端把它标在每条事件上；缺了说明约定破了，按快照去猜正是要消灭的误判
      if (event.step === undefined) throw new Error(`组合任务 ${attemptId} 收到了不带项序号的进度`);
      const next = applyCompositeDownload(store.raw.tasks, attemptId, cursor, event.step, snapshot);
      if (next === null) return;
      store.composites.set(attemptId, next.cursor);
      store.set({ tasks: next.tasks });
      return;
    }
    if (event.kind === "warning") {
      const task = taskByAttempt(store.raw.tasks, event.task_id);
      console.warn(`任务 ${task === undefined ? event.task_id : task.title} 的提醒：${event.message}`);
      return;
    }
    rescanHoldingBases(event.task_id);
  }

  /**
   * 任务占着基底的话，基底的改名、补全、删除、移动与启动要按「被使用」禁用，而占用只有后端知道，列表是开工前扫的。补全与导入
   * 的进度阶段都推在占住基底之后（导入下载整合包那几条在占住之前，所以每个阶段都重扫，不止第一个），结束时
   * rescanHeld 再读一遍放开。阶段一个任务只有几条，下载进度不走这里。
   */
  function rescanHoldingBases(attemptId: string): void {
    const task = taskByAttempt(store.raw.tasks, attemptId);
    if (task === undefined || !BASE_HOLDING_COMMANDS.has(task.spec.command)) return;
    store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
  }

  /**
   * 移动同样占着基底，但只推步骤与下载、没有阶段事件：后端占住基底之后才报第一步，第一步一到重扫一次。整合包的更新、回滚
   * 与收尾也是这样。
   */
  function rescanMovingBases(attemptId: string): void {
    const task = taskByAttempt(store.raw.tasks, attemptId);
    if (task === undefined || (task.spec.command !== MOVE_TASK_COMMAND && !MODPACK_SYNC_COMMANDS.has(task.spec.command))) return;
    store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
  }

  function onDeviceCode(code: accountsIpc.DeviceCode): void {
    const login = store.raw.login;
    if (login === null || login.kind !== "microsoft") return;
    if (login.device.status !== "requesting" && login.device.status !== "waiting") return;
    store.account.clearDeviceTimer();
    const device: DeviceLogin = {
      status: "waiting",
      userCode: code.user_code,
      verificationUri: code.verification_uri,
      expiresAt: Date.now() + code.expires_in * 1000,
      intervalSec: code.interval,
    };
    store.set({ login: { ...login, device } });
  }

  /**
   * 后端在后台改写了账户记录（提前续期、启动前的验证、外置角色档案的后台同步）：重读账户列表，名字、状态与验证时刻跟着换；
   * 档案里的皮肤可能也换了，这个账户的皮肤重取。不知道是哪个账户（后端的通知积压挤掉了几条）时所有账户的皮肤都重取。
   * 界面自己发起的刷新与登录做完就重读，后端不为它们推这个事件。
   */
  function onAccountChanged(event: accountsIpc.AccountChangedEvent): void {
    invalidateResources(event.uuid === null ? "skin" : `skin:${event.uuid}`);
    store.background(ACTION_ERROR.refreshAccounts, store.account.fetchAccounts());
  }

  function onLaunchPhase(event: launchIpc.LaunchPhaseEvent): void {
    const taskId = event.task_id;
    const s = sessionById(store.raw, taskId);
    if (s === null) return;
    const download = event.download === undefined ? null : sessionDownloadFromDto(event.download);
    updateSession(taskId, (cur) => applyPhase(cur, { taskId, phase: event.phase, stageIndex: event.stage_index, download }, Date.now()));
    // 第一条阶段事件推出来时后端已占住实例与基底，一局游戏可能开几个小时，不重扫的话基底这段时间一直按空闲显示。
    // 下载进度也走这个事件，所以一次启动只扫一回；结束时退出事件与备份事件各自重扫，启动被拒时 startLaunch 重扫。
    if (!launchScanned.has(taskId)) {
      launchScanned.add(taskId);
      store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
      // 这时后端也已建好这一局的日志、把上一局归了档：日志页的对局列表要重读才有这一局
      invalidateResources(`log:${s.instanceId}`);
    }
  }

  /** 按会话 id 落进那一局；查不到（已收起、或不是这个渲染进程知道的局）的原样丢弃。 */
  function onGameLog(event: launchIpc.GameLogEvent): void {
    if (sessionById(store.raw, event.session_id) === null) return;
    const lines = event.lines.map(logLineFromDto);
    updateSession(event.session_id, (s) => appendSessionLogs(s, event.version_id, lines));
  }

  function onGameExit(event: launchIpc.GameExitEvent): void {
    const id = event.version_id;
    exitSeq += 1;
    lastExitSeq.set(id, exitSeq);
    const s = sessionById(store.raw, event.session_id);
    let crashedSession = false;
    if (s !== null && isSessionActive(s)) {
      const next = sessionExited(s, { versionId: id, crashed: event.crashed, killed: event.killed }, Date.now());
      store.set((raw) => ({ sessions: raw.sessions.map((cur) => (cur === s ? next : cur)) }));
      crashedSession = next.phase === "crashed";
    }
    // 游玩时长、上次游玩与崩溃报告在推送前已由后端写好。这一局可能新建了存档，游玩统计也多了一段：
    // 没人订阅的缓存条目随之丢弃，之后重新挂载的页面会重取，不靠页面自己观察签名变化
    invalidateResources(`log:${id}`);
    // 游戏退出时还按内存里的状态写回了资源包与光影设置。不隔离时设置与存档都在共用的工作目录里，别的不隔离实例的列表
    // 也要重读：资源页照旧列表整份写回启用列表，会盖掉这一局在游戏里改的。接回的局可能来自别的游戏目录、不在实例列表里
    const listed = store.getState().instances.some((i) => i.id === id);
    if (listed) store.instances.packsChanged(id);
    else invalidateResources(`content:${id}`);
    // 这一局可能截了图；共用截图的开关也在启动时才生效，那时实例自己的截图并进了共用文件夹，别的实例同样看得到。
    // 资源库的包已随 packsChanged 重读，只补截图这一份：扫全部包要算哈希，不重复来一遍
    screenshotsChanged(store.instances.instanceIds());
    // 玩家常常在资源管理器里往 mods 目录放了文件就直接启动：诊断页要拿日志点名的 Mod 对列表，旧列表里没有它，
    // 开关与「停用」就都出不来。自动内存按启用的 Mod 估算，手动放进 mods 目录的文件同样改了它；建议里的空闲内存
    // 也随游戏退出变了。不隔离的实例共用同一个 mods 目录，别的不隔离实例的这两份一并重读
    for (const affected of listed ? store.instances.sharingPackFolders(id) : [id]) {
      invalidateResources(`mods:${affected}`);
      invalidateResources(`memory-advice:${affected}`);
    }
    invalidateResources("play-stats");
    // 启动时缺 Java，后端也会自己下载运行时
    invalidateResources("java");
    store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
    if (crashedSession || (event.crashed && !event.killed)) store.background(ACTION_ERROR.loadCrash, announceCrash(id));
  }

  /**
   * 游戏退出后的自动备份做完了：备份列表与实例的活动（后端在备份期间记着 backing_up）都要重读。
   * 有存档没备份成时发一条 error 通知，正文是第一个失败存档的原文，「复制错误原文」带上全部失败与结构化详情。
   */
  function onWorldBackup(event: launchIpc.WorldBackupEvent): void {
    invalidateResources(WORLD_BACKUPS_RESOURCE);
    store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
    const first = event.failed[0];
    if (first === undefined) return;
    for (const failure of event.failed) console.error(`「${event.instance_id}」的存档 ${failure.world} 自动备份没有完成`, failure.error);
    const raw = event.failed
      .map((f) => `${STATE_ERROR_COPY.autoBackupRaw(f.world, f.error.message)}${f.error.detail === undefined ? "" : `\n${JSON.stringify(f.error.detail)}`}`)
      .join("\n");
    const copy = TOAST_COPY.autoBackupFailed(event.instance_id, errorRecordText(first.error));
    store.pushToast("error", copy.title, copy.body, { label: TOAST_COPY.copyErrorAction, run: () => navigator.clipboard.writeText(raw), errorTitle: TOAST_COPY.copyFailed });
  }

  /** 读崩溃报告的主线索，写进这个实例那条崩溃的会话并发崩溃通知。读不出时会话标为 unavailable，错误照常抛出。 */
  async function announceCrash(instanceId: string): Promise<void> {
    invalidateResources(`crash:${instanceId}`);
    // 读报告期间落盘的改名：这时通知还不存在，migrateRenamed 迁不到它，发的时候按当下的名字来
    const mark = store.renames.length;
    const current = () => store.instances.renamedSince(instanceId, mark);
    const toCrashPage = (): ToastAction => ({ label: TOAST_COPY.viewCrashAction, to: { page: "instance", id: current(), tab: "crash" } });
    const setClue = (crash: SessionCrash) => {
      const s = sessionOf(store.raw, current());
      if (s !== null) updateSession(s.taskId, (cur) => sessionCrashClue(cur, current(), crash));
    };
    const report = await resources.read(`crash:${instanceId}`, () => lastCrash(instanceId)).catch((error: unknown) => {
      setClue({ status: "unavailable" });
      store.pushToast("error", TOAST_COPY.crashed(current()), undefined, toCrashPage());
      throw error;
    });
    let category: CrashCategoryName | null = null;
    if (report !== null && report.diagnoses.length > 0) {
      const first = report.diagnoses[0].category;
      if (!isCrashCategory(first)) throw new Error(`未知的崩溃诊断类别：${first}`);
      category = first;
    }
    setClue(report === null ? { status: "unavailable" } : { status: "known", category });
    const body = category === null ? SESSION_COPY.noClue : crashClueLine(category);
    store.pushToast("error", TOAST_COPY.crashed(current()), body, toCrashPage());
  }

  /**
   * 插件系统推来的事件，限流与第三方文字过滤已由后端做完。通知的标题只用落樱自己的文字，正文是插件给的：
   * 过滤判为引导输入登录代码的不显示原文、换成警告；提到运行命令的原文照显示，警告放在原文前面，
   * 通知正文只显示前几行，长原文挤不掉警告。宿主停用插件转成 warning 通知，插件状态随之重读。
   */
  function onPluginEvent(event: pluginsIpc.PluginEventDto): void {
    switch (event.kind) {
      case "notify": {
        const title = PLUGIN_COPY.notifyTitle(event.plugin_name);
        if (event.screened === "device_code") store.pushToast("warning", title, PLUGIN_COPY.screenedDeviceCodeNotice);
        else if (event.screened === "run_command") store.pushToast("warning", title, PLUGIN_COPY.screenedRunCommandNotice(event.text));
        else store.pushToast(event.tone, title, event.text);
        return;
      }
      case "disabled":
        store.pushToast("warning", PLUGIN_COPY.disabled[event.reason](event.plugin_name));
        invalidatePluginOverview();
        return;
      // 面板不在这里失效：渲染时插件崩溃也会记进登记表，失效重渲染会连着崩到被停用。
      // 索引也不在这里失效：关闭插件系统或远程停用同样会推 registry_changed，概览尚未重读完、
      // 索引卡尚未卸载时立刻失效索引会发出已被禁止的 plugin_index 请求并闪现报错
      case "registry_changed":
        invalidatePluginOverview();
        return;
      case "panel_changed": {
        // 不带实例的变更作用于这个面板在所有实例上的界面（资源键按冒号分段前缀失效）
        const panel = `${PLUGIN_PANEL_RESOURCE}:${event.plugin_id}:${event.panel_id}`;
        invalidateResources(event.instance_id === null ? panel : `${panel}:${event.instance_id}`);
        return;
      }
    }
  }

  // ---------------------------------------------------------------- 会话计时

  /**
   * 每条 stopped 会话各自停留 STOPPED_LINGER_MS，到点只拿掉那一条；崩溃与失败的结束态留到玩家收起或同一实例再开一局。
   * 已经不在列表里、或不再是 stopped 的会话，计时随之撤掉。
   */
  function scheduleLingers(): void {
    const stopped = new Map(store.raw.sessions.filter((s) => s.phase === "stopped").map((s) => [s.taskId, s]));
    for (const [taskId, timer] of store.lingerTimers) {
      if (stopped.has(taskId)) continue;
      clearTimeout(timer);
      store.lingerTimers.delete(taskId);
    }
    for (const [taskId, s] of stopped) {
      if (store.lingerTimers.has(taskId)) continue;
      const timer = setTimeout(() => {
        store.lingerTimers.delete(taskId);
        const cur = sessionById(store.raw, taskId);
        if (cur !== null && cur.phase === "stopped") removeSession(taskId);
      }, Math.max(0, s.phaseSince + STOPPED_LINGER_MS - Date.now()));
      store.lingerTimers.set(taskId, timer);
    }
  }

  function waitSessionEnd(taskId: string): Promise<void> {
    return waitUntil(
      store.subscribe,
      () => {
        const s = sessionById(store.raw, taskId);
        return s === null || !isSessionActive(s);
      },
      STOP_TIMEOUT_MS,
      () => new Error(STATE_ERROR_COPY.stopTimeout(STOP_TIMEOUT_MS / 1000)),
    );
  }

  return {
    recoverRunningGame,
    updateSession,
    removeSession,
    onCoreEvent,
    onDeviceCode,
    onAccountChanged,
    onLaunchPhase,
    onGameLog,
    onGameExit,
    onWorldBackup,
    onPluginEvent,
    scheduleLingers,
    waitSessionEnd,
  };
}
