import type { InstanceSummary } from "../../domain/adapt";
import { SIDEBAR_PIN_LIMIT } from "../../domain/limits";
import { sameGameDir } from "../../domain/paths";
import type { LoaderKind, Task } from "../../domain/types";
import type * as launchIpc from "../../ipc/launch";
import {
  attemptTaskId,
  CLONE_TASK_COMMAND,
  copyWorldsTarget,
  INSTANCE_TASK_COMMANDS,
  isActiveTask,
  MOVE_TASK_COMMAND,
  WORLD_TASK_COMMANDS,
} from "../tasks";
import { EMPTY_TOASTS } from "../toasts";
import type { Slice, SliceStatus, RawState, LauncherState } from "./types";
import { type TaskMeta, isKnownLoaderKey } from "./task-spec";

// 派生缓存按启动器隔离，避免不同容器复用彼此的实例列表。
const INITIAL_STATUS: Record<Slice, SliceStatus> = {
  settings: { kind: "loading" },
  accounts: { kind: "loading" },
  instances: { kind: "loading" },
  pins: { kind: "loading" },
  tasks: { kind: "loading" },
  firstRun: { kind: "loading" },
};

export function initialRaw(): RawState {
  return {
    status: INITIAL_STATUS,
    settings: null,
    accounts: [],
    currentAccountId: null,
    scanned: [],
    pins: [],
    firstRun: null,
    sessions: [],
    tasks: [],
    taskMeta: {},
    landing: [],
    unseenFailures: [],
    toasts: EMPTY_TOASTS,
    login: null,
    launchPrompt: null,
    packChecks: {},
    packEntryHints: {},
    lastRename: null,
    lastMove: null,
  };
}

// ---------------------------------------------------------------- 派生

function countUnseen(tasks: readonly Task[], unseen: readonly string[]): number {
  if (unseen.length === 0) return 0;
  const ids = new Set(unseen);
  return tasks.filter((t) => t.status === "failed" && ids.has(attemptTaskId(t))).length;
}

/**
 * 按任务 id 记着的入队上下文与未看过的失败，只为还用得上的任务留着：入队上下文跟任务表里的任务、以及结束后还在等
 * 落地重扫的任务（与 landing 同进同出）；未看过的失败只记任务表里任务的当前这一次尝试。历史超出上限被剪掉、清除已结束、
 * 失败的新建改排补全撤下的任务，以及重试后的上一次尝试，它们的记录随之清掉，不随运行时间越积越多。
 * 没有可清的时原样返回原引用，派生的实例列表按引用记忆。
 */
export function prunedTaskRefs(raw: RawState): Partial<RawState> {
  const live = new Set(raw.tasks.map((t) => t.id));
  for (const id of raw.landing) live.add(id);
  const attempts = new Set(raw.tasks.map(attemptTaskId));
  const staleMeta = Object.keys(raw.taskMeta).some((id) => !live.has(id));
  const staleUnseen = raw.unseenFailures.some((attempt) => !attempts.has(attempt));
  return {
    ...(staleMeta ? { taskMeta: Object.fromEntries(Object.entries(raw.taskMeta).filter(([id]) => live.has(id))) } : {}),
    ...(staleUnseen ? { unseenFailures: raw.unseenFailures.filter((attempt) => attempts.has(attempt)) } : {}),
  };
}

/** 活动任务对一个已扫描实例的影响：整个目录在写（安装中）、正被移到别的游戏目录、正被复制、在备份或恢复存档，或者只在改动 Mod 与资源。 */
type TaskEffect = "installing" | "moving" | "cloning" | "backing_up" | "modifying" | null;

export type CreationMeta = Extract<TaskMeta, { type: "create" | "modpack" }>;

/**
 * install 标记里记下的这次要装的内容，换成实例摘要的说法。别的种类的标记、没有标记或标记里没记安装内容时为 null；标记里的加载器
 * 这一版认不出时（降级后读到新版写下的标记）也为 null，由调用方用扫到的内容，不把类型之外的键带进实例摘要。
 * 单独安装的 OptiFine 同样取标记里的：重装它期间盘上是补丁前的原版 JSON，扫不出它。版本号拼成扫描到的那种写法（`1.20.1_HD_U_I6`），
 * 装好重扫后标签不变样。与 Forge 一起安装的不给：它放进 mods，不在版本 JSON 里，装好后扫不出这个标签，安装期间也不该有。
 */
export function markedInstall(inst: InstanceSummary): (Pick<InstanceSummary, "loader" | "loaderVersion" | "extraLoaders"> & { mcVersion: string }) | null {
  if (inst.incomplete === null || inst.incomplete.kind !== "install" || inst.incomplete.spec === null) return null;
  const spec = inst.incomplete.spec;
  if (!isKnownLoaderKey(spec.loader)) return null;
  const loader = spec.loader === null ? "vanilla" : spec.loader;
  return { mcVersion: spec.mcVersion, loader, loaderVersion: spec.loaderVersion, extraLoaders: standaloneOptifine(spec.mcVersion, loader, spec.optifine) };
}

/** 安装期间按这次要装的内容给的 OptiFine 标签：只给单独安装的（加载器为原版），写法见 markedInstall。 */
function standaloneOptifine(mcVersion: string, loader: LoaderKind, optifine: string | null): InstanceSummary["extraLoaders"] {
  return optifine === null || loader !== "vanilla" ? [] : [{ kind: "optifine", version: `${mcVersion}_${optifine}` }];
}

/** 新建或导入的入队上下文推出的 OptiFine 标签：导入整合包不单独安装 OptiFine，没有。 */
function creationExtraLoaders(creation: CreationMeta): InstanceSummary["extraLoaders"] {
  return creation.type === "create" ? standaloneOptifine(creation.mcVersion, creation.loader, creation.optifine) : [];
}

/**
 * 扫到的 OptiFine 版本号，取新建时选版本的那种写法：版本 JSON 里的 `1.20.1_HD_U_I6` 取 `HD_U_I6`，后端照它装回时取的也是这一段。
 * 没装，或外部安装器写进来的读不出版本号时为 null。
 */
export function scannedOptifine(inst: Pick<InstanceSummary, "extraLoaders">): string | null {
  const found = inst.extraLoaders.find((l) => l.kind === "optifine");
  if (found === undefined || found.version === null) return null;
  const cut = found.version.indexOf("_");
  return cut < 0 ? found.version : found.version.slice(cut + 1);
}

/**
 * creation：正在新建或导入这个实例的任务的入队上下文。装到一半被重扫扫到的目录里，版本 JSON 说的不是这个实例装好后的样子：
 * 新建时还没写，扫出来既没有版本也没有加载器；装 Forge、NeoForge 期间盘上是只合并了原版的那份（给安装器的处理器读的），
 * 扫出来是原版。新建安装中一律沿用入队时的内容（连同单独安装的 OptiFine 标签），与占位项说的一致，不写成「原版 · 版本未知」，
 * 也不在装到半路时变成原版。
 * 导入整合包不经换原版 JSON 那一步，版本 JSON 在下载 Mod 之前就写成了真实内容，入队上下文反而不一定准（重启后恢复的导入不知道
 * 版本与加载器，发现页没读到清单摘要时不知道加载器版本），所以只在扫描项还没有版本时沿用。
 * 补全里照记录重装、重新安装加载器没有入队上下文，沿用未完成标记里记下的这次要装的内容（连同单独安装的 OptiFine 标签）；标记里的加载器
 * 认不出时保持扫到的。
 *
 * 没有任务在跑（以及别的 effect）时，版本与加载器一律是扫到的，即便带着 install 标记、盘上是装到一半留下的原版 JSON 也不按标记显示。
 * 实例页与设置页的 Mod 列表、拖放、启停、删除、检查更新、重新安装加载器等入口按这里的 loader 是不是原版放开，后端的 Mod 命令却按
 * 盘上的版本 JSON 解析实例目录：那份原版 JSON 在默认隔离档位下解析到游戏根目录共用的 mods，版本 JSON 还没写下时直接报未安装。
 * 显示成标记里的加载器会让这些入口去列、删、放别的实例的文件，所以空闲时两边要看同一份盘上的事实；补全会装回什么，由排补全时的
 * 任务详情去说。安装中 Mod 的改动按安装上锁（见 instance-locks），按要装的内容显示不会放开它们。
 */
function applyTaskEffect(base: InstanceSummary, pinned: boolean, effect: TaskEffect, creation: CreationMeta | null): InstanceSummary {
  if (effect === "installing") {
    const marked = markedInstall(base);
    const facts =
      creation !== null && (creation.type === "create" || base.mcVersion === null)
        ? { mcVersion: creation.mcVersion, loader: creation.loader, loaderVersion: creation.loaderVersion, extraLoaders: creationExtraLoaders(creation) }
        : marked !== null
          ? marked
          : {};
    return { ...base, ...facts, pinned, status: "installing", brokenReason: null, unrepairableReason: null, unrepairableKind: null, renameTo: null };
  }
  if (effect === null) return { ...base, pinned };
  // 列表是任务开始前扫的，后端那时还没记下占用；后端报的活动（例如运行中）比前端推断的更准，留着它。
  // 排得比任务低的例外，与后端的排序一致：实例自己的事排在被当作基底前面，备份排在 Mod 改动前面。移动与一切互斥，
  // 排着的移动要压过列表里扫到的改动与备份：它们一结束移动就开工，这期间再开别的事都会撞上它。排着的复制同理。
  const lower =
    base.activity === null ||
    base.activity === "inherited" ||
    (effect === "backing_up" && base.activity === "modifying") ||
    ((effect === "moving" || effect === "cloning") && (base.activity === "modifying" || base.activity === "backing_up"));
  return { ...base, pinned, activity: lower ? effect : base.activity };
}

/** 实例列表与侧栏固定列表：只随扫描结果、固定列表、入队上下文与活动任务的集合变，下载进度与会话日志不影响它们。 */
interface InstancesView {
  instances: InstanceSummary[];
  sidebarPins: string[];
  unsavedPins: string[];
}

function placeholderOf(meta: Extract<TaskMeta, { type: "create" | "modpack" }>, createdAt: number, pinned: boolean): InstanceSummary {
  return {
    id: meta.name,
    name: meta.name,
    mcVersion: meta.mcVersion,
    loader: meta.loader,
    loaderVersion: meta.loaderVersion,
    extraLoaders: creationExtraLoaders(meta),
    releaseType: null,
    javaMajor: null,
    quickPlay: null,
    description: null,
    cover: meta.cover,
    coverImage: null,
    coverImageHue: null,
    background: "follow",
    backgroundImage: null,
    pinned,
    status: "installing",
    brokenReason: null,
    unrepairableReason: null,
    unrepairableKind: null,
    renameTo: null,
    createdAt,
    lastPlayedAt: null,
    playtimeMin: 0,
    playError: null,
    dirError: null,
    modCount: null,
    worldCount: null,
    resourcePackCount: null,
    isolated: null,
    nameOnJavaPath: true,
    memoryMb: null,
    isolationSetting: null,
    modpack: null,
    modpackError: null,
    lastCrashAt: null,
    lastCrashError: null,
    activity: "installing",
    usedBy: null,
    baseBusy: null,
    settingsError: null,
    incomplete: null,
    placeholder: true,
  };
}

/**
 * 原始状态到对外状态的派生，按输入分别记忆。下载进度每个任务约 100 ms 一次、游戏日志每 100 ms 一批，
 * 每次都会换掉原始状态；如果每次都重建实例对象，按 state.instances 做依赖或做选择的组件就跟着每秒重渲染十次。
 *
 * - 实例列表：扫描结果、固定列表、入队上下文都是同一份引用，活动任务的集合（id 与所挂实例）也没变时，整份复用上一次的。
 * - 必须重算时按实例增量：一个实例的扫描结果、固定与否、活动任务带来的状态（安装中、备份中或改动中）都没变，就复用上一次的那个对象。
 */
export class StateDeriver {
  private lastInputs: { scanned: InstanceSummary[]; pins: string[]; taskMeta: RawState["taskMeta"]; landing: RawState["landing"]; activeKey: string } | null = null;
  private lastView: InstancesView | null = null;
  private scannedCache = new Map<string, { base: InstanceSummary; pinned: boolean; effect: TaskEffect; creation: CreationMeta | null; value: InstanceSummary }>();
  private placeholderCache = new Map<string, { meta: TaskMeta; createdAt: number; pinned: boolean; value: InstanceSummary }>();

  derive(raw: RawState): LauncherState {
    const { instances, sidebarPins, unsavedPins } = this.instancesView(raw);
    const selected = raw.settings === null ? null : raw.settings.selectedVersion;
    let packSyncLaunches: LauncherState["packSyncLaunches"] | undefined;
    return {
      status: raw.status,
      settings: raw.settings,
      accounts: raw.accounts,
      currentAccountId: raw.currentAccountId,
      instances,
      selectedInstanceId: selected !== null && instances.some((i) => i.id === selected) ? selected : null,
      sidebarPins,
      unsavedPins,
      firstRun: raw.firstRun,
      sessions: raw.sessions,
      tasks: raw.tasks,
      landingTaskIds: raw.landing,
      unseenFailures: countUnseen(raw.tasks, raw.unseenFailures),
      toasts: raw.toasts.items,
      login: raw.login,
      launchPrompt: raw.launchPrompt,
      packChecks: raw.packChecks,
      get packSyncLaunches() {
        packSyncLaunches ??= pendingPackSyncLaunches(raw);
        return packSyncLaunches;
      },
      packEntryHints: raw.packEntryHints,
      lastRename: raw.lastRename,
      lastMove: raw.lastMove,
    };
  }

  private instancesView(raw: RawState): InstancesView {
    const active = raw.tasks.filter(isActiveTask);
    const activeKey = active.map((t) => `${t.id}|${t.spec.command}|${t.instanceId === null ? "" : t.instanceId}`).join("\n");
    const last = this.lastInputs;
    if (
      this.lastView !== null &&
      last !== null &&
      last.scanned === raw.scanned &&
      last.pins === raw.pins &&
      last.taskMeta === raw.taskMeta &&
      last.landing === raw.landing &&
      last.activeKey === activeKey
    ) {
      return this.lastView;
    }
    const view = this.compute(raw, active);
    this.lastInputs = { scanned: raw.scanned, pins: raw.pins, taskMeta: raw.taskMeta, landing: raw.landing, activeKey };
    // 内容没变就连数组一起复用：例如一个下载任务结束、另一个开始，但它们挂的实例不变
    const prev = this.lastView;
    this.lastView =
      prev !== null && sameItems(prev.instances, view.instances) && sameItems(prev.sidebarPins, view.sidebarPins) && sameItems(prev.unsavedPins, view.unsavedPins)
        ? prev
        : {
            instances: prev !== null && sameItems(prev.instances, view.instances) ? prev.instances : view.instances,
            sidebarPins: prev !== null && sameItems(prev.sidebarPins, view.sidebarPins) ? prev.sidebarPins : view.sidebarPins,
            unsavedPins: prev !== null && sameItems(prev.unsavedPins, view.unsavedPins) ? prev.unsavedPins : view.unsavedPins,
          };
    return this.lastView;
  }

  private compute(raw: RawState, active: readonly Task[]): InstancesView {
    const installing = new Set<string>();
    const moving = new Set<string>();
    const cloning = new Set<string>();
    const backingUp = new Set<string>();
    const modifying = new Set<string>();
    const creating = new Map<string, CreationMeta>();
    for (const t of active) {
      if (t.instanceId === null) continue;
      const command = t.spec.command;
      (INSTANCE_TASK_COMMANDS.has(command)
        ? installing
        : command === MOVE_TASK_COMMAND
          ? moving
          : command === CLONE_TASK_COMMAND
            ? cloning
            : WORLD_TASK_COMMANDS.has(command)
              ? backingUp
              : modifying
      ).add(t.instanceId.toLowerCase());
      // 复制存档到别的实例：后端开工时连目标一起记为 backing_up，排着的也先按它呈现
      const copyTarget = copyWorldsTarget(t);
      if (copyTarget !== null) backingUp.add(copyTarget.toLowerCase());
      const meta = raw.taskMeta[t.id];
      if (meta !== undefined && (meta.type === "create" || meta.type === "modpack")) creating.set(meta.name.toLowerCase(), meta);
    }
    // 成功的新建、导入与补全在落地重扫落定之前照旧算安装中（见 RawState.landing）；失败的不算：没装成就不再说在装
    for (const id of raw.landing) {
      const t = raw.tasks.find((task) => task.id === id);
      if (t === undefined || t.status !== "done" || t.instanceId === null || !INSTANCE_TASK_COMMANDS.has(t.spec.command)) continue;
      installing.add(t.instanceId.toLowerCase());
      const meta = raw.taskMeta[t.id];
      if (meta !== undefined && (meta.type === "create" || meta.type === "modpack")) creating.set(meta.name.toLowerCase(), meta);
    }
    // 新建与导入从入队起到结束触发的重扫落定（RawState.landing，不论成败）；同名的只认排在前面的那个任务
    const sidebarPins = [...raw.pins];
    const unsavedPins: string[] = [];
    const landing = new Set(raw.landing);
    const creations: { task: Task; meta: CreationMeta }[] = [];
    const named = new Set<string>();
    for (const task of raw.tasks) {
      if (!isActiveTask(task) && !landing.has(task.id)) continue;
      const meta = raw.taskMeta[task.id];
      if (meta === undefined || (meta.type !== "create" && meta.type !== "modpack")) continue;
      if (named.has(meta.name.toLowerCase())) continue;
      named.add(meta.name.toLowerCase());
      creations.push({ task, meta });
      // 自动固定跟着任务走、不跟着占位项走：装到一半的目录被别的重扫扫到时扫描项接替了占位项，新实例照样排在侧栏末尾
      if (meta.autoPin && sidebarPins.length < SIDEBAR_PIN_LIMIT && !sidebarPins.includes(meta.name)) {
        sidebarPins.push(meta.name);
        unsavedPins.push(meta.name);
      }
    }

    const scannedCache = new Map<string, { base: InstanceSummary; pinned: boolean; effect: TaskEffect; creation: CreationMeta | null; value: InstanceSummary }>();
    const instances: InstanceSummary[] = raw.scanned.map((base) => {
      const key = base.id.toLowerCase();
      const effect: TaskEffect = installing.has(key)
        ? "installing"
        : moving.has(key)
          ? "moving"
          : cloning.has(key)
            ? "cloning"
            : backingUp.has(key)
              ? "backing_up"
              : modifying.has(key)
                ? "modifying"
                : null;
      const pinned = sidebarPins.includes(base.id);
      const found = creating.get(key);
      const creation = found === undefined ? null : found;
      const cached = this.scannedCache.get(base.id);
      const value =
        cached !== undefined && cached.base === base && cached.pinned === pinned && cached.effect === effect && cached.creation === creation
          ? cached.value
          : applyTaskEffect(base, pinned, effect, creation);
      scannedCache.set(base.id, { base, pinned, effect, creation, value });
      return value;
    });
    this.scannedCache = scannedCache;

    const known = new Set(instances.map((i) => i.id.toLowerCase()));
    const placeholderCache = new Map<string, { meta: TaskMeta; createdAt: number; pinned: boolean; value: InstanceSummary }>();
    for (const { task, meta } of creations) {
      if (known.has(meta.name.toLowerCase())) continue;
      const pinned = sidebarPins.includes(meta.name);
      const cached = this.placeholderCache.get(task.id);
      const value =
        cached !== undefined && cached.meta === meta && cached.createdAt === task.createdAt && cached.pinned === pinned
          ? cached.value
          : placeholderOf(meta, task.createdAt, pinned);
      placeholderCache.set(task.id, { meta, createdAt: task.createdAt, pinned, value });
      instances.push(value);
    }
    this.placeholderCache = placeholderCache;
    return { instances, sidebarPins, unsavedPins };
  }
}

function sameItems<T>(a: readonly T[], b: readonly T[]): boolean {
  return a.length === b.length && a.every((item, i) => item === b[i]);
}

function pendingPackSyncLaunches(raw: RawState): LauncherState["packSyncLaunches"] {
  const launches = new Map<string, launchIpc.QuickPlayArg | null>();
  if (raw.settings === null) return launches;
  for (const task of raw.tasks) {
    const meta = raw.taskMeta[task.id];
    if (meta?.type !== "modpack_update" || meta.launchAfter === undefined || task.gameDir === null || !sameGameDir(task.gameDir, raw.settings.gameDir)) continue;
    if (isActiveTask(task) || (task.status === "done" && raw.landing.includes(task.id))) launches.set(meta.instanceId, meta.launchAfter.quickPlay);
  }
  return launches;
}
