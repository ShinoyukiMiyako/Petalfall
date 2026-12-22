import type { FailureFixKind } from "../../copy/flows";
import type { Account, AuthServer, AuthlibProfile, InstanceSettings, InstanceSummary, Settings, SettingsPatch } from "../../domain/adapt";
import type { LoaderKind, Platform, Task } from "../../domain/types";
import type { MigrationChoiceArg, RevertOutcomeDto, UpgradeTargetArg } from "../../ipc/clone-upgrade";
import type * as configIpc from "../../ipc/config";
import type { InstallableResourceType } from "../../ipc/discover";
import type * as foreignIpc from "../../ipc/foreign";
import type { GraphicsBackend, SettingsAppliedDto, SettingsPart } from "../../ipc/game-settings";
import type { DataPackUpdateDto, WorldDataPacksDto } from "../../ipc/data-packs";
import type * as instancesIpc from "../../ipc/instances";
import type * as localFilesIpc from "../../ipc/local-files";
import type { ImportableWorldDto } from "../../ipc/worlds";
import type {
  DeletionPreviewDto,
  FolderTarget,
  IsolationOverride,
  RecoverableWorldsDto,
  WorldBackupListDto,
  WorldSourceDto,
} from "../../ipc/instances";
import type { JavaInstallationDto, RemoveJavaPathDto } from "../../ipc/java";
import type * as launchIpc from "../../ipc/launch";
import type { BlockedFileDto, ClaimReportDto, ModpackExportOptions, ModpackSource } from "../../ipc/modpack";
import type * as modpackSyncIpc from "../../ipc/modpack-sync";
import type { FinishMode, PlanChoicesDto, SettableFollowLevel } from "../../ipc/modpack-sync";
import type * as modsIpc from "../../ipc/mods";
import type { PackGateVerdictDto } from "../../ipc/pack-gate";
import type * as packSignedIpc from "../../ipc/pack-signed";
import type * as packsIpc from "../../ipc/packs";
import type { ExternalLaunchDto } from "../../ipc/shortcuts";
import type { PinnedServerDto } from "../../ipc/system";
import type { LoginIntent, LoginKind, LoginState } from "../login";
import type { Route } from "../route";
import type { SessionState } from "../session";
import type { Toast, ToastAction, ToastPauseReason, ToastTone, ToastsState } from "../toasts";
import type { TaskMeta } from "./task-spec";

// 页面不能引用 ipc/：需要手动下载的文件清单与认领结果的形状经这里给出
export type { BlockedFileDto, ClaimReportDto, PackFileAvailability, PackModDto } from "../../ipc/modpack";

/**
 * 一次认领检查的结局：后端给出的认领结果，或选的文件夹读不了（不存在、不是文件夹、没有权限，错误码 io）时的后端原文。
 * 文件夹读不了是这次检查本身的结果，清单原位说明；别的失败照常 reject，交给外层统一处理。
 */
export type ClaimOutcome = { kind: "report"; report: ClaimReportDto } | { kind: "folder_error"; message: string };

// ---------------------------------------------------------------- 状态形状

/** 页面与启动层不直接引用 ipc/，直达目标的形状经这里拿。 */
export type { QuickPlayArg } from "../../ipc/launch";

export type Slice = "settings" | "accounts" | "instances" | "pins" | "tasks" | "firstRun";
export type SliceStatus = { kind: "loading" } | { kind: "ready" } | { kind: "error"; error: Error };

/** 要用的账户正被另一局用着时再点启动：外壳据此弹同号确认，回答经 resolveLaunchPrompt 交回。 */
export interface LaunchPrompt {
  instanceId: string;
  /** 正用着同一账户的那一局的实例（有几局时取最早开的）。 */
  sharedWith: string;
  accountName: string;
  /** 确认后这次启动要直达的世界或服务器；普通启动为 null。 */
  quickPlay: launchIpc.QuickPlayArg | null;
  /** 确认后这次启动不执行实例的启动前命令：失败卡上选了「本次跳过」时为 true。 */
  skipPreLaunch: boolean;
}

/** 实例正在执行启动前整合包检查时的状态；不占游戏进程，不计入会话。 */
export interface PackCheckState {
  quickPlay: launchIpc.QuickPlayArg | null;
  startedAt: number;
  token: number;
}

/** 新实例就绪后接着装的一个开局 Mod（Modrinth 上的工程与挑好的版本）。 */
export interface StarterPick {
  projectId: string;
  modVersionId: string;
  /** Mod 名（任务里这一项的标题）。 */
  title: string;
  /** 平台声明的文件大小，组合任务的进度按它折算；平台没声明为 null。 */
  fileSize: number | null;
}

/** 新建实例的入参。cover 为封面预设 id。 */
export interface CreateInstanceSpec {
  name: string;
  mcVersion: string;
  loader: LoaderKind;
  /** 原版为 null；带加载器时必填。 */
  loaderVersion: string | null;
  cover: string;
  /** 装好后沿用默认设置（只补实例里没有的文件）；不给与 false 相同。 */
  useTemplate?: boolean;
  /** 实例就绪后接着装的开局 Mod，按勾选的顺序、API 在前；不给与空列表相同。 */
  starterMods?: StarterPick[];
  /** 一起安装的 OptiFine 版本号（listOptiFineBuilds 给出的 edition）：原版时单独安装，Forge 与 NeoForge 时放进 mods。不给与 null 相同。 */
  optifine?: string | null;
}

/** 导入整合包的入参：名称就是新实例的 id，入队时即可拿到。 */
export interface InstallModpackSpec {
  source: ModpackSource;
  /** 新实例名。 */
  name: string;
  cover: string;
  /** 整合包自己的名字与版本（任务标题与详情用）。 */
  packName: string;
  packVersion: string;
  /** 整合包含的 Mod 数；导入前拿不到（平台版本没声明包含的工程、本地包的清单不区分 Mod）时为 null，任务详情与完成通知省略这一段。 */
  modCount: number | null;
  mcVersion: string;
  loader: LoaderKind;
  loaderVersion: string | null;
  /** 不装的可选文件落点（本地 .mrpack 预览里取消勾选的）；原样进任务参数，重试照旧带上。 */
  excludedOptional: readonly string[];
  /** 来自带校验片段的平台链接时，导入下载完后核对整包 sha512 前缀。 */
  expectedPackHash?: string | null;
  /** 工程链接导入完成后提示确认开启自动跟随；其余不传或为 null。 */
  followAfter?: "auto" | null;
}

/** 从其他启动器导入的入参：名称就是新实例的 id，入队时即可拿到。 */
export interface ImportForeignSpec {
  source: foreignIpc.ForeignInstanceRef;
  name: string;
  cover: string;
  /** 来源启动器的显示名（FOREIGN_LAUNCHER_LABEL），任务标题用。 */
  launcherName: string;
  mcVersion: string;
  loader: LoaderKind;
  loaderVersion: string | null;
  /** 不复制存档目录：几个安装配置共用一个游戏文件夹时，只让其中一个带上存档。 */
  skipSaves?: boolean;
}

/** 订阅自托管签名整合包的入参：名称就是新实例的 id，入队时即可拿到。 */
export interface SubscribeSignedSpec {
  link: string;
  /** 确认页核对过的清单摘要：开工时清单已经换了，后端报 signed_preview_stale，不装玩家没看过的那一份。 */
  digest: string;
  name: string;
  groups: readonly string[];
  /** 勾选的固定服务器在清单服务器列表里的下标。 */
  pinServers: readonly number[];
  mode: packSignedIpc.SignedMode;
  /** 整合包名与版本（已过滤，任务标题与详情用）。 */
  packName: string;
  packVersion: string;
  mcVersion: string;
  loader: LoaderKind;
  loaderVersion: string | null;
}

/** Mod 页「更换版本…」选定的一次更换。 */
export interface ModVersionChange {
  /** 启用态文件名：与更新任务同一口径，正在换的文件按它认。 */
  fileName: string;
  /** 任务标题与通知里写的 Mod 名。 */
  name: string;
  /** 当前版本的写法（版本号，卷宗里没有时为版本 id），写进任务详情。 */
  from: string;
  version: modsIpc.ModVersionInfo;
  /** 换上的版本比平台上较新的版本旧、又没设更新检查：完成通知带「锁定此版本」。 */
  offerLock: boolean;
}

export interface InstallResourceSpec {
  resourceType: InstallableResourceType;
  platform: Platform;
  projectId: string;
  /** 资源名（任务标题、通知用）。 */
  name: string;
  /**
   * 每个目标实例各入队一个任务。fileVersionId 为该实例要装的版本（Modrinth 版本 id / CurseForge 文件 id）；
   * optional 为玩家在这个实例上勾选的可选前置（工程标识），只有 Mod 有，其余类型为空。
   */
  targets: { instanceId: string; fileVersionId: string; world: string | null; optional: readonly string[] }[];
}

/** 发现页「另存为…」的入参：把一个版本的主文件存到 folder，不装进实例。 */
export interface SaveResourceSpec {
  resourceType: InstallableResourceType;
  platform: Platform;
  projectId: string;
  /** Modrinth 版本 id / CurseForge 文件 id。 */
  fileVersionId: string;
  /** 资源名（任务标题、通知用）。 */
  name: string;
  /** 玩家在系统对话框里选的文件夹。 */
  folder: string;
}

/** 整合包就地更新的入参：摘要、确认过的理由与选择都取自玩家在差异摘要里确认过的那份计划。 */
export interface ModpackUpdateSpec {
  instanceId: string;
  /** 整合包名、版本号是第三方文字：入队时经 thirdPartyPlain 过滤后写进任务标题与详情。 */
  packName: string;
  /** 当前版本号；导入时不知道为 null（写「版本未知」）。 */
  fromVersion: string | null;
  target: { versionId: string; versionNumber: string | null };
  /** 计划的摘要，原样交回后端：开工时重算出的不同就拒绝。 */
  planDigest: string;
  /** 计划里全部需要确认的理由的 key。 */
  confirmed: readonly string[];
  choices: PlanChoicesDto;
}

/** 回到上一版的入参：backupId 取整合包状态的 rollback_target。 */
export interface ModpackRollbackSpec {
  instanceId: string;
  packName: string;
  fromVersion: string | null;
  toVersion: string | null;
  backupId: string;
  /** 上一版已不在平台的版本列表中、或无法确认时，玩家勾了「仍然回到此版本」；后端据此不再向平台核对。 */
  allowUnlisted: boolean;
}

/** 改用整合包的配置的入参：paths 取此刻可改用的配置里勾选的那些。 */
export interface ModpackAdoptSpec {
  instanceId: string;
  packName: string;
  /** 当前版本的版本号，写进任务详情；不知道为 null。 */
  version: string | null;
  paths: readonly string[];
}

/** 处理上次中断的整合包操作：complete 继续完成，revert 回到中断前的版本。 */
export interface ModpackFinishSpec {
  instanceId: string;
  packName: string;
  mode: FinishMode;
  /**
   * 中断的是哪种操作（整合包状态 pending 的 kind）：进度与完成通知按它定方向（见 tasks 的 finishModpackOp），继续完成改用配置的那次时，
   * 任务行与完成通知按改用配置说。
   */
  pendingKind: modpackSyncIpc.PendingApplyDto["kind"];
  /** 中断的那次操作从哪版到哪版（整合包状态 pending 的 from、to 的版本号），不知道为 null；任务详情按 mode 定方向。 */
  pendingFrom: string | null;
  pendingTo: string | null;
}

/** 升级游戏版本的入参：预检之后玩家定下的目标与逐个 Mod 的选择。 */
export interface UpgradePlan {
  id: string;
  target: UpgradeTargetArg;
  migrations: MigrationChoiceArg[];
  disable: string[];
  /** 在副本上升级时副本的名字；就地升级为 null。 */
  cloneAs: string | null;
  /**
   * 不隔离的实例先转成隔离时要带走的共用存档（文件夹名，可以一个都不选），随升级任务复制进实例自己的文件夹，游戏设置文件
   * 一并带上；不转为 null。转隔离时不另做备份：共用文件夹里的原件不动。
   */
  carryWorlds: string[] | null;
}

export type AuthlibLoginOutcome =
  | { status: "logged_in"; account: Account }
  | { status: "select_profile"; pendingId: string; serverName: string; profiles: AuthlibProfile[] };

export type { RecoverableWorldDto, RecoverableWorldsDto, WorldBackupDto, WorldBackupListDto, WorldSourceDto } from "../../ipc/instances";
export type { DataPackDto, DataPackUpdateDto, WorldDataPacksDto } from "../../ipc/data-packs";
export type { LocalFileDto, LocalFileKindDto } from "../../ipc/local-files";
export type { CoverImageSlotDto } from "../../ipc/instances";

export interface RawState {
  status: Record<Slice, SliceStatus>;
  settings: Settings | null;
  accounts: Account[];
  currentAccountId: string | null;
  /** 扫描结果的领域形状，状态与固定按无任务、无固定算；派生时再叠加。 */
  scanned: InstanceSummary[];
  pins: string[];
  firstRun: boolean | null;
  sessions: readonly SessionState[];
  tasks: Task[];
  taskMeta: Readonly<Record<string, TaskMeta>>;
  /**
   * 已结束、但这次结束触发的那次重扫还没落定的任务：新建与导入（成功或失败），以及成功的补全。新建与导入的占位项留到
   * 重扫落定：否则实例先从列表里消失，外壳随即把指向它的实例页路由剪掉，等重扫回来用户已经被送回了上一页。成功的
   * 新建、导入与补全，实例在这一段里照旧按安装中派生：手里的列表是任务结束前扫的，原先损坏的会被说成损坏。
   */
  landing: readonly string[];
  /** 本次运行里失败、用户还没看过的尝试（attemptTaskId）。重试后再失败是新的一次尝试，重新算未看。 */
  unseenFailures: readonly string[];
  toasts: ToastsState;
  login: LoginState | null;
  launchPrompt: LaunchPrompt | null;
  packChecks: Readonly<Record<string, PackCheckState>>;
  packEntryHints: Readonly<Record<string, string>>;
  lastRename: { from: string; to: string; seq: number } | null;
  lastMove: { id: string; seq: number } | null;
}

export interface LauncherState {
  status: Readonly<Record<Slice, SliceStatus>>;
  /** 全局设置；加载完成前为 null。 */
  settings: Settings | null;
  accounts: Account[];
  currentAccountId: string | null;
  /** 扫描到的实例加上新建、导入任务的占位项。 */
  instances: InstanceSummary[];
  /** 主页「继续游玩」与快捷启动指向的实例；配置里的实例已不存在时为 null。 */
  selectedInstanceId: string | null;
  /** 侧栏固定的实例，按顺序；末尾含安装中、入队时侧栏还有空位而自动固定的新实例。 */
  sidebarPins: string[];
  /**
   * sidebarPins 里只在派生状态里固定、还没写进固定列表的那几项：末尾安装中自动固定的新实例，后端要等实例目录装好
   * 才认它们，落地时才写进去。拖动排序只越过它们时，写下去的内容与现状一样。内容没变时沿用同一份数组。
   */
  readonly unsavedPins: readonly string[];
  firstRun: boolean | null;
  /** 按开局先后；同一实例最多一条（活动的，或已结束还停着的）。 */
  sessions: readonly SessionState[];
  tasks: Task[];
  /**
   * 已结束、但结束触发的那次重扫还没落定的任务 id（RawState.landing）：新建与导入不论成败，以及成功的补全。
   * 「清除已结束」留着它们（tasks 的 clearFinished）。只在有任务进出这一段时换数组，别的变化沿用同一份。
   */
  readonly landingTaskIds: readonly string[];
  /**
   * 用户还没看过的失败任务个数：本次运行里失败、此刻仍是失败状态、还没打开过下载快览或进过下载任务页的。
   * 上次关闭时中断的不算，那是用户确认过的。
   */
  unseenFailures: number;
  toasts: Toast[];
  login: LoginState | null;
  launchPrompt: LaunchPrompt | null;
  /** 正在做启动前检查的实例，键为实例 id。检查不是会话：不占游戏进程。 */
  packChecks: Readonly<Record<string, PackCheckState>>;
  /** 当前游戏目录里正在自动对齐、完成后会继续启动的实例及其直达目标。 */
  packSyncLaunches: ReadonlyMap<string, launchIpc.QuickPlayArg | null>;
  /** 实例入口下方的一行提示（选了「仍然按现有文件启动」之后七天内），键为实例 id。 */
  packEntryHints: Readonly<Record<string, string>>;
  /** 最近一次重命名：外壳据此把历史里的旧 id 换成新 id，而不是当成实例被删除。 */
  lastRename: { from: string; to: string; seq: number } | null;
  /**
   * 最近一次移到别的游戏目录：与移走后的实例列表同一次到达。外壳据此把正开着的那个实例页送回实例库，
   * 而不是像删除那样剪掉、落回上一页（上一页多半还是这个实例的别的标签）。
   */
  lastMove: { id: string; seq: number } | null;
}

/** 启动失败修复动作的落点：导航类给路由，命令类给要执行的函数与它失败时的通知标题。 */
export type FailureFixTarget = { to: Route } | { run: () => Promise<void>; errorTitle: string };

export interface ToastOptions {
  action?: ToastAction;
}

export interface LauncherActions {
  // 通知
  toast(tone: ToastTone, title: string, body?: string, opts?: ToastOptions): string;
  dismissToast(id: string): void;
  pauseToasts(reason: ToastPauseReason): void;
  resumeToasts(reason: ToastPauseReason): void;
  // 账户与登录
  selectAccount(uuid: string): Promise<void>;
  removeAccount(uuid: string): Promise<void>;
  /**
   * 刷新名字、皮肤与令牌。凭据被判失效不是操作失败：账户重新读出来已是 expired，原位显示「重新登录」，
   * 返回 "expired" 而不抛错；其余失败原样抛出。
   */
  refreshAccount(uuid: string): Promise<"refreshed" | "expired" | "not_approved" | "no_client_id">;
  addOfflineAccount(name: string): Promise<Account>;
  openLogin(kind: LoginKind, intent?: LoginIntent): Promise<void>;
  /** 拖进窗口的外置登录服务器链接：打开外置登录弹窗，填好这个地址并自动探测服务器。 */
  openAuthlibServer(serverUrl: string): Promise<void>;
  closeLogin(): Promise<void>;
  startMicrosoftLogin(intent?: LoginIntent): Promise<void>;
  closeMicrosoftLogin(): Promise<void>;
  probeAuthServer(url: string): Promise<AuthServer>;
  authlibLogin(serverUrl: string, username: string, password: string): Promise<AuthlibLoginOutcome>;
  selectAuthlibProfile(pendingId: string, profileUuid: string): Promise<Account>;
  relogin(accountUuid: string, intent: LoginIntent): Promise<void>;
  // 实例
  selectInstance(id: string): Promise<void>;
  togglePin(id: string): Promise<void>;
  setSidebarPins(ids: string[]): Promise<void>;
  createInstance(spec: CreateInstanceSpec): Promise<string>;
  installModpack(spec: InstallModpackSpec): Promise<string>;
  /** 入队订阅任务，返回新实例名。名称不合规或重名时抛错。 */
  subscribeSignedPack(spec: SubscribeSignedSpec): Promise<string>;
  /**
   * 把实例导出为 .mrpack：入队一个挂在实例上的任务，返回任务 id（同一份导出已在队列里时返回那个任务的 id）。
   * 期间实例算「改动中」，不挡启动。options.destination 由系统保存对话框给出。
   */
  exportModpack(id: string, options: ModpackExportOptions): Promise<string>;
  previewInstanceDeletion(id: string): Promise<DeletionPreviewDto>;
  deleteInstance(id: string, worldCount: number): Promise<void>;
  renameInstance(id: string, name: string): Promise<string>;
  updateInstanceSettings(id: string, patch: Partial<InstanceSettings>): Promise<InstanceSettings>;
  /** 改实例的启动前后命令与环境变量：读出整份、合上补丁再整份写回，与 updateInstanceSettings 排同一条读改写链。失败原样抛出。 */
  updateLaunchHooks(id: string, patch: Partial<instancesIpc.LaunchHooksDto>): Promise<instancesIpc.LaunchHooksDto>;
  /**
   * 把本机一张图片用作卡面背景或封面方块，返回写下的设置（背景位同时把背景设为图片）。与 updateInstanceSettings
   * 排同一条读改写链；完成后实例设置的查询失效、实例列表重扫（取图键只由列表给出）。失败原样抛给调用方。
   */
  importCoverImage(id: string, slot: instancesIpc.CoverImageSlotDto, path: string): Promise<InstanceSettings>;
  /** 把实例的一张截图用作卡面背景，排队、失效与重扫同 importCoverImage。 */
  setScreenshotAsCover(id: string, fileName: string): Promise<InstanceSettings>;
  /** reinstallLoader：把加载器原样重装一遍，走同一个补全任务；游戏版本、Mod、配置与存档都不变。 */
  repairInstance(id: string, opts?: { launchAfter?: boolean; reinstallLoader?: boolean }): Promise<void>;
  /**
   * 整合包的就地更新、回到上一版、处理上次中断的操作：各入队一个挂在实例上的 modpack 类别任务，期间实例算「安装中」。
   * 同一实例同时只排一个（重复时只提示）。完成通知带「查看」，跳到整合包卡的更新记录。
   */
  updateModpack(spec: ModpackUpdateSpec): Promise<void>;
  /**
   * 签名档整合包卡上的「立即更新」：与启动前走同一套检查、确认卡与更新任务，更新完不启动游戏。known 是卡上刚检查出、
   * 正显示着的结论，就地确认时照它挂确认卡，不再联网检查。没有可应用的更新、确认卡上只能取消或在卡上点了取消时，
   * 把这次的结论交回卡上显示；排上了任务或作了别的选择时返回 null。
   */
  updateSignedPackNow(id: string, known?: PackGateVerdictDto): Promise<PackGateVerdictDto | null>;
  rollbackModpack(spec: ModpackRollbackSpec): Promise<void>;
  finishModpackUpdate(spec: ModpackFinishSpec): Promise<void>;
  /** 把更新时保留了现有内容的配置改用整合包当前版本的内容，版本不变；与上面三个同一条队列。 */
  adoptModpackFiles(spec: ModpackAdoptSpec): Promise<void>;
  /** 整合包的跟随级别；写完让整合包状态失效重读。 */
  setModpackFollow(id: string, level: SettableFollowLevel): Promise<void>;
  /** 清除整合包更新留下的全部备份（旧版本与被换下的文件）；写完让整合包状态失效并通知。调用前由界面确认。 */
  clearModpackBackups(id: string): Promise<void>;
  /** 本地文件导入的整合包补认一次平台来源；认出来时重读实例列表，整合包卡随之换成可更新的那张。 */
  identifyModpackOrigin(id: string): Promise<void>;
  /** 把实例的设置文件存为新实例的默认设置；成功后默认设置的查询失效并通知。 */
  saveInstanceAsTemplate(id: string): Promise<void>;
  clearTemplate(): Promise<void>;
  /** 把来源实例的这几部分游戏设置一次写进这些实例；写完（含失败）让备份查询失效。 */
  applyGameSettings(source: string, targets: readonly string[], parts: readonly SettingsPart[]): Promise<SettingsAppliedDto>;
  /** 把这些实例的游戏设置逐个恢复成最近一次应用之前的样子；写完（含失败）让备份查询失效。 */
  restoreGameSettings(ids: readonly string[]): Promise<void>;
  /** 更改实例 options.txt 里的图形 API，返回原来的取值，照它再改一次就是撤销。 */
  setGraphicsBackend(id: string, backend: GraphicsBackend): Promise<GraphicsBackend>;
  openFolder(target: FolderTarget, id?: string | null, world?: string | null): Promise<void>;
  /** 用系统默认浏览器打开一个 http(s) 网址；别的协议直接抛错。打开失败原样抛出。 */
  openExternal(url: string): Promise<void>;
  /** 系统的下载文件夹，选文件夹对话框的默认位置。 */
  downloadsFolder(): Promise<string>;
  /** 从用户选的文件夹里认领需要手动下载的文件；不登记任务、不占实例。 */
  claimBlockedFiles(folder: string, files: readonly BlockedFileDto[]): Promise<ClaimOutcome>;
  /**
   * 自动识别：从系统的下载文件夹认领清单上的文件，不登记任务、不占实例。调用方只传还没找到的文件，所以认领到任何文件
   * 都让整合包摘要缓存失效。失败原样抛出。
   */
  claimFromDownloads(files: readonly BlockedFileDto[]): Promise<ClaimReportDto>;
  refreshInstances(): Promise<void>;
  // 启动会话
  launch(id: string): Promise<void>;
  /**
   * 启动并直达一个世界或一台服务器，与 launch 走同一条拦截（同实例已在加载或运行时不重复、被准入规则挡住时抛错、
   * 没有账户时先登录再继续、账户正被另一局用着时先确认）。损坏与安装中的实例不提供直达，入口应当禁用，调到这里直接抛错。
   */
  quickPlay(id: string, target: launchIpc.QuickPlayArg): Promise<void>;
  /**
   * 办一条从桌面快捷方式来的启动请求：游戏目录不是当前的先切过去（有游戏或下载在进行时不切、抛错说明），再照 launch 与
   * quickPlay 的整条拦截启动。参数无效、实例已不在（删除或改名）时抛出说明原因的错误；为找它切过了目录的，先切回原来的目录。
   */
  launchFromShortcut(request: ExternalLaunchDto): Promise<void>;
  /** 在桌面为实例创建快捷方式，quickPlay 不为空时双击直接进存档或服务器；name 是快捷方式的显示名。成功后弹通知。 */
  createDesktopShortcut(id: string, quickPlay: launchIpc.QuickPlayArg | null, name: string): Promise<void>;
  /** 结束这一局：加载中的取消，运行中的结束游戏；查不到或已结束为空操作。 */
  stop(sessionId: string): Promise<void>;
  /** 收起一条已结束的会话；查不到或仍在加载、运行时为空操作。 */
  dismissSession(sessionId: string): void;
  resolveLaunchPrompt(accept: boolean): Promise<void>;
  /** 跳过正在进行的启动前整合包检查，改用本地规则核对后继续启动。 */
  skipPackCheck(id: string): Promise<void>;
  /** 取消正在进行的启动前整合包检查。 */
  cancelPackCheck(id: string): void;
  /** 这一局启动失败后的修复动作落点；会话不存在或不是 failed 时抛错。 */
  failureFix(sessionId: string, kind: FailureFixKind): FailureFixTarget;
  // Mod 与资源
  toggleMod(instanceId: string, fileName: string, enabled: boolean): Promise<void>;
  /**
   * 批量启用或停用：逐个文件，一个失败不中断其余的。全部成功给 info 通知，有失败给 warning 通知并写明原因；
   * 整次被拒（实例忙碌等）照常抛出。返回逐个文件的结果（顺序同入参），要按实际改成了哪些往下走的调用方看它。
   */
  toggleMods(instanceId: string, fileNames: readonly string[], enabled: boolean): Promise<modsIpc.ModToggleResult[]>;
  /**
   * 把本地 jar 复制进实例：逐个文件，一个被拒不中断其余的。全部加成给 success 通知，有被拒的给 warning 通知并写明原因；
   * 整次被拒（实例忙碌等）照常抛出。
   */
  addLocalMods(instanceId: string, paths: readonly string[]): Promise<void>;
  updateMod(instanceId: string, fileName: string): Promise<void>;
  /**
   * 不给 picked：现查一次可更新项，全部更新（没有可更新的提示都已是最新）。
   * 给了：只更新这几项（更新预览里勾选的），一项按单个更新入队，多项合成一个任务；空数组直接报错。
   */
  updateAllMods(instanceId: string, picked?: readonly modsIpc.UpdateCandidate[]): Promise<void>;
  removeMod(instanceId: string, fileName: string, name: string): Promise<void>;
  /** 逐项移除；被拒的那几项记为失败、不中断其余的，结束后按结果给一条通知。 */
  removeMods(instanceId: string, files: readonly { fileName: string; name: string }[]): Promise<void>;
  /** 资源包的启用列表整份换成 enabled（按加载顺序，先加载的在前）。游戏开着时后端拒绝。 */
  setResourcePacks(instanceId: string, enabled: readonly string[]): Promise<void>;
  /** 选用光影 fileName；null 为关闭光影。游戏开着时后端拒绝。 */
  selectShader(instanceId: string, fileName: string | null): Promise<void>;
  removePack(instanceId: string, kind: packsIpc.PackKindDto, fileName: string): Promise<void>;
  /** 把本地 .zip 与文件夹按内容放进资源包或光影文件夹：逐个文件，一个被拒不中断其余的，结束后按结果给一条通知。 */
  addLocalPacks(instanceId: string, paths: readonly string[]): Promise<void>;
  /**
   * 按检查结果把资源包或光影更新到 latest：每个工程排一个与发现页安装同一条的 install_resource 任务，旧文件由后端换下、移至
   * 回收站，启用列表与光影设置改指新文件。同一工程的几个文件只排一次。没有 latest 的一项直接报错（界面只对可更新的调它）。
   */
  updatePacks(instanceId: string, origins: readonly packsIpc.PackOriginDto[]): Promise<void>;
  /**
   * 安装缺少的前置：按补装计划排一个组合任务，对每个要求方按它当前版本调一次 install_missing_dependencies，只装它缺的前置，
   * 前置以要求方工程记进卷宗；执行时要求方已不是这个版本的跳过并说明。plan.targets 为空时直接报错（界面在没有可装项时不调它）。
   */
  repairModDependencies(instanceId: string, plan: modsIpc.DependencyRepairPlan): Promise<void>;
  /** 忽略（或锁定）这个 Mod 的更新；hold 为 null 恢复检查。只改记录不碰文件，游戏运行中也可用。 */
  setModUpdateHold(instanceId: string, fileName: string, name: string, hold: modsIpc.UpdateHold | null): Promise<void>;
  /**
   * 批量锁定（各锁在自己的当前版本上）或取消锁定：逐项写，一个失败不中断其余的，结束后按结果给一条通知；整次被拒照常抛出。
   * 空数组直接报错（界面在没有可做的项时禁用入口）。
   */
  setModsLocked(instanceId: string, targets: readonly { fileName: string; versionId: string }[], locked: boolean): Promise<void>;
  /**
   * 把一个 Mod 换成同工程的另一个版本（Mod 页「更换版本…」）：与更新走同一条命令，旧文件留作回滚凭据，前置照更新的规则补，
   * 变更历史记一条更新事件。
   */
  switchModVersion(instanceId: string, change: ModVersionChange): Promise<void>;
  installResource(spec: InstallResourceSpec): Promise<void>;
  /** 入队一个另存任务；同一个文件已在排着存到同一个文件夹时只提示重复。 */
  saveResourceFile(spec: SaveResourceSpec): Promise<void>;
  rollback(instanceId: string, eventId: string): Promise<void>;
  /** launchAfter：装好后通知带「启动」这个实例；pinFor：装好后把这个实例的 Java 固定为新装的运行时。 */
  installJava(major: number, opts?: { launchAfter?: string; pinFor?: string }): Promise<void>;
  /** 排一个托管 Java 的更新任务。auto：后台自动更新到点时排的，这个主版本已在队列里时静默跳过，不提示重复。 */
  updateJava(major: number, opts?: { auto?: boolean }): Promise<void>;
  // 存档备份（world 是存档文件夹名，name 是界面上显示的存档名）
  /** 入队一个手动备份任务；同一件事已在队列里时只提示重复。 */
  backupWorld(instanceId: string, world: string, name: string): Promise<void>;
  /** 入队一个恢复任务：用 file 这份备份替换现在的存档。调用前由界面确认。 */
  restoreWorldBackup(instanceId: string, world: string, name: string, file: string): Promise<void>;
  /** 入队一个找回任务：把 source 名下存档 world 的 file 这份备份恢复成实例的新存档，不替换已有的存档。调用前由界面确认。 */
  recoverWorld(instanceId: string, source: WorldSourceDto, world: string, name: string, file: string): Promise<void>;
  /** 入队一个导出任务：把存档打包到 dest（系统保存对话框选定的 .zip）。 */
  exportWorld(instanceId: string, world: string, name: string, dest: string): Promise<void>;
  /** 入队一个导出任务：把 source 名下存档 world 的 file 这份备份原样另存到 dest（系统保存对话框选定的 .zip）。来源实例可以已删除。 */
  exportWorldBackup(source: WorldSourceDto, world: string, name: string, file: string, dest: string): Promise<void>;
  /** 找压缩包或文件夹里能导入的存档；source 是对话框选定的绝对路径。 */
  findImportableWorlds(source: string): Promise<ImportableWorldDto[]>;
  /** 认出拖进窗口或选到的本地压缩包装的是什么（整合包、存档、资源包、光影、数据包或都不是）；只读。 */
  identifyLocalFile(path: string): Promise<localFilesIpc.LocalFileDto>;
  /** 入队一个导入任务：把 source 里选中的几个存档（path 为来源里的位置，name 为显示名）放进实例，重名的加序号。 */
  importWorlds(instanceId: string, source: string, worlds: readonly { path: string; name: string }[]): Promise<void>;
  /** 入队一个复制任务：把实例里选中的几个存档复制到 target（可以就是本实例），重名的加序号。 */
  copyWorlds(instanceId: string, worlds: readonly { dir: string; name: string }[], target: string): Promise<void>;
  /**
   * 入队一个切换版本隔离的任务：把当前位置选中的几个存档（可以一个都不选）复制到新位置，carrySettings 时连游戏设置一起复制，
   * 复制完才写隔离设置。不复制任何东西时直接改设置即可，不经这里。
   */
  switchIsolation(instanceId: string, isolation: IsolationOverride, worlds: readonly { dir: string; name: string }[], carrySettings: boolean): Promise<void>;
  /** 改存档在游戏里显示的名字（level.dat 的 LevelName），文件夹名不变。 */
  renameWorld(instanceId: string, world: string, name: string): Promise<void>;
  /** 把存档移到回收站。调用前由界面确认。 */
  trashWorld(instanceId: string, world: string, name: string): Promise<void>;
  /**
   * 把实例从 source 移到 target 这个游戏目录：入队一个挂在实例上的任务，返回任务 id（同一件事已在队列里时返回那个任务的 id）。
   * source 与 targetName 都取自玩家确认的那份预检：source 随任务参数记下，切换游戏目录之后再重试时后端据此拒绝，
   * 不去动新目录里同名的实例；targetName 只写进任务详情。期间实例算「移动中」，什么都做不了。
   */
  moveInstance(id: string, source: string, target: string, targetName: string): Promise<string>;
  /** 复制实例：入队 clone_instance，返回任务 id；同样的任务已在队里时返回那一个。 */
  cloneInstance(id: string, newName: string): Promise<string>;
  /**
   * 升级游戏版本：cloneAs 不为 null 时先入队复制、再在副本上入队升级（backupWorlds 为 false）；否则就地升级，带着 carryWorlds 时
   * 先转成隔离（backupWorlds 为 false），不带时先备份存档（backupWorlds 为 true）。原版实例在同一游戏版本上装加载器也走这里。返回
   * 升级任务的 id。
   */
  upgradeInstance(plan: UpgradePlan): Promise<string>;
  /** 回滚最近一次升级：直接调后端，完成后重扫实例并失效该实例的 mods、history、mod-updates、content、upgrade-record。 */
  revertUpgrade(id: string): Promise<RevertOutcomeDto>;
  /** 把一份备份移入回收站（不经任务队列，不确认）。 */
  deleteWorldBackup(instanceId: string, world: string, file: string): Promise<void>;
  listWorldBackups(instanceId: string, world: string): Promise<WorldBackupListDto>;
  listRecoverableWorlds(instanceId: string): Promise<RecoverableWorldsDto>;
  // 存档里的数据包（不经任务队列）。添加与移除后失效实例内容与落位矩阵：存档大小、发现页的已装情况跟着变
  listDataPacks(instanceId: string, world: string): Promise<WorldDataPacksDto>;
  /** 返回落盘的文件名。 */
  addDataPacks(instanceId: string, world: string, paths: readonly string[]): Promise<string[]>;
  trashDataPack(instanceId: string, world: string, fileName: string): Promise<void>;
  setDataPackEnabled(instanceId: string, world: string, fileName: string, enabled: boolean): Promise<void>;
  checkDataPackUpdates(instanceId: string, world: string): Promise<DataPackUpdateDto[]>;
  /** 在系统文件管理器里选中启动器自己产出的文件或文件夹（存档备份区里的、这次运行里导出的）；别的路径与打开失败原样抛出。 */
  revealPath(path: string): Promise<void>;
  // 下载任务
  cancelTask(id: string): Promise<void>;
  /** 暂停运行中的下载任务（见 canPause）：不再发起新的下载，已下载的部分保留；不下载的步骤照常做完。只在本次运行内有效。 */
  pauseTask(id: string): Promise<void>;
  /** 继续暂停着的任务，从断点接着下载。 */
  resumeTask(id: string): Promise<void>;
  cancelAllTasks(): Promise<void>;
  retryTask(id: string): void;
  /** 把失败的任务重新排进队列（已有同一件事在队列里的跳过；移动、要手动下载的、游戏目录对不上的、原样重试必然同样失败的与实例正在移动的不收，见 batchRetryable），返回重新排进去的个数。 */
  retryFailedTasks(): number;
  clearFinishedTasks(): void;
  /** 打开下载快览或进入下载任务页时调用：此刻的失败都算看过了。 */
  markFailuresSeen(): void;
  flushTaskJournal(): Promise<void>;
  // 设置
  updateSettings(patch: SettingsPatch): Promise<void>;
  /** 记下一个手动指定的 Java；成功后 Java 列表重新探测、设置重读（extra_java_paths 变了）。 */
  addJavaPath(path: string): Promise<JavaInstallationDto>;
  /** 移除一条手动添加的 Java；默认 Java 可能随之改回自动选择，所以同样重读设置。 */
  removeJavaPath(path: string): Promise<RemoveJavaPathDto>;
  /** 崩溃页改用独立显卡：立即把这个 java 设为高性能并打开独显偏好；成功后重读设置，设置页的开关跟着亮。 */
  switchToDedicatedGpu(javaPath: string): Promise<void>;
  setGameDirectory(path: string): Promise<void>;
  /**
   * 首次启动向导第一步的提交：后端校验并落下游戏目录、收下勾选的文件夹、记下向导已完成（此后关窗口，下次直接进主页）。
   * 向导仍然挂着，接着走后面几步；收尾时调 finishFirstRun 卸载它。
   */
  commitFirstRun(gameDir: string, extraDirectories: configIpc.NamedDirectoryDto[]): Promise<void>;
  /** 向导收尾：firstRun 置为 false，外壳随即卸载向导。第一步还没提交时抛错。 */
  finishFirstRun(): void;
  /** commitFirstRun 加 finishFirstRun：提交后立即卸载向导。 */
  completeFirstRun(gameDir: string, extraDirectories: configIpc.NamedDirectoryDto[]): Promise<void>;
  togglePinServer(server: PinnedServerDto): Promise<void>;
  /** 固定手动输入的一台；同一地址已经固定时不动，不像 togglePinServer 那样变成取消固定。 */
  pinServer(server: PinnedServerDto): Promise<void>;
  /** 整份更新固定服务器列表（用于编辑名称与地址、调整排序），与固定的读改写排在同一条链上。 */
  setPinnedServers(servers: readonly PinnedServerDto[]): Promise<void>;
  /** 记住（instance 为 id）或忘掉（null）某台固定服务器「加入」时用的实例；与固定的读改写排在同一条链上。 */
  setPinnedServerInstance(address: string, instance: string | null): Promise<void>;
  reload(slice: Slice): Promise<void>;
  // 诊断包
  /** 把诊断包写到 dest（保存对话框选定的 .zip）；instanceId 为 null 时只收落樱自身。成功后发通知，带「打开所在文件夹」。失败原样抛出。 */
  exportDiagnosticBundle(instanceId: string | null, dest: string): Promise<void>;
  // 从其他启动器导入
  /** 入队导入任务，返回新实例名。名称不合规或重名时抛错。 */
  importForeignInstance(spec: ImportForeignSpec): Promise<string>;
  /** 把 PCL、HMCL 的版本设置写进当前游戏目录的这些实例，返回实际有改动的实例 id；写完重读实例列表、失效 foreign:launcher-settings。 */
  applyLauncherSettings(ids: readonly string[]): Promise<string[]>;
}
