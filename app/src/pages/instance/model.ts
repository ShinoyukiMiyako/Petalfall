// 实例详情页的派生计算：纯函数，不碰 React 与状态容器，五个标签页与头图共用同一份判断。
// 输入一律是状态层给出的领域模型与 DTO；页面组件只负责把这里的结论画出来。

import { isForgeBuiltinProvider, type JvmArgsPlace } from "../../copy/flows";
import type { InstanceSettings, InstanceSummary, Settings } from "../../domain/adapt";
import type { BaseBusyLock, InheritedLock } from "../../domain/instance-locks";
import { updateVersions } from "../../domain/mod-history";
import { samePath } from "../../domain/paths";
import { bestLocalRuntime, hasGraphicsApi, isHeapReserveFailure, isolationByPolicy, javaMajorFromDetail, memoryLowerTarget, memoryTarget, requiresLoaderVersion } from "../../domain/rules";
import type { LaunchAdmission, Task, TaskError, TaskStatus } from "../../domain/types";
import type { LaunchView, LaunchViewKind } from "../../launch/launchView";
import { compareText } from "../../lib/i18n";
import type { FinishedItem } from "../../lib/progress-display";
import type { GpuAdaptersDto, JavaInstallationDto } from "../../state/queries/catalog";
import type { ModVersionInfo } from "../../state/queries/discover";
import { sameAdmission } from "../../state/selectors";
import type { CrashClueDto, CrashReportDto, HistoryEvent, InstalledMod, PackOriginDto, RollbackCheck, UpdateCandidate, UpdateHold, WorldDto } from "../../state/queries/instance";
import type { ManagedModDto } from "../../state/queries/modpack";
import { isActiveTask, isStartedTask, MODPACK_SYNC_COMMANDS, packProjectKey, SUBSCRIBE_SIGNED_COMMAND } from "../../state/tasks";
import type { TableSort } from "../../ui/Table";
import { gpuSummary } from "../settings/java-model";
import { MODS_COPY, OVERVIEW_COPY } from "./copy";
import { rejectedArgPlace } from "./jvm-args-place";

// ---------------------------------------------------------------- 上次崩溃

/**
 * 「上次崩溃」只在这次崩溃之后没有再正常玩过、且此刻不在启动或运行时提示。崩溃报告不会被后续正常启动清空，
 * 所以要拿它和上次游玩比：崩溃那一局的退出时刻同时写进两边，之后正常结束的一局会把上次游玩推到更晚。
 * 游玩记录读不出时比不了，按还没再玩过算：多提示一次，好过把崩溃藏起来。
 * ranAfter：停在页面上时看到这份崩溃之后游戏又跑起来过（见 crashRanAfter）。正常退出后要等实例列表重读才知道新的上次游玩，
 * 那段空档里只比游玩时刻，提示会在运行结束时先亮回来、列表回来后再撤走；同一份崩溃时刻因此不再算数。
 */
export function isCrashActive(crashAt: number | null, lastPlayedAt: number | null, view: LaunchViewKind, ranAfter: number | null = null): boolean {
  if (crashAt === null) return false;
  if (view === "loading" || view === "running") return false;
  if (crashAt === ranAfter) return false;
  return lastPlayedAt === null || crashAt >= lastPlayedAt;
}

/**
 * 页面停留期间记下的「这份崩溃之后游戏又跑起来过」：看到运行中时记下此刻的崩溃时刻，交给 isCrashActive 的 ranAfter。
 * 又崩了一次就清掉：旧的那份重新算数，直到新报告到了换成新的崩溃时刻。列表与报告里的崩溃时刻读自同一份报告文件，同一次崩溃两边相等。
 */
export function crashRanAfter(prev: number | null, crashAt: number | null, view: LaunchViewKind): number | null {
  if (view === "running") return crashAt;
  if (view === "crashed") return null;
  return prev;
}

// ---------------------------------------------------------------- 删除

/**
 * 删除时随实例一起移入回收站的存档数，读不出为 null。实例列表里的存档数按工作目录数：隔离的实例工作目录
 * 就是实例文件夹；不隔离的共用 .minecraft/saves，删除实例不碰它们（实例文件夹里有存档时后端会强制隔离）。
 */
export function deletableWorldCount(inst: Pick<InstanceSummary, "isolated" | "worldCount">): number | null {
  if (inst.isolated === null || inst.worldCount === null) return null;
  return inst.isolated ? inst.worldCount : 0;
}

/** 改隔离设置的下一步：直接保存、先读一次预览再定、先弹窗。 */
export type IsolationSwitchStep = "save" | "probe" | "dialog";

/**
 * 把隔离设置改成 next 之前要不要先弹窗说明存档与游戏设置的去向：实例此刻共用 .minecraft，改完会换到自己的文件夹时，
 * 原位置的存档与键位、服务器列表都可以带过去。共用处有存档就弹窗；没有存档时那里仍可能有游戏设置文件，实例列表里看不出来，
 * 先读一次预览（probe），存档与设置文件都没有才直接切换。反过来从隔离换回共用时，实例文件夹里没有存档才换得了
 * （有的话后端强制隔离），没什么要说的。跟随全局时全局档位还没读到，推断不了，也按会换处理，换不换由预览说了算。
 */
export function isolationSwitchStep(inst: Pick<InstanceSummary, "isolated" | "worldCount" | "loader" | "extraLoaders" | "releaseType">, policy: Settings["isolationPolicy"] | null, next: InstanceSettings["isolation"]): IsolationSwitchStep {
  if (inst.isolated !== false || inst.worldCount === null) return "save";
  const moves = next === "enabled" || (next === "follow_global" && (policy === null || isolationByPolicy(policy, inst)));
  if (!moves) return "save";
  return inst.worldCount === 0 ? "probe" : "dialog";
}

// ---------------------------------------------------------------- 锁定

/** 打开工作子目录与写实例设置被什么挡住。 */
export type WorkLock = "installing" | "renaming" | "deleting" | "moving" | "cloning";

/**
 * 打开 mods、saves、logs 这类工作子目录（缺了要先建出来）与写实例设置时，后端以「改动中」占住实例：
 * 与安装、补全、改名、删除、移到别的游戏目录、复制互斥，与启动、运行和别的改动兼容。所以游戏运行中照常可用，只有这几种活动挡住它们；
 * 不提前禁用的话只能等后端以 instance_busy 拒绝后再报错。
 * installing：本实例的安装、补全或升级任务在排队或进行中（前端任务表或后端报告的活动）。排着的移动、复制任务由状态层记成
 * moving、cloning。
 */
export function workLock(installing: boolean, activity: InstanceSummary["activity"]): WorkLock | null {
  if (installing) return "installing";
  return activity === "renaming" || activity === "deleting" || activity === "moving" || activity === "cloning" ? activity : null;
}

// ---------------------------------------------------------------- 整页订阅的启动视图

/**
 * 整页按片订阅启动视图时的相等比较：只比页面自己画的判定（种类、加载阶段、结束原因、失败码、损坏原因、
 * 任务是哪一个、排没排上），不比进度。启动下载与安装、补全的进度每个任务约 100 ms 一次，
 * 每次都换一份会话或任务对象；按 launchViewEqual 比，头图、标签条与当前标签就跟着整页重渲染。
 * 所以页面拿到的视图里，会话与任务只是判定变化那一刻的快照：进度、速度、字节数可能是旧的，
 * 画进度的部件（胶囊、头图的安装标签、概览的安装横幅）各自订阅。
 */
export function pageViewEqual(a: LaunchView, b: LaunchView): boolean {
  switch (a.kind) {
    case "ready":
      return b.kind === "ready" && sameAdmission(a.admission, b.admission);
    case "checking":
      return b.kind === "checking" && a.since === b.since;
    case "loading":
      return b.kind === "loading" && a.phase === b.phase;
    case "running":
    case "crashed":
      return b.kind === a.kind;
    case "stopped":
      return b.kind === "stopped" && a.reason === b.reason;
    case "failed":
      return b.kind === "failed" && a.code === b.code && a.params === b.params;
    case "installing": {
      if (b.kind !== "installing" || a.queuePosition !== b.queuePosition) return false;
      if (a.task === null || b.task === null) return a.task === b.task;
      return a.task.id === b.task.id && a.task.status === b.task.status;
    }
    case "broken":
      return b.kind === "broken" && a.reason === b.reason && a.reimport === b.reimport;
  }
}

// ---------------------------------------------------------------- 标签切换的来向

/** 换标签时新面板从导航里的哪一侧进来：新标签排在旧标签之后为 1，之前为 -1。 */
export function tabStep<T>(order: readonly T[], from: T, to: T): 1 | -1 {
  const a = order.indexOf(from);
  const b = order.indexOf(to);
  if (a < 0 || b < 0) throw new Error(`标签 ${String(from)} 或 ${String(to)} 不在标签顺序里`);
  return b > a ? 1 : -1;
}

// ---------------------------------------------------------------- 概览横幅

export type OverviewBannerKind = "failed" | "crashed" | "broken" | "installing" | "checking";

/** 每页至多一条横幅，多个条件同时成立时取最高严重度：启动失败与上次崩溃（danger）> 损坏（warn）> 安装中与检查更新（info）。 */
export function overviewBanner(view: LaunchViewKind, crashActive: boolean): OverviewBannerKind | null {
  if (view === "failed") return "failed";
  if (crashActive) return "crashed";
  if (view === "broken") return "broken";
  if (view === "installing") return "installing";
  if (view === "checking") return "checking";
  return null;
}

// ---------------------------------------------------------------- 存档直达

export type EnterWorldBlock =
  | "installing"
  | "broken"
  | "unknownVersion"
  | "legacy"
  | "moving"
  | "cloning"
  | "backingUp"
  | InheritedLock
  | BaseBusyLock
  | "checking"
  | "launching"
  | "running"
  | LaunchAdmission;

/**
 * 存档行「进入」此刻为什么不能点；能点为 null。自上而下取第一条：实例自身的状态先于版本能力，版本能力先于进行中的
 * 备份、基底、启动前整合包检查与这一局的会话，最后是准入规则（admission，由 launchAdmission 算：另一局正在加载，或另一局占着同一个工作目录）。
 * 别的实例只是在跑、又不与它共用工作目录时照常能点，两局并存。
 *
 * 移到别的游戏目录、复制、备份或恢复期间、别的实例正以它为基底、继承链上的基底正忙时后端以 instance_busy 拒绝启动，被准入挡住时后端报 busy，
 * 这里与启动入口一样提前禁用。worldTask 是前端排着或进行中的存档任务：后端还没报 backing_up 时就点进入，会正好撞上马上要占实例的那个任务。
 */
export function enterWorldBlock(
  inst: Pick<InstanceSummary, "status" | "quickPlay" | "activity" | "usedBy" | "baseBusy">,
  view: LaunchViewKind,
  worldTask: boolean,
  admission: LaunchAdmission | null,
): EnterWorldBlock | null {
  if (inst.status === "installing") return "installing";
  if (inst.status === "broken") return "broken";
  if (inst.quickPlay === null) return "unknownVersion";
  if (!inst.quickPlay.singleplayer) return "legacy";
  if (inst.activity === "moving") return "moving";
  if (inst.activity === "cloning") return "cloning";
  if (inst.activity === "backing_up" || worldTask) return "backingUp";
  if (inst.usedBy !== null) return { kind: "inherited", usedBy: inst.usedBy };
  if (inst.baseBusy !== null) return { kind: "base_busy", base: inst.baseBusy.id, activity: inst.baseBusy.activity };
  if (view === "checking") return "checking";
  if (view === "loading") return "launching";
  if (view === "running") return "running";
  return admission;
}

// ---------------------------------------------------------------- 新建与导入还没装好

/** 新建实例、导入整合包、订阅签名整合包与从其他启动器导入：它们的任务挂在一个还没装好的实例名下。补全不在其中，补全的实例原本就装好过、内容都在。 */
export const CREATE_COMMANDS: ReadonlySet<string> = new Set(["install_version", "install_modpack", "import_foreign_instance", SUBSCRIBE_SIGNED_COMMAND]);

/**
 * 页面整份订阅时只取新建或导入任务的这几项。进度、速度每个任务约 100 ms 变一次，不在里面：
 * 概览的安装横幅自己订阅进度，头图、标签条与标签内容不随它重渲染。
 */
export interface CreationRef {
  id: string;
  status: TaskStatus;
  title: string;
  modpack: boolean;
  error: TaskError | null;
  /** 结束的时刻；还在排队或在跑时为 null。 */
  finishedAt: number | null;
}

/** 挂在这个实例名下的新建或导入任务：进行中的优先（重试还是同一个任务）；都已结束时取最近建的那个。 */
export function creationRef(tasks: readonly Task[], instanceId: string): CreationRef | null {
  let pick: Task | null = null;
  for (const task of tasks) {
    if (task.instanceId !== instanceId || !CREATE_COMMANDS.has(task.spec.command)) continue;
    if (isActiveTask(task)) {
      pick = task;
      break;
    }
    if (pick === null || task.createdAt >= pick.createdAt) pick = task;
  }
  if (pick === null) return null;
  return {
    id: pick.id,
    status: pick.status,
    title: pick.title,
    modpack: pick.spec.command === "install_modpack" || pick.spec.command === SUBSCRIBE_SIGNED_COMMAND,
    error: pick.error,
    finishedAt: pick.finishedAt,
  };
}

export function creationRefEqual(a: CreationRef | null, b: CreationRef | null): boolean {
  if (a === null || b === null) return a === b;
  const sameError = a.error === null || b.error === null ? a.error === b.error : a.error.code === b.error.code && a.error.message === b.error.message;
  return a.id === b.id && a.status === b.status && a.title === b.title && a.modpack === b.modpack && sameError && a.finishedAt === b.finishedAt;
}

/** 交给 lib/progress-display 的 useFinishing：已完成的新建或导入任务，其余情形为空。 */
export function creationFinished(creation: CreationRef | null): FinishedItem[] {
  if (creation === null || creation.status !== "done") return [];
  if (creation.finishedAt === null) throw new Error(`已完成的任务 ${creation.id} 没有完成时刻`);
  return [{ id: creation.id, finishedAt: creation.finishedAt }];
}

/**
 * 新建或导入任务刚完成、还在收尾（finishing 为 useFinishing 给出的集合）时，页面照旧按在跑画：概览的安装横幅留在原处
 * 把进度推满、停一拍，再换成落地说明或正常内容，不在完成那一刻（落地重扫回来得快时连说明卡一起）整块换掉。
 */
export function heldInstallStage(stage: InstallStage, creation: CreationRef | null, finishing: ReadonlySet<string>): InstallStage {
  if (creation === null || creation.status !== "done" || !finishing.has(creation.id)) return stage;
  return { kind: "running", title: creation.title };
}

/**
 * 扫描里的 installing 是不是整合包的更新、回滚或收尾占着的。后端对新建、导入与这三条任务都以 installing 占住实例；任务表按入队
 * 与重试的先后排，同一实例上它们互斥，这个实例上排在最后的那条是这三条之一，占着实例的就是它。这时实例早已装好，标签照常画，
 * 任务由概览的横幅呈现。实例被删掉后又以同名新建、导入时，排在最后的是新建或导入，扫描里的 installing 照旧算它的。
 */
export function modpackSyncHolds(tasks: readonly Task[], instanceId: string): boolean {
  let latest: Task | null = null;
  for (const task of tasks) {
    if (task.instanceId === instanceId && (CREATE_COMMANDS.has(task.spec.command) || MODPACK_SYNC_COMMANDS.has(task.spec.command))) latest = task;
  }
  return latest !== null && MODPACK_SYNC_COMMANDS.has(latest.spec.command);
}

/**
 * 实例详情的标签此刻能不能画正常内容。modpackSync 为 modpackSyncHolds 的结果。
 *
 * - queued / running：新建或导入任务还在排队或在跑。占位项盘上没有目录；扫到了目录的，那也只是装了一半的现场。
 * - landing：任务已经结束，结束后的那次重扫还没回来。扫到的是装好的实例、留着未完成标记的实例，还是什么都没有，扫完才知道。
 * - failed：状态层在任务失败后仍留着占位项（盘上什么都没留下），给原因与重试。
 * - none：实例装好了，或者是个扫得到的损坏实例（失败的新建会留下带未完成标记的目录，由损坏横幅给出原因与修复）。
 */
export type InstallStage =
  | { kind: "none" }
  | { kind: "queued" | "running"; title: string }
  | { kind: "landing" }
  | { kind: "failed"; taskId: string; modpack: boolean; error: TaskError };

export function installStage(inst: Pick<InstanceSummary, "id" | "placeholder" | "activity">, creation: CreationRef | null, modpackSync: boolean): InstallStage {
  // 暂停着的新建与导入照样是在跑：命令没返回，实例目录还是装了一半的现场
  if (creation !== null && creation.status === "queued") return { kind: "queued", title: creation.title };
  if (creation !== null && isStartedTask(creation)) return { kind: "running", title: creation.title };
  if (inst.placeholder) {
    if (creation === null) throw new Error(`占位实例「${inst.id}」没有对应的新建或导入任务`);
    if (creation.status !== "failed") return { kind: "landing" };
    if (creation.error === null) throw new Error(`失败的任务 ${creation.id} 没有记下失败原因`);
    return { kind: "failed", taskId: creation.id, modpack: creation.modpack, error: creation.error };
  }
  // 后端在新建、导入期间占着实例名，扫描结果里记着 installing；前端的任务却已经结束，说明这份扫描是任务结束前的。
  // 整合包的更新、回滚与收尾同样以 installing 占住实例，扫描里的 installing 是它们的时照常画
  if (inst.activity === "installing" && !modpackSync) return { kind: "landing" };
  return { kind: "none" };
}

// ---------------------------------------------------------------- 游玩

const WEEK_MS = 7 * 24 * 60 * 60 * 1000;

/** 平均每周游玩小时数：按创建至今的周数，不足一周按一周算。 */
export function weeklyHours(playtimeMin: number, createdAt: number, now: number): string {
  const weeks = Math.max(1, (now - createdAt) / WEEK_MS);
  return (playtimeMin / 60 / weeks).toFixed(1);
}

/** 累计游玩格的说明。时长按分钟取整，玩过一局也可能是 0：是否玩过看上次游玩。没有创建时间就算不出周均，返回 null。 */
export function playtimeNote(inst: Pick<InstanceSummary, "lastPlayedAt" | "createdAt"> & { playtimeMin: number }, now: number): string | null {
  if (inst.playtimeMin === 0) return inst.lastPlayedAt === null ? OVERVIEW_COPY.notStarted : OVERVIEW_COPY.underAMinute;
  return inst.createdAt === null ? null : OVERVIEW_COPY.perWeek(weeklyHours(inst.playtimeMin, inst.createdAt, now));
}

// ---------------------------------------------------------------- 内存

/**
 * 实际生效的最大内存，与启动时的取值同一条规则：实例单独设置优先；否则全局开启自动分配时取推荐值，
 * 关闭时取全局固定值。推荐值来自后端的内存建议，与自动分配共用一个来源。
 */
export function effectiveMemoryMb(instanceMb: number | null, global: Settings["memory"], recommendedMb: number): number {
  if (instanceMb !== null) return instanceMb;
  return global.auto ? recommendedMb : global.maxMb;
}

// ---------------------------------------------------------------- Java

export type JavaFit = "match" | "higher" | "lower";

/** 运行时与要求的匹配：相等能跑；更高多半能跑但旧版 Forge 会报错；更低无法启动。 */
export function javaFit(major: number, required: number): JavaFit {
  if (major === required) return "match";
  return major > required ? "higher" : "lower";
}

/**
 * 自动选择会落到哪个运行时，与后端的挑选同一条规则：全局设置里指定了默认 Java 时一律用它；
 * 否则在主版本相等、文件齐全的候选里先挑 64 位、再挑版本号最高的；一个都没有时启动阶段自动下载。
 */
export type AutoJavaPick =
  | { kind: "global"; path: string; runtime: JavaInstallationDto | null }
  | { kind: "local"; runtime: JavaInstallationDto }
  | { kind: "download" };

export function autoJavaPick(runtimes: readonly JavaInstallationDto[], required: number, defaultJava: string, javaAuto: string): AutoJavaPick {
  if (defaultJava !== javaAuto) {
    const runtime = runtimes.find((r) => samePath(r.path, defaultJava));
    return { kind: "global", path: defaultJava, runtime: runtime === undefined ? null : runtime };
  }
  const best = bestLocalRuntime(runtimes, required);
  return best === null ? { kind: "download" } : { kind: "local", runtime: best };
}

export type JavaChoice =
  | { auto: true; pick: AutoJavaPick }
  /** 固定了路径；runtime 为 null 表示那个 Java 已不在本机（被卸载或移动）。 */
  | { auto: false; path: string; runtime: JavaInstallationDto | null };

export function javaChoice(settingsJava: string, runtimes: readonly JavaInstallationDto[], required: number, defaultJava: string, javaAuto: string): JavaChoice {
  if (settingsJava === javaAuto) return { auto: true, pick: autoJavaPick(runtimes, required, defaultJava, javaAuto) };
  const runtime = runtimes.find((r) => samePath(r.path, settingsJava));
  return { auto: false, path: settingsJava, runtime: runtime === undefined ? null : runtime };
}

/** 这次会用到的运行时；自动且本机没有（要下载）、或固定的已不在本机时为 null。 */
export function chosenRuntime(choice: JavaChoice): JavaInstallationDto | null {
  if (!choice.auto) return choice.runtime;
  return choice.pick.kind === "download" ? null : choice.pick.runtime;
}

/** JVM 预设可用性判断用的主版本：实际生效的运行时；本机还没有时取要求版本（会下载的就是它）。 */
export function effectiveJavaMajor(choice: JavaChoice, required: number): number {
  const runtime = chosenRuntime(choice);
  return runtime === null ? required : runtime.version.major;
}

// ---------------------------------------------------------------- JVM 参数

export type JvmPresetKey = "g1" | "zgc" | "pretouch" | "utf8";

/** 分代 ZGC 从 Java 21 起可用；Java 23 起分代成为唯一模式，-XX:+ZGenerational 已被移除，再写会让 JVM 报错退出。 */
export const ZGC_MIN_JAVA = 21;
const ZGC_GENERATIONAL_DEFAULT_JAVA = 23;

/** 预设对应的参数片段；当前 Java 不支持时为 null。 */
export function presetFlags(key: JvmPresetKey, javaMajor: number): readonly string[] | null {
  switch (key) {
    case "g1":
      return ["-XX:+UseG1GC"];
    case "zgc":
      if (javaMajor < ZGC_MIN_JAVA) return null;
      return javaMajor >= ZGC_GENERATIONAL_DEFAULT_JAVA ? ["-XX:+UseZGC"] : ["-XX:+UseZGC", "-XX:+ZGenerational"];
    case "pretouch":
      return ["-XX:+AlwaysPreTouch"];
    case "utf8":
      return ["-Dfile.encoding=UTF-8"];
  }
}

export const JVM_PRESET_KEYS: readonly JvmPresetKey[] = ["g1", "zgc", "pretouch", "utf8"];

export function jvmTokens(text: string): string[] {
  return text.split(/\s+/).filter((t) => t !== "");
}

export function hasFlags(text: string, flags: readonly string[]): boolean {
  const tokens = jvmTokens(text);
  return flags.every((f) => tokens.includes(f));
}

/** 在参数里加入或移除一组片段；移除 ZGC 时连同可能残留的 -XX:+ZGenerational 一起去掉。 */
export function toggleFlags(text: string, flags: readonly string[]): string {
  const tokens = jvmTokens(text);
  if (flags.every((f) => tokens.includes(f))) {
    const drop = new Set(flags.includes("-XX:+UseZGC") ? [...flags, "-XX:+ZGenerational"] : flags);
    return tokens.filter((t) => !drop.has(t)).join(" ");
  }
  return [...tokens, ...flags.filter((f) => !tokens.includes(f))].join(" ");
}

/** 参数里自带堆大小：它们排在默认参数之后，会覆盖内存设置。 */
export function overridesHeap(text: string): boolean {
  // 只看 -Xmx、-Xms 本身：-Xmso 这类是别的选项，不碰堆大小
  return jvmTokens(text).some((t) => /^-Xm[xs](?![a-zA-Z])/.test(t));
}

/** 参数里写了 -Xmx：内存设置这时改不了这一局的最大内存。 */
export function setsMaxHeap(args: readonly string[]): boolean {
  return args.some((t) => t.startsWith("-Xmx"));
}

/** 这个实例的最大内存由全局参数里的 -Xmx 决定。全局参数排在实例参数之前，Java 取最后一个 -Xmx：实例自己写了就以实例为准。 */
export function globalSetsMaxHeap(globalArgs: readonly string[], instanceArgs: string): boolean {
  return setsMaxHeap(globalArgs) && !setsMaxHeap(jvmTokens(instanceArgs));
}

// ---------------------------------------------------------------- 窗口

export const RESOLUTION_LIMITS = { width: { min: 320, max: 7680 }, height: { min: 240, max: 4320 } } as const;

export const RESOLUTION_PRESETS: readonly { width: number; height: number }[] = [
  { width: 854, height: 480 },
  { width: 1280, height: 720 },
  { width: 1600, height: 900 },
  { width: 1920, height: 1080 },
];

/** 哪里都没指定时的窗口尺寸，与后端 Resolution::default() 一致。 */
export const DEFAULT_RESOLUTION = { width: 1280, height: 720 } as const;

/** 窗口尺寸与全屏是否跟随全局。没记过选择的旧设置与后端同一个推断：未全屏且仍是默认尺寸，视为没改过、跟随全局。 */
export function followsGlobalWindow({ windowFollowsGlobal, resolution, fullscreen }: Pick<InstanceSettings, "windowFollowsGlobal" | "resolution" | "fullscreen">): boolean {
  if (windowFollowsGlobal !== null) return windowFollowsGlobal;
  return !fullscreen && resolution.width === DEFAULT_RESOLUTION.width && resolution.height === DEFAULT_RESOLUTION.height;
}

/** 跟随全局的实例启动时用的窗口尺寸与全屏。 */
export function globalWindow({ defaultResolution, defaultFullscreen }: Pick<Settings, "defaultResolution" | "defaultFullscreen">): Pick<InstanceSettings, "resolution" | "fullscreen"> {
  return { resolution: defaultResolution === null ? DEFAULT_RESOLUTION : defaultResolution, fullscreen: defaultFullscreen };
}

/** 输入框里的像素值：只认十进制整数且在范围内，否则为 null（提交时恢复原值）。 */
export function parseDimension(text: string, limit: { min: number; max: number }): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const value = Number(trimmed);
  return value >= limit.min && value <= limit.max ? value : null;
}

// ---------------------------------------------------------------- 路径

/** 实例文件夹：<游戏目录>/versions/<实例 id>，分隔符沿用游戏目录自己的写法。 */
export function instanceFolderPath(gameDir: string, id: string): string {
  const sep = gameDir.includes("\\") ? "\\" : "/";
  const base = gameDir.endsWith(sep) ? gameDir.slice(0, -1) : gameDir;
  return `${base}${sep}versions${sep}${id}`;
}

// ---------------------------------------------------------------- Mod

const DISABLED_SUFFIX = ".disabled";

/** 启用态文件名：更新候选按它对齐，停用的文件在磁盘上多一个 .disabled。 */
export function enabledFileName(fileName: string): string {
  return fileName.endsWith(DISABLED_SUFFIX) ? fileName.slice(0, -DISABLED_SUFFIX.length) : fileName;
}

/** 停用后的文件名：后端把文件改名为 <文件名>.disabled。 */
export function disabledFileName(fileName: string): string {
  return fileName.endsWith(DISABLED_SUFFIX) ? fileName : `${fileName}${DISABLED_SUFFIX}`;
}

/** 换 Mod 版本的两种任务：单个更新，与「全部更新」合成的组合任务。 */
export const MOD_UPDATE_COMMANDS: ReadonlySet<string> = new Set(["update_mod", "update_mods"]);

/**
 * 这个实例上排队或进行中的 Mod 更新任务。有它在时「全部更新」不能再点：检查更新还会把正在换的文件列进去，
 * 组合任务按旧文件名再换一遍，同一个文件被两个任务同时改。
 */
export function isPendingModUpdate(task: Task, instanceId: string): boolean {
  return task.instanceId === instanceId && MOD_UPDATE_COMMANDS.has(task.spec.command) && isActiveTask(task);
}

function fileStem(fileName: string): string {
  return enabledFileName(fileName).replace(/\.jar$/i, "");
}

export interface ModRow {
  fileName: string;
  enabled: boolean;
  /** 元数据名 → 平台标题 → 文件名去掉扩展名。 */
  name: string;
  version: string | null;
  author: string | null;
  summary: string | null;
  iconUrl: string | null;
  /** 回落底座的色相种子：mod id 优先，没有元数据时用文件名。 */
  seed: string;
  platform: "modrinth" | "curseforge" | null;
  projectId: string | null;
  /** 卷宗里记的当前平台版本；本地文件没有来源记录，为 null。 */
  versionId: string | null;
  /** 作为谁的前置被带进来的（那个 Mod 的显示名）；对不上已装 Mod 时为 null。 */
  dependencyOf: string | null;
  /** 带它进来的工程 id（对不上已装 Mod 时也保留，用于移除确认里的说明）。 */
  dependencyOfProject: string | null;
  /** 已忽略更新与锁在当前版本上的行恒为 null：设置刚改、可更新项还没重取时也不再给「更新」。 */
  update: UpdateCandidate | null;
  size: number;
  modId: string | null;
  /** 装进实例的时刻（毫秒）：有来源记录取卷宗里的原值，本地文件取文件修改时刻。 */
  addedAt: number;
  /** 检查更新时的处理；本地文件没有来源记录，恒为 null。 */
  hold: UpdateHold | null;
  /** 在整合包记录里：managed 为整合包放入的原样，modified 为之后单独改过；不在记录里为 null。由 markPackRows 标上。 */
  pack: PackMark | null;
}

export type PackMark = "managed" | "modified";

export function modName(mod: InstalledMod): string {
  if (mod.metadata !== null && mod.metadata.name !== null && mod.metadata.name.trim() !== "") return mod.metadata.name;
  if (mod.source !== null && mod.source.title !== null && mod.source.title.trim() !== "") return mod.source.title;
  return fileStem(mod.file_name);
}

/** 已装 Mod 的列表行，按名称（中文排序规则）升序。updates 为 null 表示还没查过更新。 */
export function modRows(mods: readonly InstalledMod[], updates: readonly UpdateCandidate[] | null): ModRow[] {
  const nameByProject = new Map<string, string>();
  for (const m of mods) if (m.source !== null) nameByProject.set(m.source.project_id, modName(m));
  const rows = mods.map((m): ModRow => {
    const meta = m.metadata;
    const source = m.source;
    const depProject = source === null ? null : source.dependency_of;
    const depName = depProject === null ? undefined : nameByProject.get(depProject);
    const hold = source === null ? null : source.update_hold;
    const silenced = silencesUpdates(hold, source === null ? null : source.version_id);
    const update = updates === null || silenced ? undefined : updates.find((u) => u.file_name === enabledFileName(m.file_name));
    const version = meta !== null && meta.version !== null ? meta.version : source !== null ? source.version_number : null;
    return {
      fileName: m.file_name,
      enabled: m.enabled,
      name: modName(m),
      version,
      author: meta !== null && meta.authors.length > 0 ? meta.authors.join(", ") : null,
      summary: meta !== null && meta.description !== null && meta.description.trim() !== "" ? meta.description.trim() : null,
      iconUrl: m.icon_url,
      seed: meta !== null ? meta.mod_id : enabledFileName(m.file_name),
      platform: source === null ? null : source.platform,
      projectId: source === null ? null : source.project_id,
      versionId: source === null ? null : source.version_id,
      dependencyOf: depName === undefined ? null : depName,
      dependencyOfProject: depProject,
      update: update === undefined ? null : update,
      size: m.size,
      modId: meta === null ? null : meta.mod_id,
      addedAt: source === null ? m.modified_ms : source.installed_at * 1000,
      hold,
      pack: null,
    };
  });
  return rows.sort((a, b) => compareText(a.name, b.name) || a.fileName.localeCompare(b.fileName));
}

/**
 * 按整合包记录给行标上整合包归属。记录里的文件名是启用态写法，与行的启用态文件名不分大小写比：停用的 Mod 一样认得出，
 * 玩家在资源管理器里改了大小写的也不丢。标记没变的行沿用原对象，交给页面按引用比对的重画判断。
 */
export function markPackRows(rows: readonly ModRow[], managed: readonly ManagedModDto[]): ModRow[] {
  const marks = new Map<string, PackMark>(managed.map((m) => [m.file_name.toLowerCase(), m.modified ? "modified" : "managed"]));
  return rows.map((r) => {
    const mark = marks.get(enabledFileName(r.fileName).toLowerCase());
    const pack = mark === undefined ? null : mark;
    return pack === r.pack ? r : { ...r, pack };
  });
}

/** 行里来自整合包的个数（移除确认与更新预览的补句用）。 */
export function packModCount(rows: readonly Pick<ModRow, "pack">[]): number {
  return rows.filter((r) => r.pack !== null).length;
}

/**
 * Mod 总数与列表是否不全。实例摘要里的 modCount 与列表同源（mods 目录里的 .jar 与 .jar.disabled），
 * 自建实例的列表就是全部，两者对不上只说明摘要是早些时候扫的，以刚扫出的列表为准。
 * 只有整合包实例的列表才可能只列出代表（其余由整合包统一管理），这时总数取摘要与列表中较大的一个。
 */
export function modTotals(inst: Pick<InstanceSummary, "modCount" | "modpack">, listed: number): { total: number; partial: boolean } {
  if (inst.modpack === null || inst.modCount === null) return { total: listed, partial: false };
  const total = Math.max(inst.modCount, listed);
  return { total, partial: total > listed };
}

export type ModFilter = "all" | "enabled" | "disabled" | "outdated" | "silenced";

/** 忽略更新与锁在当前版本上一样没有可报的更新，后端也不查这两种；锁在别的版本上的仍会报出不晚于上限的新版本。 */
function silencesUpdates(hold: UpdateHold | null, versionId: string | null): boolean {
  return hold !== null && (hold.kind === "ignored" || hold.version_id === versionId);
}

function isSilenced(row: ModRow): boolean {
  return silencesUpdates(row.hold, row.versionId);
}

export function modCounts(rows: readonly ModRow[]): Readonly<Record<ModFilter, number>> {
  const enabled = rows.filter((r) => r.enabled).length;
  return {
    all: rows.length,
    enabled,
    disabled: rows.length - enabled,
    outdated: rows.filter((r) => r.update !== null).length,
    silenced: rows.filter(isSilenced).length,
  };
}

/** 名称、作者、文件名、简介里不分大小写的子串匹配，再叠加状态筛选。 */
export function filterMods(rows: readonly ModRow[], query: string, filter: ModFilter): ModRow[] {
  const q = query.trim().toLowerCase();
  return rows.filter((r) => {
    if (filter === "enabled" && !r.enabled) return false;
    if (filter === "disabled" && r.enabled) return false;
    if (filter === "outdated" && r.update === null) return false;
    if (filter === "silenced" && !isSilenced(r)) return false;
    if (q === "") return true;
    return [r.name, r.author, r.fileName, r.summary].some((field) => field !== null && field.toLowerCase().includes(q));
  });
}

/** 移除确认要说明的两层关系：它带进来的前置会保留；把它当前置的 Mod 可能加载不了。 */
export function removalRelations(row: ModRow, rows: readonly ModRow[]): { broughtIn: string[]; dependents: string[] } {
  const broughtIn = row.projectId === null ? [] : rows.filter((r) => r.dependencyOfProject === row.projectId && r.fileName !== row.fileName).map((r) => r.name);
  const dependents = row.dependencyOf === null ? [] : [row.dependencyOf];
  return { broughtIn, dependents };
}

/**
 * 批量移除的两层关系，只说没被一起选中的：选中项带进来的前置会保留；把选中项当前置的 Mod 可能加载不了。
 * 一起选中的已经要一并移除，提醒它们没有意义。名字按出现顺序去重。
 */
export function batchRemovalRelations(selected: readonly ModRow[], rows: readonly ModRow[]): { broughtIn: string[]; dependents: string[] } {
  const chosen = new Set(selected.map((r) => r.fileName));
  const projects = new Set(selected.flatMap((r) => (r.projectId === null ? [] : [r.projectId])));
  const broughtIn = rows.filter((r) => !chosen.has(r.fileName) && r.dependencyOfProject !== null && projects.has(r.dependencyOfProject)).map((r) => r.name);
  const dependents = selected.flatMap((s) =>
    s.dependencyOfProject === null ? [] : rows.filter((r) => r.projectId === s.dependencyOfProject && !chosen.has(r.fileName)).map((r) => r.name),
  );
  return { broughtIn: [...new Set(broughtIn)], dependents: [...new Set(dependents)] };
}

/** 批量操作条四个按钮的禁用原因；undefined 为可用。锁住时四个都沿用单行操作的锁定原因。 */
export interface BatchAvailability {
  enable: string | undefined;
  disable: string | undefined;
  update: string | undefined;
  remove: string | undefined;
}

export function batchAvailability(selected: readonly ModRow[], lock: string | undefined, isUpdating: (row: ModRow) => boolean): BatchAvailability {
  if (selected.length === 0) throw new Error("没有选中的 Mod 时不显示批量操作条");
  if (lock !== undefined) return { enable: lock, disable: lock, update: lock, remove: lock };
  // 已在更新的不进更新预览：选中的可更新项全在更新时打开也是一张空表
  const updatable = selected.filter((r) => r.update !== null);
  return {
    enable: selected.every((r) => r.enabled) ? MODS_COPY.batchAllEnabled : undefined,
    disable: selected.every((r) => !r.enabled) ? MODS_COPY.batchAllDisabled : undefined,
    update: updatable.length === 0 ? MODS_COPY.batchNoUpdates : updatable.every(isUpdating) ? MODS_COPY.batchAllUpdating : undefined,
    remove: undefined,
  };
}

/** 能锁定版本的行：有来源、尚未设置更新检查。忽略更新的要先恢复检查，锁定与忽略各有各的撤销。 */
export function lockableRows(rows: readonly ModRow[]): ModRow[] {
  return rows.filter((r) => r.platform !== null && r.hold === null);
}

/** 已锁定版本的行。 */
export function lockedRows(rows: readonly ModRow[]): ModRow[] {
  return rows.filter((r) => r.hold !== null && r.hold.kind === "pinned");
}

/**
 * 批量操作条「锁定版本」「取消锁定」的禁用原因；undefined 为可用。只改记录、不碰 jar，锁的是更新检查设置的那一条
 * （holdLock），游戏运行不挡。选中项里没有能做的就带原因禁用，有就只对能做的那几个做。
 */
export function batchLockAvailability(selected: readonly ModRow[], holdLock: string | undefined): { lock: string | undefined; unlock: string | undefined } {
  if (holdLock !== undefined) return { lock: holdLock, unlock: holdLock };
  const noneLockable = selected.every((r) => r.platform === null) ? MODS_COPY.localNoUpdates : MODS_COPY.batchNoneLockable;
  return {
    lock: lockableRows(selected).length > 0 ? undefined : noneLockable,
    unlock: lockedRows(selected).length > 0 ? undefined : MODS_COPY.batchNoneLocked,
  };
}

/**
 * 换上 target 之后，检查更新会不会又把列表里更新的版本报出来：与后端挑更新同一条通道规则，正式版只认正式版，测试版认正式版与测试版，
 * 预览版三种都认。versions 按发布时间倒序。换到旧版本时据此提示可以锁定。
 */
export function offersUpdateAfter(target: ModVersionInfo, versions: readonly ModVersionInfo[]): boolean {
  const rank: Readonly<Record<ModVersionInfo["release_channel"], number>> = { release: 0, beta: 1, alpha: 2 };
  const at = versions.findIndex((v) => v.version_id === target.version_id);
  if (at === -1) throw new Error(`版本 ${target.version_id} 不在列出的版本里`);
  return versions.slice(0, at).some((v) => rank[v.release_channel] <= rank[target.release_channel] && v.date_published > target.date_published);
}

const NEW_MOD_MS = 7 * 24 * 60 * 60 * 1000;

/** 装进实例不满 7 天算新增；恰好满 7 天起不再算。时刻在将来（本机时钟被往回调过）也按刚装上算。 */
export function isNewMod(row: Pick<ModRow, "addedAt">, now: number): boolean {
  return now - row.addedAt < NEW_MOD_MS;
}

/** 表头点到「安装时间」时第一次按新到旧：想看的是最近装了什么；再点由表格照常翻转。 */
export function adjustModSort(previous: TableSort, next: TableSort): TableSort {
  if (next.key === "installed" && previous.key !== "installed") return { key: "installed", direction: "desc" };
  return next;
}

/** 列表排序：名称、来源、启用状态按文本比，同值按名称；安装时间按时刻比，同一时刻按名称（再按文件名）升序。 */
export function sortRows(rows: readonly ModRow[], sort: TableSort): ModRow[] {
  const dir = sort.direction === "asc" ? 1 : -1;
  const byName = (a: ModRow, b: ModRow) => compareText(a.name, b.name) || a.fileName.localeCompare(b.fileName);
  if (sort.key === "installed") return [...rows].sort((a, b) => dir * (a.addedAt - b.addedAt) || byName(a, b));
  const key = (r: ModRow): string => {
    if (sort.key === "source") return r.platform === null ? "~" : r.platform;
    if (sort.key === "enabled") return r.enabled ? "0" : "1";
    return r.name;
  };
  return [...rows].sort((a, b) => dir * compareText(key(a), key(b)) || compareText(a.name, b.name));
}

// ---------------------------------------------------------------- Mod 速览

/** 速览图块的边长与间距（px），每行能放几个按卡片内宽计算。 */
export const PEEK_TILE = 44;
export const PEEK_GAP = 8;
export const PEEK_ROWS = 2;

export function peekPerRow(innerWidth: number): number {
  return Math.max(1, Math.floor((innerWidth + PEEK_GAP) / (PEEK_TILE + PEEK_GAP)));
}

/**
 * 速览至多两行：放得下全部时全部显示；放不下时第二行最后一格留给「+N」，N 为 Mod 总数（含整合包里未列出的）减去已显示数。
 */
export function peekLayout(listed: number, total: number, perRow: number): { shown: number; more: number } {
  const capacity = perRow * PEEK_ROWS;
  if (listed <= capacity && total <= listed) return { shown: listed, more: 0 };
  const shown = Math.min(listed, capacity - 1);
  return { shown, more: Math.max(total, listed) - shown };
}

/**
 * 速览在 Mod 列表读到之前画几格占位：按实例列表里的 Mod 数，至多两行（放不下时真实内容也正好铺满两行，末格是「+N」）。
 * 一个 Mod 都没有时真实内容是一条提示，按一格占一行；数目读不出来时按一整行。
 */
export function peekPlaceholder(modCount: number | null, perRow: number): number {
  if (modCount === null) return perRow;
  return Math.min(Math.max(modCount, 1), perRow * PEEK_ROWS);
}

// ---------------------------------------------------------------- 存档

/** 最近玩过的在前，没有记录的排最后；同一时刻按名称。 */
export function sortWorlds(worlds: readonly WorldDto[]): WorldDto[] {
  return [...worlds].sort((a, b) => {
    const at = a.last_played === null ? -Infinity : a.last_played;
    const bt = b.last_played === null ? -Infinity : b.last_played;
    if (at !== bt) return bt - at;
    return compareText(worldName(a), worldName(b));
  });
}

export function worldName(world: WorldDto): string {
  return world.name === null ? world.dir_name : world.name;
}

export const WORLDS_PREVIEW = 5;

/** 存档数读不出来时存档卡按几行占位。 */
export const WORLDS_PLACEHOLDER_ROWS = 3;

/**
 * 存档卡在存档列表读到之前的占位形状：按实例列表里的存档数画同样多的行，至多 WORLDS_PREVIEW 行，超出时再加展开钮那一栏；
 * 没有存档时画空状态的轮廓。读到之后卡片高度不变，第二行的卡片不被推下去。
 */
export function worldsPlaceholder(count: number | null): { kind: "empty" } | { kind: "rows"; rows: number; foot: boolean } {
  if (count === null) return { kind: "rows", rows: WORLDS_PLACEHOLDER_ROWS, foot: false };
  if (count === 0) return { kind: "empty" };
  return { kind: "rows", rows: Math.min(count, WORLDS_PREVIEW), foot: count > WORLDS_PREVIEW };
}

// ---------------------------------------------------------------- 变更历史

export interface HistoryItem {
  event: HistoryEvent;
  /** 后端的事件时刻是 unix 秒，这里换成毫秒。 */
  atMs: number;
  title: string;
  files: string[];
  from: string | null;
  to: string | null;
  /** 被之后的回滚撤销过的更新。 */
  reverted: boolean;
  canRollback: boolean;
  blockedReason: string | null;
}

export interface HistoryTitleCopy {
  installOne(name: string): string;
  installMany(name: string, n: number): string;
  updateOf(name: string): string;
  removeOne(name: string): string;
  removeMany(name: string, n: number): string;
  rollbackOf(name: string): string;
  rollbackUnknown: string;
}

function updateName(e: Extract<HistoryEvent, { kind: "update" }>): string {
  return e.title !== null && e.title.trim() !== "" ? e.title : fileStem(e.file_name);
}

function filesTitle(files: readonly string[], one: (n: string) => string, many: (n: string, k: number) => string): string {
  if (files.length === 0) throw new Error("安装与移除事件至少带一个文件");
  return files.length === 1 ? one(fileStem(files[0])) : many(fileStem(files[0]), files.length);
}

/** 时间线条目，最新的在前。checks 与事件按 id 对齐；对不上的事件说明两次查询之间历史变了，按不可回滚处理。 */
export function historyItems(events: readonly HistoryEvent[], checks: readonly RollbackCheck[], copy: HistoryTitleCopy): HistoryItem[] {
  const reverted = new Set(events.flatMap((e) => (e.kind === "rollback" ? [e.reverted_event] : [])));
  const byId = new Map(events.map((e) => [e.id, e]));
  const items = events.map((event): HistoryItem => {
    const check = checks.find((c) => c.event_id === event.id);
    const base = {
      event,
      atMs: event.at * 1000,
      reverted: reverted.has(event.id),
      canRollback: check !== undefined && check.can_rollback,
      blockedReason: check === undefined || check.can_rollback ? null : check.reason,
    };
    switch (event.kind) {
      case "install":
        return { ...base, title: filesTitle(event.files, copy.installOne, copy.installMany), files: event.files, from: null, to: null };
      case "remove":
        return { ...base, title: filesTitle(event.files, copy.removeOne, copy.removeMany), files: event.files, from: null, to: null };
      case "update":
        return {
          ...base,
          title: copy.updateOf(updateName(event)),
          files: [event.file_name],
          ...updateVersions(event),
        };
      case "rollback": {
        const target = byId.get(event.reverted_event);
        const title = target !== undefined && target.kind === "update" ? copy.rollbackOf(updateName(target)) : copy.rollbackUnknown;
        return { ...base, title, files: [], from: null, to: null };
      }
    }
  });
  return items.sort((a, b) => b.atMs - a.atMs || b.event.id.localeCompare(a.event.id));
}

export const HISTORY_PAGE = 30;

// ---------------------------------------------------------------- 崩溃：日志指向的 Mod

/** 日志点名的 Mod 对到已装列表：先按文件名（含停用态），再按 mod id。 */
export function matchSuspect(suspect: { mod_id: string; file_name: string | null }, mods: readonly InstalledMod[]): InstalledMod | null {
  if (suspect.file_name !== null) {
    const wanted = enabledFileName(suspect.file_name);
    const byFile = mods.find((m) => enabledFileName(m.file_name) === wanted);
    if (byFile !== undefined) return byFile;
  }
  const byId = mods.find((m) => m.metadata !== null && m.metadata.mod_id.toLowerCase() === suspect.mod_id.toLowerCase());
  return byId === undefined ? null : byId;
}

/** detail 里的 Mod id 或文件名对到的已装 Mod（可能多个）。只认完全相等：子串匹配会把「api」对到一串无关的 Mod。 */
export function modsByDetail(detail: string, mods: readonly InstalledMod[]): InstalledMod[] {
  const key = detail.trim().toLowerCase();
  if (key === "") return [];
  return mods.filter((m) => (m.metadata !== null && m.metadata.mod_id.toLowerCase() === key) || enabledFileName(m.file_name).toLowerCase() === key);
}

// ---------------------------------------------------------------- 崩溃：一键尝试

/** 会推荐停用某个 Mod 的线索类别。 */
type DisableCategory = "mixin_failure" | "corrupted_jar" | "game_version_mismatch" | "optifine_incompatible";

export type CrashFix =
  | { kind: "raise_memory"; currentMb: number; targetMb: number; followsGlobal: boolean }
  | { kind: "memory_at_cap"; totalMb: number }
  | { kind: "lower_memory"; currentMb: number; targetMb: number }
  /** 最大内存写在自定义 JVM 参数的 -Xmx 里：改内存设置不生效，带玩家去改参数。 */
  | { kind: "memory_in_jvm_args" }
  /** 同上，但 -Xmx 写在全局参数里：实例设置里找不到它，带玩家去「设置 · 游戏」。 */
  | { kind: "memory_in_global_args" }
  | { kind: "use_64bit_java" }
  /** JVM 参数被 Java 拒绝：只有玩家知道想写什么，带他去写着它的地方，不替他改。 */
  | { kind: "jvm_args"; place: JvmArgsPlace }
  | { kind: "switch_java"; major: number; path: string }
  | { kind: "download_java"; major: number }
  | { kind: "enable_mod"; fileName: string; name: string }
  /** 走 Mod 页依赖检查的补装流程，算出该装哪些、一次装好；算不出来时去发现页按 detail 查找，没有 detail 时不带关键词。 */
  | { kind: "install_dependency"; detail: string | null }
  /** 语言支持库不在依赖检查的口径里（缺了不算缺前置），补装算不出它，只能去搜。 */
  | { kind: "search_provider"; detail: string }
  /** 日志要求的是别的加载器版本：打开升级弹窗，游戏版本不动、只换加载器版本。 */
  | { kind: "update_loader" }
  /** 要换版本的 Mod 对不上唯一一个已装 Mod：去发现页按 detail 找适配的版本，没有 detail 时不带关键词。 */
  | { kind: "find_mod_version"; category: "game_version_mismatch" | "dependency_version_mismatch"; detail: string | null }
  | { kind: "disable_mod"; category: DisableCategory; fileName: string; name: string }
  /** 线索指向的 Mod 是别的 Mod 的前置：停用它会连带一批 Mod 起不来，带去 Mod 页更新或查看。 */
  | { kind: "view_mod"; category: DisableCategory | "dependency_version_mismatch"; fileName: string; name: string }
  | { kind: "keep_latest"; disable: { fileName: string; name: string }[] }
  | { kind: "repair"; category: "native_library_missing" | "corrupted_jar"; changeGameDir: boolean; renameInstance: boolean }
  /** 把 options.txt 里的图形 API 改成 OpenGL：驱动的 Vulkan 支持有问题时一启动就崩，进不了游戏里的视频设置。 */
  | { kind: "use_opengl" }
  /**
   * category 是这份报告里第一条显卡或本地崩溃类线索的类别，三类共用这一条。
   * gpu 不为 null 时这一行的主按钮是「改用独立显卡」，条件见 {@link dedicatedGpuOffer}。
   */
  | { kind: "driver_steps"; category: "graphics_driver" | "intel_graphics_driver" | "native_crash"; javaPath: string | null; gpu: DedicatedGpuOffer | null }
  | { kind: "compare_log" };

/** 改用独立显卡的提议：写哪个 java，以及说明里两块显卡的名字。 */
export interface DedicatedGpuOffer {
  javaPath: string;
  highPerformance: string;
  powerSaving: string;
}

/** 直接指向显卡的线索：游戏没能用上 OpenGL，或死在 Intel 核显的驱动里。本地崩溃只是没找到原因的兜底，不算。 */
const GRAPHICS_CATEGORIES: readonly CrashClueDto["category"][] = ["graphics_driver", "intel_graphics_driver"];

/** 报告里有直接指向显卡的线索：只有这时才要读本机显卡，推「改用独立显卡」。 */
export function hasGraphicsClue(report: CrashReportDto): boolean {
  return report.diagnoses.some((clue) => GRAPHICS_CATEGORIES.includes(clue.category));
}

/** 有直接指向显卡的线索、这个游戏版本又能选图形 API：可以改用 OpenGL 再试。 */
export function offersOpengl(report: CrashReportDto, mcVersion: string | null): boolean {
  return hasGraphicsClue(report) && hasGraphicsApi(mcVersion);
}

export interface CrashFixContext {
  /** 实例的游戏版本；读不出时为 null。 */
  mcVersion: string | null;
  /** 实例当前生效的最大内存与是否跟随全局。 */
  memoryMb: number;
  followsGlobal: boolean;
  physicalMb: number;
  /** 实例的自定义 JVM 参数原文。 */
  jvmArgs: string;
  /** 全局追加的 JVM 参数，已按引号切分。 */
  globalJvmArgs: readonly string[];
  mods: readonly InstalledMod[];
  runtimes: readonly JavaInstallationDto[];
  /** 游戏版本要求的主版本（detail 推不出时用）；版本读不出时为 null。 */
  requiredJava: number | null;
  /** 本机显卡；报告里没有显卡线索时不读，为 null。 */
  gpu: GpuAdaptersDto | null;
  /** 全局的独显偏好是否已开。 */
  preferDedicatedGpu: boolean;
}

/**
 * 改用独立显卡只在真能换显卡时才提：两块能切换的显卡、独显偏好还没开、知道这次崩溃用的是哪个 java（要立即把它设成高性能）。
 * 独显偏好已开时游戏本就该跑在独显上，再点一次什么也不会变。
 */
function dedicatedGpuOffer(report: CrashReportDto, ctx: CrashFixContext): DedicatedGpuOffer | null {
  if (ctx.gpu === null) throw new Error("报告里有显卡线索，推一键尝试前必须先读到本机显卡");
  if (ctx.preferDedicatedGpu || report.java === null) return null;
  const summary = gpuSummary(ctx.gpu);
  if (summary.kind !== "switchable") return null;
  return { javaPath: report.java.path, highPerformance: summary.highPerformance.name, powerSaving: summary.powerSaving.name };
}

/** mods 目录里的 jar：命中行里出现的路径落在 mods/ 下时，对到那个文件。 */
function corruptedModFile(matched: string, mods: readonly InstalledMod[]): InstalledMod | null {
  if (!/[\\/]mods[\\/]/i.test(matched)) return null;
  const hit = mods.find((m) => matched.includes(enabledFileName(m.file_name)));
  return hit === undefined ? null : hit;
}

function compareModVersion(a: InstalledMod, b: InstalledMod): number {
  const va = a.metadata === null || a.metadata.version === null ? "" : a.metadata.version;
  const vb = b.metadata === null || b.metadata.version === null ? "" : b.metadata.version;
  return va.localeCompare(vb, undefined, { numeric: true }) || a.modified_ms - b.modified_ms;
}

/** 文件名或 mod id 里带 optifine 的已启用 Mod。OptiFine 的 jar 不一定带加载器读得出的元数据，所以文件名也要看。 */
function enabledOptifine(mods: readonly InstalledMod[]): InstalledMod[] {
  return mods.filter(
    (m) => m.enabled && (m.file_name.toLowerCase().includes("optifine") || (m.metadata !== null && m.metadata.mod_id.toLowerCase().includes("optifine"))),
  );
}

/** Fabric API 把自己拆成 fabric-xxx-v1 这样的子模块打包，Mod 常常只声明依赖子模块，声明里看不到它本身，只能按 id 认。 */
const FABRIC_API_IDS: readonly string[] = ["fabric-api", "fabric", "quilted_fabric_api"];

/**
 * 还有别的已启用 Mod 要靠它：声明了依赖，或以它为语言加载器（不少 Kotlin Mod 只在描述文件头写 kotlinforforge，
 * 依赖声明里没有）。依赖声明读不出来的 Mod 算不上要靠谁。
 */
function isPrerequisite(target: InstalledMod, mods: readonly InstalledMod[]): boolean {
  if (target.metadata === null) return false;
  const id = target.metadata.mod_id.toLowerCase();
  if (FABRIC_API_IDS.includes(id)) return true;
  return mods.some(
    (m) =>
      m !== target &&
      m.enabled &&
      m.metadata !== null &&
      (m.metadata.depends.some((d) => d.toLowerCase() === id) || m.metadata.language_loader?.toLowerCase() === id),
  );
}

/**
 * 按线索推出的一键尝试，同一类别只出一条（取第一条线索），末尾固定「对照完整日志」。
 * 不同类别推出同一个动作（比如两条线索都指向停用同一个文件）时只留第一条，键不重复。
 * 一键尝试只改实例设置与 options.txt 里的图形 API（可撤销）或建任务（可在任务里取消），不删除文件。唯一改全局设置的是改用独立显卡：显卡偏好本来就只有
 * 全局一个开关，还会写进 Windows 图形设置，所以不给撤销，改回去走设置页的开关。
 */
export function crashFixes(report: CrashReportDto, ctx: CrashFixContext): CrashFix[] {
  const fixes: CrashFix[] = [];
  const keys = new Set<string>();
  const push = (fix: CrashFix) => {
    const key = crashFixKey(fix);
    if (keys.has(key)) return;
    keys.add(key);
    fixes.push(fix);
  };
  // 一键停用都走这里：别的 Mod 的前置一停就连带一批 Mod 起不来，不能当一次试探
  const pushDisable = (category: DisableCategory, mod: InstalledMod) =>
    push({ kind: isPrerequisite(mod, ctx.mods) ? "view_mod" : "disable_mod", category, fileName: mod.file_name, name: modName(mod) });
  const seen = new Set<string>();
  for (const clue of report.diagnoses) {
    if (seen.has(clue.category)) continue;
    seen.add(clue.category);
    switch (clue.category) {
      case "out_of_memory": {
        const reserve = isHeapReserveFailure(clue.matched);
        if (reserve && report.java !== null && !report.java.is_64bit) {
          push({ kind: "use_64bit_java" });
          break;
        }
        if (setsMaxHeap(jvmTokens(ctx.jvmArgs))) {
          push({ kind: "memory_in_jvm_args" });
          break;
        }
        if (globalSetsMaxHeap(ctx.globalJvmArgs, ctx.jvmArgs)) {
          push({ kind: "memory_in_global_args" });
          break;
        }
        if (reserve) {
          push({ kind: "lower_memory", currentMb: ctx.memoryMb, targetMb: memoryLowerTarget(ctx.memoryMb) });
          break;
        }
        const target = memoryTarget(ctx.memoryMb, ctx.physicalMb);
        push(
          target.kind === "raise"
            ? { kind: "raise_memory", currentMb: ctx.memoryMb, targetMb: target.targetMb, followsGlobal: ctx.followsGlobal }
            : { kind: "memory_at_cap", totalMb: ctx.physicalMb },
        );
        break;
      }
      case "jvm_args_invalid":
        push({ kind: "jvm_args", place: rejectedArgPlace(clue, { instance: jvmTokens(ctx.jvmArgs), global: ctx.globalJvmArgs }) });
        break;
      case "java_version_mismatch": {
        const fromDetail = javaMajorFromDetail(clue.detail);
        const major = fromDetail === null ? ctx.requiredJava : fromDetail;
        if (major === null) break;
        const runtime = bestLocalRuntime(ctx.runtimes, major);
        push(runtime === null ? { kind: "download_java", major } : { kind: "switch_java", major, path: runtime.path });
        break;
      }
      case "missing_dependency": {
        const installed = clue.detail === null ? [] : modsByDetail(clue.detail, ctx.mods);
        const disabled = installed.find((m) => !m.enabled);
        if (disabled !== undefined) push({ kind: "enable_mod", fileName: disabled.file_name, name: modName(disabled) });
        else if (installed.length === 0) push({ kind: "install_dependency", detail: clue.detail });
        break;
      }
      case "missing_language_provider":
        // Forge 自带的语言支持装不上：缺它说明 Mod 不是给这个版本的 Forge 做的，没有可搜的东西
        if (clue.detail !== null && !isForgeBuiltinProvider(clue.detail)) push({ kind: "search_provider", detail: clue.detail });
        break;
      case "game_version_mismatch": {
        // 日志点名的是提出要求的 Mod，要换的却是加载器：点名的常是 Fabric API 这类前置，更新它照样起不来
        if (requiresLoaderVersion(clue.matched)) {
          push({ kind: "update_loader" });
          break;
        }
        const hits = clue.detail === null ? [] : modsByDetail(clue.detail, ctx.mods).filter((m) => m.enabled);
        if (hits.length === 1) pushDisable("game_version_mismatch", hits[0]);
        else push({ kind: "find_mod_version", category: "game_version_mismatch", detail: clue.detail });
        break;
      }
      case "dependency_version_mismatch": {
        // 找不到时多半打包在别的 Mod 里，列表上没有这一行可看
        const hits = clue.detail === null ? [] : modsByDetail(clue.detail, ctx.mods);
        if (hits.length === 0) push({ kind: "find_mod_version", category: "dependency_version_mismatch", detail: clue.detail });
        else push({ kind: "view_mod", category: "dependency_version_mismatch", fileName: hits[0].file_name, name: modName(hits[0]) });
        break;
      }
      case "optifine_incompatible": {
        const hits = enabledOptifine(ctx.mods);
        if (hits.length === 1) pushDisable("optifine_incompatible", hits[0]);
        break;
      }
      case "mixin_failure": {
        // 对应到多个或对应不上时不出按钮，交给「日志指向的 Mod」逐个开关
        if (clue.detail === null) break;
        const hits = modsByDetail(clue.detail, ctx.mods).filter((m) => m.enabled);
        if (hits.length === 1) pushDisable("mixin_failure", hits[0]);
        break;
      }
      case "duplicate_mod": {
        if (clue.detail === null) break;
        const copies = modsByDetail(clue.detail, ctx.mods).filter((m) => m.enabled);
        if (copies.length < 2) break;
        const keep = copies.reduce((a, b) => (compareModVersion(b, a) > 0 ? b : a));
        push({ kind: "keep_latest", disable: copies.filter((m) => m !== keep).map((m) => ({ fileName: m.file_name, name: modName(m) })) });
        break;
      }
      case "native_library_missing":
        push({ kind: "repair", category: "native_library_missing", changeGameDir: report.warnings.includes("game_path"), renameInstance: report.warnings.includes("instance_name") });
        break;
      case "graphics_driver":
      case "intel_graphics_driver":
        if (offersOpengl(report, ctx.mcVersion)) push({ kind: "use_opengl" });
        // 与本地崩溃的处理办法相同，键都是 driver_steps：只留第一条出现的类别
        push({ kind: "driver_steps", category: clue.category, javaPath: report.java === null ? null : report.java.path, gpu: dedicatedGpuOffer(report, ctx) });
        break;
      case "native_crash":
        push({ kind: "driver_steps", category: clue.category, javaPath: report.java === null ? null : report.java.path, gpu: null });
        break;
      case "corrupted_jar": {
        const mod = corruptedModFile(clue.matched, ctx.mods);
        if (mod !== null && mod.enabled) pushDisable("corrupted_jar", mod);
        else push({ kind: "repair", category: "corrupted_jar", changeGameDir: false, renameInstance: false });
        break;
      }
      case "manual_debug_crash":
        // 玩家自己按出来的崩溃没有要修的东西
        break;
      case "loopback_unavailable":
        // 卡在玩家系统的临时目录或安全软件上，实例设置与任务都够不着，线索卡的解释就是全部办法
        break;
      default: {
        // 类型上已穷尽：新增类别漏写分支时这里编译不过；运行期到这里的是发布缺陷，不静默跳过
        const unknown: never = clue.category;
        throw new Error(`未知的崩溃诊断类别：${String(unknown)}`);
      }
    }
  }
  fixes.push({ kind: "compare_log" });
  return fixes;
}

/**
 * 一键尝试推出来之前大约有几行，给加载骨架定行数：同一类别只出一行，显卡驱动、Intel 显卡驱动与本地崩溃共用一行处理办法，
 * 手动崩溃与本机连接没有可做的，末尾恒有「对照完整日志」。个别类别要看已装 Mod、本机 Java 才知道出不出行，这里按出算，
 * 差的一两行由骨架所在容器的让位接住。与 crashFixes 的分支一一对应：新增类别时 fixRowOf 的穷尽检查编译不过，改合并规则时两处一起改。
 */
export function crashFixRowEstimate(report: CrashReportDto): number {
  const rows = new Set<string>();
  for (const clue of report.diagnoses) {
    const row = fixRowOf(clue.category);
    if (row !== null) rows.add(row);
  }
  return rows.size + 1;
}

/** 这一类线索在一键尝试里占哪一行；不出行为 null。 */
function fixRowOf(category: CrashClueDto["category"]): string | null {
  switch (category) {
    case "manual_debug_crash":
    case "loopback_unavailable":
      return null;
    case "graphics_driver":
    case "intel_graphics_driver":
    case "native_crash":
      return "driver_steps";
    case "out_of_memory":
    case "jvm_args_invalid":
    case "java_version_mismatch":
    case "missing_dependency":
    case "missing_language_provider":
    case "game_version_mismatch":
    case "dependency_version_mismatch":
    case "optifine_incompatible":
    case "mixin_failure":
    case "duplicate_mod":
    case "native_library_missing":
    case "corrupted_jar":
      return category;
    default: {
      const unknown: never = category;
      throw new Error(`未知的崩溃诊断类别：${String(unknown)}`);
    }
  }
}

/** 一键尝试条目的稳定键：完成态与撤销按它记。 */
export function crashFixKey(fix: CrashFix): string {
  switch (fix.kind) {
    case "switch_java":
    case "download_java":
      return `${fix.kind}:${fix.major}`;
    case "enable_mod":
    case "disable_mod":
    case "view_mod":
      return `${fix.kind}:${fix.fileName}`;
    case "search_provider":
      return `${fix.kind}:${fix.detail.toLowerCase()}`;
    case "find_mod_version":
      return fix.detail === null ? fix.kind : `${fix.kind}:${fix.detail.toLowerCase()}`;
    case "repair":
      return `${fix.kind}:${fix.category}`;
    default:
      return fix.kind;
  }
}

// ---------------------------------------------------------------- 资源包与光影

/**
 * 资源包与光影卡在内容读到之前占几行：光影恒为一行，资源包按实例列表里的数目一个一行，没有时也有一行「未添加资源包」。
 * 列表不分页、不设上限，占位同样不设，读到之后卡片高度不变；数目读不出时按光影一行加资源包一行。
 */
export function packsPlaceholderRows(count: number | null): number {
  if (count === null) return 2;
  return 1 + Math.max(1, count);
}

/**
 * 资源包与光影里算作更新的：有新版本、装上会换下旧文件的行，同一工程只取第一行。并排几份都启用着时几行都会被换下，点哪一行
 * 装的都是同一个新版本、排的是同一条任务，「全部更新 · N」与标签上的「N 更新」按工程计。只能另装一份、旧文件留给共用目录别的
 * 实例的（keeps_current）不算，要在行上单独确认。
 */
export function updatablePacks(origins: Iterable<PackOriginDto>): PackOriginDto[] {
  const projects = new Set<string>();
  return [...origins].filter((origin) => {
    if (origin.latest === null || origin.keeps_current) return false;
    const project = packProjectKey(origin.platform, origin.project_id);
    if (projects.has(project)) return false;
    projects.add(project);
    return true;
  });
}
