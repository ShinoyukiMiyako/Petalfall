// 启动器的状态容器：一份原始状态 + 事件订阅 + 全部动作。与 React 解耦（LauncherProvider 只做订阅），
// 测试可以直接实例化它并配合假定时器驱动。
//
// - 事件订阅只在 start() 时建立一次、stop() 时全部撤销；先订阅再首查，首查期间的事件不会漏掉。
// - 动作返回 Promise，失败原样抛给调用方，由外层（useRunner）统一转成通知；这里不吞错误。
//   动作在后台继续的工作（任务完成后的落地、退出后的崩溃报告）没有调用方可抛，经 report 进通知并写控制台。
// - 对外的 LauncherState 由原始状态派生（实例的「安装中」「固定」由任务与侧栏固定推出）：整份按原始状态记忆，
//   实例列表另按输入记忆、按实例增量复用（见 StateDeriver），高频的下载进度与游戏日志不让它换引用。

import {
  ACTION_ERROR,
  APP_NOT_APPROVED,
  BOOT_SLICE_ERROR,
  CONFIRM_COPY,
  DEVICE_CODE_TIMEOUT_CODE,
  DIAG_BUNDLE_COPY,
  FOREIGN_TASK_TEXT,
  GAME_DIR_SWITCH_COPY,
  isCrashCategory,
  LAUNCH_COPY,
  LOADER_NAME,
  MSA_CLIENT_ID_MISSING,
  NEXT_LAUNCH_SUFFIX,
  TASK_INTERRUPTED_CODE,
  TASK_TEXT,
  TASK_TOAST,
  TOAST_COPY,
  failureCopy,
  failureToastLabel,
  crashClueLine,
  taskFailureReason,
  versionWithLoader,
  SESSION_COPY,
  type CrashCategoryName,
  type FailureFixKind,
} from "../copy/flows";
import { launchCauseText } from "../copy/backend-errors";
import { skipNoteText } from "../copy/dep-notes";
import { MODPACK_SYNC_COPY } from "../copy/modpack-sync";
import { AUTO_FOLLOW_COPY, PACK_GATE_COPY } from "../copy/pack-follow";
import { PLUGIN_COPY } from "../copy/plugins";
import { SHORTCUT_COPY } from "../copy/shortcut";
import { SIGNED_NOTICE_COPY } from "../copy/signed-notices";
import { STATE_ERROR_COPY } from "../copy/state-errors";
import { formatDate, javaVersionText } from "../domain/format";
import {
  accountFromDto,
  accountKindFromDto,
  authServerFromDto,
  authlibProfileFromDto,
  installPhasesFromDto,
  instanceFromDto,
  instanceSettingsFromDto,
  instanceSettingsToDto,
  logLineFromDto,
  sessionDownloadFromDto,
  settingsFromDto,
  settingsPatchToConfig,
  taskFromRecord,
  taskToRecord,
  JAVA_AUTO,
  type Account,
  type AuthServer,
  type AuthlibProfile,
  type InstanceSettings,
  type InstanceSummary,
  type Settings,
  type SettingsPatch,
} from "../domain/adapt";
import {
  FAILURE_TOAST_MERGE_MS,
  INSTANCE_RESCAN_MIN_MS,
  SESSION_LOG_LIMIT,
  SIDEBAR_PIN_LIMIT,
  STOP_TIMEOUT_MS,
  STOPPED_LINGER_MS,
  DEVICE_CODE_FETCH_TIMEOUT_MS,
  TASK_JOURNAL_DEBOUNCE_MS,
} from "../domain/limits";
import { updateVersions } from "../domain/mod-history";
import { lastSegment, sameGameDir } from "../domain/paths";
import { instanceNameError, repairRefusal, validateOfflineName } from "../domain/rules";
import { thirdPartyPlain } from "../domain/third-party-text";
import type { FailureCode, LoaderKind, Platform, Task, TaskError, TaskKind } from "../domain/types";
import * as accountsIpc from "../ipc/accounts";
import type { LaunchCauseDto } from "../ipc/backend-reasons";
import { invoke, type UnlistenFn } from "../ipc/bridge";
import { revertInstanceUpgrade, type CloneOutcomeDto, type MigrationChoiceArg, type RevertOutcomeDto, type UpgradeOutcomeDto, type UpgradeTargetArg } from "../ipc/clone-upgrade";
import * as configIpc from "../ipc/config";
import { exportDiagnosticBundle, lastCrash, lastLaunchLog } from "../ipc/diagnostics";
import { installMod, type InstallableResourceType, type ResourceInstallOutcomeDto, type SavedFileDto } from "../ipc/discover";
import { CANCELLED_ERROR_CODE, IpcError, isCancelled, isIpcError } from "../ipc/errors";
import * as foreignIpc from "../ipc/foreign";
import * as gameSettingsIpc from "../ipc/game-settings";
import type { SettingsAppliedDto, SettingsPart } from "../ipc/game-settings";
import { listHistory, rollback as rollbackIpc, rollbackChecks } from "../ipc/history";
import * as dataPacksIpc from "../ipc/data-packs";
import type { DataPackUpdateDto, WorldDataPacksDto } from "../ipc/data-packs";
import * as instancesIpc from "../ipc/instances";
import * as worldsIpc from "../ipc/worlds";
import * as localFilesIpc from "../ipc/local-files";
import type { ImportableWorldDto } from "../ipc/worlds";
import type {
  BackupResultDto,
  DeletionPreviewDto,
  ExportResultDto,
  FolderTarget,
  InstallResultDto,
  InstanceDto,
  IsolationOverride,
  MoveOutcomeDto,
  RecoverableWorldsDto,
  RestoreResultDto,
  WorldBackupListDto,
  WorldSourceDto,
} from "../ipc/instances";
import * as javaIpc from "../ipc/java";
import type { InstalledRuntimeDto, JavaInstallationDto, JavaUpdateOutcomeDto, RemoveJavaPathDto } from "../ipc/java";
import * as launchIpc from "../ipc/launch";
import { blockedFilesOf, claimBlockedFiles, claimBlockedFilesFromDownloads, downloadsFolder, parseBlockedFiles, type BlockedFileDto, type ClaimReportDto, type ModpackExportOptions, type ModpackExportOutcomeDto, type ModpackInstallOutcomeDto, type ModpackSource } from "../ipc/modpack";
import * as modpackSyncIpc from "../ipc/modpack-sync";
import { ADOPT_MODPACK_FILES_COMMAND, FINISH_MODPACK_UPDATE_COMMAND, ROLLBACK_MODPACK_COMMAND, UPDATE_MODPACK_COMMAND, type FinishMode, type ModpackSyncOutcomeDto, type PlanChoicesDto, type SettableFollowLevel } from "../ipc/modpack-sync";
import * as modsIpc from "../ipc/mods";
import * as packGateIpc from "../ipc/pack-gate";
import type { GateMode, PackGateNoticeDto, PackGateVerdictDto, SignedNotice } from "../ipc/pack-gate";
import * as packSignedIpc from "../ipc/pack-signed";
import * as packsIpc from "../ipc/packs";
import * as pluginsIpc from "../ipc/plugins";
import * as shortcutsIpc from "../ipc/shortcuts";
import type { ExternalLaunchDto } from "../ipc/shortcuts";
import * as screenshotsIpc from "../ipc/screenshots";
import { completeFirstRun, isFirstRun, listPinnedServers, setPinnedServerInstance, setPinnedServers, type PinnedServerDto } from "../ipc/system";
import * as tasksIpc from "../ipc/tasks";
import type { CoreEvent } from "../ipc/tasks";
import { forgetBisectOutcome } from "./crash-bisect";
import { describeError, errorRecord, errorRecordText, errorText, gameDirDataRejectionOf, itemFailureReason } from "./errors";
import { MANUAL_LOGIN, type DeviceLogin, type LoginIntent, type LoginKind, type LoginState } from "./login";
import { network as appNetwork, type NetworkMonitor } from "./online";
import { allowedPackGateChoices, askPackGate, cancelPackGateFor, packGateConfirmedKeys, renamePackGatePrompt, requestAutoFollow, type PackGateChoice } from "./pack-gate";
import { JAVA_UPDATES_RESOURCE } from "./queries/catalog";
import { MODPACK_SUMMARY_RESOURCE } from "./queries/discover";
import { LAUNCHER_SETTINGS_RESOURCE } from "./queries/foreign";
import { GAME_SETTINGS_BACKUP_KEY } from "./queries/game-settings";
import { MODPACK_ADOPTABLE_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_PLAN_RESOURCE, MODPACK_VERSIONS_RESOURCE, modpackHistoryKey } from "./queries/modpack";
import { MODPACK_SYNC_STATUS_RESOURCE, MODPACK_UPDATE_RESOURCE, modpackSyncStatusKey } from "./queries/modpack-follow";
import { requestModpackVersion } from "./queries/pack-link";
import { SIGNED_STATUS_RESOURCE, signedStatusKey } from "./queries/pack-signed-card";
import { invalidatePluginOverview, PLUGIN_PANEL_RESOURCE } from "./queries/plugins";
import { invalidate as invalidateResources, resources } from "./resource";
import type { Route } from "./route";
import { activeSession, gameDirInUse, launchAdmission, sessionById, sessionOf } from "./selectors";
import {
  appendSessionLogs,
  applyPhase,
  backfillSessionLogs,
  isFailureCode,
  isLoadingPhase,
  isSessionActive,
  reattachedSession,
  sessionCancelled,
  sessionCrashClue,
  sessionExited,
  sessionFailed,
  sessionLaunched,
  startSession,
  type SessionCrash,
  type SessionState,
} from "./session";
import {
  applyCompositeDownload,
  applyTaskDownload,
  applyTaskPhase,
  attemptTaskId,
  batchRetryable,
  clearFinished,
  CLONE_TASK_COMMAND,
  commandGameDir,
  completeCompositeStep,
  compositeProgress,
  COPY_WORLDS_COMMAND,
  copyWorldsTarget,
  dropSuperseded,
  exportDestination,
  findDuplicate,
  finishModpackOp,
  followMove,
  GAME_DIR_FREE_COMMANDS,
  IMPORT_WORLDS_COMMAND,
  inGameDir,
  INSTANCE_TASK_COMMANDS,
  canPause,
  isActiveTask,
  isStartedTask,
  KEEPS_DOWNLOADS_COMMANDS,
  markCancelled,
  markDone,
  markFailed,
  markPaused,
  markResumed,
  markRunning,
  modFilesBeingUpdated,
  MODPACK_SYNC_COMMANDS,
  modpackTaskOp,
  MOVE_TASK_COMMAND,
  movingKeys,
  newTask,
  packProjectKey,
  restoreJournal,
  retryBlockedReason,
  retryRepeatsReason,
  retryTask,
  SAVE_RESOURCE_COMMAND,
  sharedSavesKeys,
  startComposite,
  SUBSCRIBE_SIGNED_COMMAND,
  strandedByClone,
  SWITCH_ISOLATION_COMMAND,
  strandedByMove,
  taskByAttempt,
  tasksToStart,
  trimHistory,
  UPDATE_JAVA_COMMAND,
  UPGRADE_TASK_COMMAND,
  type CompositeProgress,
  WORLD_TASK_COMMANDS,
  type DownloadSnapshot,
  type ModpackTaskOp,
  type TaskDraft,
} from "./tasks";
import {
  detachInstanceToasts,
  detachToasts,
  dismissToast,
  EMPTY_TOASTS,
  expireToasts,
  instanceAction,
  nextToastDeadline,
  pauseToasts,
  pushToast,
  resumeToasts,
  retargetToasts,
  type Toast,
  type ToastAction,
  type ToastPauseReason,
  type ToastTone,
  type ToastsState,
} from "./toasts";
import { wordedMoveBlocker, wordedMoveFollowUp, wordedRollbackCheck } from "./worded-reasons";

// 页面不能引用 ipc/：需要手动下载的文件清单与认领结果的形状经这里给出
export type { BlockedFileDto, ClaimReportDto, PackFileAvailability, PackModDto } from "../ipc/modpack";

/**
 * 一次认领检查的结局：后端给出的认领结果，或选的文件夹读不了（不存在、不是文件夹、没有权限，错误码 io）时的后端原文。
 * 文件夹读不了是这次检查本身的结果，清单原位说明；别的失败照常 reject，交给外层统一处理。
 */
export type ClaimOutcome = { kind: "report"; report: ClaimReportDto } | { kind: "folder_error"; message: string };

// ---------------------------------------------------------------- 状态形状

/** 页面与启动层不直接引用 ipc/，直达目标的形状经这里拿。 */
export type { QuickPlayArg } from "../ipc/launch";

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
  /** 一起安装的 OptiFine 版本号（listOptiFineBuilds 给出的 edition）：原版时单独安装，Forge 时放进 mods。不给与 null 相同。 */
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

/**
 * 整合包任务做的是哪件事，决定完成通知的说法：界面上的几种（见 tasks 的 modpackTaskOp）之外，改用配置另记 adopt。adopt_revert 是
 * 回到一次中断的改用配置之前，resolve 是不知道中断的是哪种操作时的收尾。
 */
type ModpackSyncOp = ModpackTaskOp | "adopt";

/** 入队时记下的、完成落地要用的上下文。任务日志不保存它：重启后恢复的任务按命令参数推出能推出的部分。 */
type TaskMeta =
  | {
      type: "create";
      name: string;
      mcVersion: string;
      loader: LoaderKind;
      loaderVersion: string | null;
      /** 一起安装的 OptiFine 版本号（`HD_U_I6` 这样的写法），没装为 null；重启后恢复的新建任务从参数里的 optifine 读回。 */
      optifine: string | null;
      cover: string | null;
      /**
       * 入队时侧栏还有空位：安装期间占位项就显示在侧栏末尾（带安装进度）。实例目录装好之前后端不认这个 id，
       * 所以安装期间只在派生状态里固定，装好后再写进侧栏固定列表。
       */
      autoPin: boolean;
      /** 就绪后接着装的开局 Mod；重启后恢复的新建任务从参数里的 starterMods 读回。 */
      starter: StarterPick[];
    }
  | {
      type: "modpack";
      name: string;
      cover: string | null;
      modCount: number | null;
      mcVersion: string | null;
      loader: LoaderKind;
      loaderVersion: string | null;
      /**
       * 与新建的同名字段同一个规则。导入还多一层：半成品目录建好后后端认这个名字，可导入失败或取消时后端会把目录删掉，
       * 这期间写进固定列表就留下一条指向不存在实例的固定，所以同样只在派生状态里固定，装好后再写。
       */
      autoPin: boolean;
      /** 平台工程链接导入完成后提示确认开启自动跟随；其余为 null。 */
      followAfter?: "auto" | null;
    }
  /** starter：失败的新建改排补全时接过来的开局 Mod，补全好了照样接着装，重启后从参数读回；别的补全为空。 */
  | { type: "repair"; launchAfter: boolean; starter: StarterPick[] }
  /** pinFor：下载完把这个实例的 Java 固定为新装的运行时（崩溃诊断「下载 Java N」）。 */
  | { type: "java"; major: number; launchAfter: string | null; pinFor: string | null }
  /** auto：后台自动更新排的；已是最新版本时不发通知（只有后台检查与这一次取清单的来源不同时才会这样，每一轮都发就成了打扰）。 */
  | { type: "java_update"; major: number; auto: boolean }
  | { type: "mods"; instanceId: string; name: string; dependencies: number }
  /** 新实例的开局 Mod：一个组合任务装好勾选的几个。 */
  | { type: "starter"; instanceId: string; count: number }
  /** Mod 页的「安装缺少的前置」：对 count 个缺前置的 Mod 各重装一次当前版本，只补它们缺的前置。 */
  | { type: "dep_repair"; instanceId: string; count: number }
  /** worldName：数据包装进的存档在游戏里显示的名字，任务详情与完成通知写它；其余资源为 null。 */
  | { type: "resource"; instanceId: string; resourceType: InstallableResourceType; name: string; worldName: string | null }
  /** 另存到文件夹：不挂在实例上，完成通知写落盘的文件名，用不着入队时的上下文。 */
  | { type: "saved" }
  | { type: "update"; instanceId: string; name: string }
  /**
   * Mod 页「更换版本…」：与更新同一条命令。version 是换上的版本号、versionId 是它的平台版本 id；offerLock 为换上的比平台上
   * 较新的版本旧、又没设更新检查，完成通知带「锁定此版本」。重启后恢复的任务推不出这些，按没有上下文处理。
   */
  | { type: "switch"; instanceId: string; name: string; version: string; versionId: string; offerLock: boolean }
  | { type: "updates"; instanceId: string }
  /** 备份、导出、恢复存档。world 是存档文件夹名，name 是任务标题与通知里写的存档名。 */
  | { type: "world"; instanceId: string; world: string; name: string; op: "backup" | "restore" | "export" }
  /**
   * 导入、复制存档，以及切换版本隔离时把存档复制到新位置（isolate，names 可以为空）。names 是任务标题与通知里写的
   * 存档名；target 是存档落进的实例：导入与切换隔离就是 instanceId，复制可以是别的实例。
   */
  | { type: "worlds"; instanceId: string; target: string; names: string[]; op: "import" | "copy" | "isolate" }
  /** name：整合包名称（完成通知用），与命令参数 options.name 相同。 */
  | { type: "export"; name: string }
  /** 移到别的游戏目录。目标名与路径以命令的返回为准，这里只记挂在哪个实例上。 */
  | { type: "move"; instanceId: string }
  /**
   * 整合包的就地更新、回滚、中断后的收尾与改用整合包的配置。与导入同属 modpack 类别，但不是新建：不生占位实例，实例页也不换成
   * 安装视图。op 由命令与参数推出（见 tasks 的 modpackTaskOp，改用配置另记 adopt，回到一次中断的改用配置之前记 adopt_revert），
   * 决定完成通知的说法。
   * launchAfter：启动前自动对齐或回滚触发的任务，落地后以本地模式再核对一次并带着同一份直达目标启动。
   */
  | {
      type: "modpack_update";
      instanceId: string;
      op: ModpackSyncOp;
      launchAfter?: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean };
    }
  /** 复制实例：instanceId 是源实例，newName 是新实例的名字。 */
  | { type: "clone"; instanceId: string; newName: string }
  /** 升级游戏版本：升级的目标（完成通知以后端返回的实际版本为准）。 */
  | { type: "upgrade"; instanceId: string; mcVersion: string; loader: LoaderKind; loaderVersion: string | null };

export type { RecoverableWorldDto, RecoverableWorldsDto, WorldBackupDto, WorldBackupListDto, WorldSourceDto } from "../ipc/instances";
export type { DataPackDto, DataPackUpdateDto, WorldDataPacksDto } from "../ipc/data-packs";
export type { LocalFileDto, LocalFileKindDto } from "../ipc/local-files";
export type { CoverImageSlotDto } from "../ipc/instances";

/** 存档备份列表的查询 key：world-backups:<实例 id>:<存档文件夹名>。共用存档的几个实例看到同一份，失效时按前缀整个失效。 */
export const WORLD_BACKUPS_RESOURCE = "world-backups";

/** 复制与升级的按需数据（见 queries/clone-upgrade）：<前缀>:<实例 id>…。 */
const CLONE_PREVIEW_RESOURCE = "clone-preview";
const UPGRADE_PREVIEW_RESOURCE = "upgrade-preview";
const UPGRADE_RECORD_RESOURCE = "upgrade-record";

/** 游戏目录列表的查询 key（见 queries/catalog）。按前缀失效，连带发现与检查的条目。 */
const GAME_DIRS_RESOURCE = "game-dirs";

export function worldBackupsKey(instanceId: string, world: string): string {
  return `${WORLD_BACKUPS_RESOURCE}:${instanceId}:${world}`;
}

/**
 * 实例能找回的存档：与各存档的备份表同一个前缀，备份、恢复、删除备份后一起失效。末段的 * 不会是存档文件夹名
 * （Windows 文件名不许有它），只失效这一份时不会带上这个实例各存档的备份表。
 */
export function recoverableWorldsKey(instanceId: string): string {
  return `${WORLD_BACKUPS_RESOURCE}:${instanceId}:*`;
}

/**
 * 存档里的数据包列表的查询 key：挂在实例内容（content:<实例 id>）底下，实例内容失效（装完数据包、存档变了）时一起重取，
 * 换游戏目录、实例 id 落到新实例上时与实例内容一起丢掉。
 */
export function dataPacksKey(instanceId: string, world: string): string {
  return `content:${instanceId}:datapacks:${world}`;
}

interface RawState {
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

// ---------------------------------------------------------------- 常量与工具

/**
 * 跑 Forge 系安装器时缺 Java 由后端自己下载，这些任务不管成败都可能多出一个运行时。整合包更新换了加载器版本时同样要跑安装器；
 * 回滚与中断后的收尾只换回文件，不装加载器。
 */
const MAY_DOWNLOAD_JAVA = new Set(["install_version", "install_modpack", "repair_instance", "import_foreign_instance", SUBSCRIBE_SIGNED_COMMAND, UPDATE_MODPACK_COMMAND, UPGRADE_TASK_COMMAND]);

/** 任务日志里允许重放的命令：防止损坏的日志让前端调用任意命令。install_mods 与 update_mods 是前端的组合任务。 */
const TASK_COMMANDS = new Set([
  "install_version",
  "install_modpack",
  "repair_instance",
  ...MODPACK_SYNC_COMMANDS,
  "install_java",
  UPDATE_JAVA_COMMAND,
  "install_mod",
  "install_mods",
  "install_resource",
  SAVE_RESOURCE_COMMAND,
  "update_mod",
  "update_mods",
  ...WORLD_TASK_COMMANDS,
  "export_modpack",
  MOVE_TASK_COMMAND,
  "import_foreign_instance",
  SUBSCRIBE_SIGNED_COMMAND,
  CLONE_TASK_COMMAND,
  UPGRADE_TASK_COMMAND,
]);

/**
 * 实例列表里带着结果的实例设置，改了要重扫列表：简介、封面与卡面背景直接显示（图片的取图键由列表登记）；
 * 隔离会换掉工作目录，列表里的隔离生效值、存档数与 Mod 数随之变；自定内存直接给出 memoryMb。
 */
const LISTED_INSTANCE_SETTINGS = ["description", "cover", "coverImage", "background", "backgroundImage", "isolation", "memoryMb"] as const;

/** 前端的组合任务：逐项调后端命令，中途失败或取消时前面几项已经落盘。 */
const COMPOSITE_TASKS = new Set(["install_mods", "update_mods"]);
/** 运行期间占着继承链上基底版本的任务命令。整合包的更新、回滚与收尾连同目标的原版与加载器版本目录一起占住。 */
const BASE_HOLDING_COMMANDS: ReadonlySet<string> = new Set(["repair_instance", "install_modpack", "import_foreign_instance", SUBSCRIBE_SIGNED_COMMAND, ...MODPACK_SYNC_COMMANDS]);

/** opener 插件打开网址的命令（能力里已授予 opener:allow-open-url，默认作用域放行 http 与 https）。 */
const OPEN_URL_COMMAND = "plugin:opener|open_url";


/** refresh_account 判定凭据失效、只能重新登录时的错误码（petalfall-auth 的变体名）。 */
const RELOGIN_REQUIRED_CODE = "ReloginRequired";
const APP_NOT_APPROVED_CODE = "AppNotApproved";
const MSA_CLIENT_ID_MISSING_CODE = "MsaClientIdMissing";

/** 读写本机文件失败的错误码；认领时多半是选的文件夹读不了。 */
const IO_ERROR_CODE = "io";

/** load_task_journal 在日志文件损坏或版本不符时的错误码。 */
const TASK_JOURNAL_INVALID_CODE = "task_journal_invalid";

/** 账户列表与当前账户对不上时最多连读几次。只有另一路的增删恰好夹在两条读命令之间才会对不上，重读一次就该对上。 */
const ACCOUNT_READ_ATTEMPTS = 3;

const RESOURCE_KIND: Readonly<Record<InstallableResourceType, TaskKind>> = {
  mod: "mod",
  resource_pack: "resourcepack",
  shader: "shader",
  data_pack: "datapack",
};

let idSeq = 0;
function freshId(prefix: string): string {
  idSeq += 1;
  return `${prefix}-${Date.now().toString(36)}-${idSeq}`;
}

/** 把一条新会话排到末尾，先拿掉同一实例已结束还停着的那条：同一实例最多一条，再开一局时换掉它自己的结束态。 */
function withSession(sessions: readonly SessionState[], session: SessionState): readonly SessionState[] {
  return [...sessions.filter((s) => s.instanceId !== session.instanceId || isSessionActive(s)), session];
}

/**
 * 用 account 启动时正用着同一账户的那一局（有几局时取最早开的）；没有为 null。离线账户不算：它不经验证服务器，
 * 两局同名也不会互相顶下线。
 */
function sameAccountSession(state: Pick<RawState, "sessions">, account: Account): SessionState | null {
  if (account.kind === "offline") return null;
  const found = state.sessions.find((s) => isSessionActive(s) && s.accountUuid === account.uuid);
  return found === undefined ? null : found;
}

const INITIAL_STATUS: Record<Slice, SliceStatus> = {
  settings: { kind: "loading" },
  accounts: { kind: "loading" },
  instances: { kind: "loading" },
  pins: { kind: "loading" },
  tasks: { kind: "loading" },
  firstRun: { kind: "loading" },
};

function initialRaw(): RawState {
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
 * 任务失败记录：需要手动下载的文件清单随记录进任务日志，失败态据此列出清单、重新检查后重试；移动被拦下时拦着它的那一项
 * 也随记录存下，失败原因按它的种类写。
 */
function failureRecord(error: unknown): TaskError {
  const record = errorRecord(error);
  const blocked = blockedFilesOf(error);
  const blocker = instancesIpc.moveBlockerOf(error);
  return { ...record, ...(blocked === null ? {} : { blocked_files: blocked }), ...(blocker === null ? {} : { move_blocker: wordedMoveBlocker(blocker) }) };
}

/** 任务日志里读回的失败记录：带着清单或拦截项时逐项校验，形状不对按日志损坏报错；较早的日志没有它们，原样读入。 */
function journalTask(task: Task): Task {
  const error = task.error;
  if (error === null || (error.blocked_files === undefined && error.move_blocker === undefined)) return task;
  const where = `任务 ${task.id} 的 error`;
  return {
    ...task,
    error: {
      ...error,
      ...(error.blocked_files === undefined ? {} : { blocked_files: parseBlockedFiles(error.blocked_files, `${where}.blocked_files`) }),
      ...(error.move_blocker === undefined ? {} : { move_blocker: wordedMoveBlocker(instancesIpc.parseMoveBlocker(error.move_blocker, `${where}.move_blocker`)) }),
    },
  };
}

/** 组合任务的各项（装 Mod、更新 Mod）都按发起时的游戏目录核对，commandGameDir 不会给它们 null；给了就是那张表漏了它们。 */
function requiredGameDir(gameDir: string | null, command: string): string {
  if (gameDir === null) throw new Error(`组合任务 ${command} 没有带发起时的游戏目录`);
  return gameDir;
}

function strArg(args: Record<string, unknown>, key: string, command: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`任务 ${command} 的参数 ${key} 应为字符串`);
  return value;
}

function strListArg(args: Record<string, unknown>, key: string, command: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.length === 0 || value.some((v) => typeof v !== "string")) throw new Error(`任务 ${command} 的参数 ${key} 应为非空的字符串数组`);
  return value as string[];
}

function nullableStrArg(args: Record<string, unknown>, key: string, command: string): string | null {
  const value = args[key];
  if (value !== null && typeof value !== "string") throw new Error(`任务 ${command} 的参数 ${key} 应为字符串或 null`);
  return value;
}

/**
 * 后端原样下发的加载器键（命令参数、未完成标记里记下的安装内容）这一版认不认得；null 是原版。类型上只有这几种，盘上的标记却可能是
 * 新版写下的（降级后读到），渲染期的派生不能为它抛错，要先问这一句。
 */
function isKnownLoaderKey(value: string | null): value is Exclude<LoaderKind, "vanilla"> | null {
  return value === null || value === "fabric" || value === "quilt" || value === "forge" || value === "neoforge";
}

function loaderOfArg(value: string | null): LoaderKind {
  if (!isKnownLoaderKey(value)) throw new Error(`未知的加载器：${value}`);
  return value === null ? "vanilla" : value;
}

/** 整合包版本号在任务详情与通知里的写法：第三方文字先过滤；导入时不知道（null）写「版本未知」。 */
function packVersion(versionNumber: string | null): string {
  return versionNumber === null ? MODPACK_SYNC_COPY.versionUnknown : thirdPartyPlain(versionNumber, "version");
}

/** 门禁结论落定之后接着做什么：启动前检查放行就启动、更新完接着启动；整合包卡上的「立即更新」只更新。 */
type GateFollowUp =
  | { kind: "launch"; accountUuid: string; quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean }
  | { kind: "update" };

/** 启动类的选择只出现在启动前检查的门禁卡上（allowedPackGateChoices 按来源去掉了它们），立即更新的卡交回它就是违约。 */
function launchFollowUp(follow: GateFollowUp, choice: PackGateChoice): Extract<GateFollowUp, { kind: "launch" }> {
  if (follow.kind !== "launch") throw new Error(`立即更新的门禁卡不提供 ${choice}`);
  return follow;
}

/**
 * 这次升级是给原版实例装上加载器、游戏版本不变：任务行与开工通知按这件事说。在副本上装也算，副本复制出来与原实例一样是
 * 原版，完成通知按升级结果判断，本来就说成安装了加载器。
 */
function addsLoader(inst: Pick<InstanceSummary, "loader" | "mcVersion">, plan: UpgradePlan): boolean {
  return inst.loader === "vanilla" && plan.target.loader !== null && plan.target.mc_version === inst.mcVersion;
}

/**
 * 升级任务是不是在给原版实例装加载器。入队时把这件事记在命令参数的 addLoader 里（见 upgradeInstance）：命令参数里没有
 * 升级前的加载器，实例摘要在任务做完、落地重扫回来之前就可能已是新的加载器，事后推不出来。参数随任务日志保存，重启后照样认得出。
 */
export function addsLoaderTask(task: Pick<Task, "spec">): boolean {
  return task.spec.command === UPGRADE_TASK_COMMAND && task.spec.args.addLoader === true;
}

/** 重启后恢复的任务没有入队时的上下文，按命令参数推出能推出的部分。 */
function metaFromSpec(task: Task): TaskMeta | null {
  const { command, args } = task.spec;
  switch (command) {
    case "install_version":
      return {
        type: "create",
        name: strArg(args, "targetName", command),
        mcVersion: strArg(args, "id", command),
        loader: loaderOfArg(nullableStrArg(args, "loader", command)),
        loaderVersion: nullableStrArg(args, "loaderVersion", command),
        // 不装 OptiFine 时入队不写这个键
        optifine: "optifine" in args ? nullableStrArg(args, "optifine", command) : null,
        cover: null,
        // 重启后恢复的新建任务不知道当时侧栏的余量：按「有空位就固定」处理
        autoPin: true,
        starter: starterPicksArg(args, command),
      };
    case "install_modpack":
      // 与新建同理，按「有空位就固定」处理
      return { type: "modpack", name: strArg(args, "name", command), cover: null, modCount: null, mcVersion: null, loader: "vanilla", loaderVersion: null, autoPin: true };
    case "repair_instance":
      return { type: "repair", launchAfter: false, starter: starterPicksArg(args, command) };
    case "install_java": {
      const major = args.requiredMajor;
      if (typeof major !== "number") throw new Error("任务 install_java 缺少 requiredMajor");
      return { type: "java", major, launchAfter: null, pinFor: null };
    }
    case UPDATE_JAVA_COMMAND: {
      const major = args.requiredMajor;
      if (typeof major !== "number") throw new Error(`任务 ${UPDATE_JAVA_COMMAND} 缺少 requiredMajor`);
      return { type: "java_update", major, auto: false };
    }
    case "install_mods": {
      const items = modItems(args);
      if (args.starter === true) return { type: "starter", instanceId: strArg(args, "versionId", command), count: items.length };
      if (args.depRepair === true) return { type: "dep_repair", instanceId: strArg(args, "versionId", command), count: items.length };
      return { type: "mods", instanceId: strArg(args, "versionId", command), name: items[0].title, dependencies: items.length - 1 };
    }
    case "update_mods":
      return { type: "updates", instanceId: strArg(args, "versionId", command) };
    case SAVE_RESOURCE_COMMAND:
      return { type: "saved" };
    // 任务日志只记了文件夹名，恢复出来的任务按文件夹名称呼存档
    case "backup_world":
    case "export_world":
    case "restore_world_backup": {
      const world = strArg(args, "world", command);
      const op = command === "backup_world" ? "backup" : command === "export_world" ? "export" : "restore";
      return { type: "world", instanceId: strArg(args, "id", command), world, name: world, op };
    }
    // 同样只记了位置：复制的按文件夹名称呼，导入的按来源里那一层的文件夹名（存档就是来源本身时按来源的名字）
    case IMPORT_WORLDS_COMMAND: {
      const id = strArg(args, "id", command);
      const source = strArg(args, "source", command);
      return { type: "worlds", instanceId: id, target: id, names: strListArg(args, "worlds", command).map((path) => lastSegment(path === "" ? source : path)), op: "import" };
    }
    case COPY_WORLDS_COMMAND:
      return { type: "worlds", instanceId: strArg(args, "id", command), target: strArg(args, "target", command), names: strListArg(args, "worlds", command), op: "copy" };
    case SWITCH_ISOLATION_COMMAND: {
      const id = strArg(args, "id", command);
      const picked = args.worlds;
      if (!Array.isArray(picked) || picked.some((w) => typeof w !== "string")) throw new Error(`任务 ${command} 的参数 worlds 应为字符串数组`);
      return { type: "worlds", instanceId: id, target: id, names: picked as string[], op: "isolate" };
    }
    case "export_modpack": {
      const options = args.options;
      if (typeof options !== "object" || options === null) throw new Error("任务 export_modpack 缺少 options");
      return { type: "export", name: strArg(options as Record<string, unknown>, "name", command) };
    }
    case MOVE_TASK_COMMAND:
      return { type: "move", instanceId: strArg(args, "id", command) };
    // 不能落进导入整合包那一支：那一支推出的是新建的上下文，会生出占位实例
    case UPDATE_MODPACK_COMMAND:
    case ROLLBACK_MODPACK_COMMAND:
    case FINISH_MODPACK_UPDATE_COMMAND: {
      const op = modpackTaskOp(task);
      if (op === null) throw new Error(`任务 ${command} 推不出整合包操作的方向`);
      // 收尾的参数记着中断的是哪种操作：改用配置的收尾按改用配置说。较早写入任务日志的记录没有这一项，按方向说
      if (command === FINISH_MODPACK_UPDATE_COMMAND && pendingKindArg(args, command) === "adopt") {
        return { type: "modpack_update", instanceId: strArg(args, "id", command), op: op === "update" ? "adopt" : "adopt_revert" };
      }
      return { type: "modpack_update", instanceId: strArg(args, "id", command), op };
    }
    case ADOPT_MODPACK_FILES_COMMAND:
      return { type: "modpack_update", instanceId: strArg(args, "id", command), op: "adopt" };
    case "import_foreign_instance":
    case SUBSCRIBE_SIGNED_COMMAND:
      // 与导入整合包同形：重启后不知道当时侧栏的余量，按「有空位就固定」处理
      return { type: "modpack", name: strArg(args, "name", command), cover: null, modCount: null, mcVersion: null, loader: "vanilla", loaderVersion: null, autoPin: true };
    case CLONE_TASK_COMMAND:
      return { type: "clone", instanceId: strArg(args, "id", command), newName: strArg(args, "newName", command) };
    case UPGRADE_TASK_COMMAND: {
      const target = args.target;
      if (typeof target !== "object" || target === null) throw new Error("任务 upgrade_instance 缺少 target");
      const t = target as Record<string, unknown>;
      return {
        type: "upgrade",
        instanceId: strArg(args, "id", command),
        mcVersion: strArg(t, "mc_version", command),
        loader: loaderOfArg(nullableStrArg(t, "loader", command)),
        loaderVersion: nullableStrArg(t, "loader_version", command),
      };
    }
    default:
      return null;
  }
}

/** 收尾任务参数里中断的操作种类。较早写入任务日志的记录没有这个键，为 null。 */
function pendingKindArg(args: Record<string, unknown>, command: string): modpackSyncIpc.PendingApplyDto["kind"] | null {
  if (!("pendingKind" in args)) return null;
  const kind = args.pendingKind;
  const known: readonly unknown[] = modpackSyncIpc.PENDING_KINDS;
  if (!known.includes(kind)) throw new Error(`任务 ${command} 的 pendingKind 不认识：${JSON.stringify(kind)}`);
  return kind as modpackSyncIpc.PendingApplyDto["kind"];
}

interface ModItem {
  platform: Platform;
  projectId: string;
  modVersionId: string;
  title: string;
  /** 平台声明的文件大小（组合任务的进度按它折算）；平台没声明、或较早写入任务日志的记录没有这一项时为 null。 */
  fileSize: number | null;
  /** 随计划带进来的前置：实例里已有同一个 Mod 时不动它。较早写入任务日志的记录没有这一项，按点名安装处理。 */
  asDependency: boolean;
}

/** 组合任务一项的声明大小。较早写入任务日志的记录没有这个键，与平台没声明大小同样按 null 处理。 */
function fileSizeArg(r: Record<string, unknown>, command: string): number | null {
  if (!("fileSize" in r) || r.fileSize === null) return null;
  const size = r.fileSize;
  if (typeof size !== "number" || !Number.isFinite(size) || size < 0) throw new Error(`任务 ${command} 的 fileSize 应为非负数或 null：${String(size)}`);
  return size;
}

function modItems(args: Record<string, unknown>): ModItem[] {
  const raw = args.items;
  if (!Array.isArray(raw) || raw.length === 0) throw new Error("组合任务 install_mods 缺少 items");
  return raw.map((item: unknown, i) => {
    const r = item as Record<string, unknown>;
    if (typeof r !== "object" || r === null) throw new Error(`install_mods 第 ${i} 项不是对象`);
    const platform = r.platform;
    if (platform !== "modrinth" && platform !== "curseforge") throw new Error(`install_mods 第 ${i} 项平台不对：${String(platform)}`);
    return {
      platform,
      projectId: strArg(r, "projectId", "install_mods"),
      modVersionId: strArg(r, "modVersionId", "install_mods"),
      title: strArg(r, "title", "install_mods"),
      fileSize: fileSizeArg(r, "install_mods"),
      asDependency: r.asDependency === true,
    };
  });
}

/**
 * 新建与补全任务参数里的 starterMods：勾选的开局 Mod 跟着参数写进任务表，重启后恢复的任务据此仍会在就绪后接着装。
 * 调后端命令时去掉这个键；没勾开局 Mod 时不写这个键，较早写下的记录也没有，都按空列表处理。
 */
function starterArgs(starter: readonly StarterPick[]): { starterMods?: StarterPick[] } {
  return starter.length === 0 ? {} : { starterMods: starter.map((pick) => ({ projectId: pick.projectId, modVersionId: pick.modVersionId, title: pick.title, fileSize: pick.fileSize })) };
}

function starterPicksArg(args: Record<string, unknown>, command: string): StarterPick[] {
  if (!("starterMods" in args)) return [];
  const raw = args.starterMods;
  if (!Array.isArray(raw)) throw new Error(`任务 ${command} 的 starterMods 应为数组：${String(raw)}`);
  return raw.map((item: unknown, i) => {
    if (typeof item !== "object" || item === null) throw new Error(`任务 ${command} 的 starterMods 第 ${i} 项不是对象`);
    const r = item as Record<string, unknown>;
    return { projectId: strArg(r, "projectId", command), modVersionId: strArg(r, "modVersionId", command), title: strArg(r, "title", command), fileSize: fileSizeArg(r, command) };
  });
}

interface UpdateItem {
  fileName: string;
  platform: Platform;
  projectId: string;
  modVersionId: string;
  /** Mod 名（完成通知用）；较早写入任务日志的记录没有这一项，为 null。 */
  title: string | null;
  /** 新版本的声明大小，含义同 ModItem.fileSize。 */
  fileSize: number | null;
  /** 入队时装着的版本；较早写入任务日志的记录没有这一项，为 null。 */
  fromVersionId: string | null;
}

function updateItems(args: Record<string, unknown>): UpdateItem[] {
  const raw = args.items;
  if (!Array.isArray(raw) || raw.length === 0) throw new Error("组合任务 update_mods 缺少 items");
  return raw.map((item: unknown, i) => {
    const r = item as Record<string, unknown>;
    if (typeof r !== "object" || r === null) throw new Error(`update_mods 第 ${i} 项不是对象`);
    const platform = r.platform;
    if (platform !== "modrinth" && platform !== "curseforge") throw new Error(`update_mods 第 ${i} 项平台不对：${String(platform)}`);
    return {
      fileName: strArg(r, "fileName", "update_mods"),
      platform,
      projectId: strArg(r, "projectId", "update_mods"),
      modVersionId: strArg(r, "modVersionId", "update_mods"),
      title: "title" in r ? strArg(r, "title", "update_mods") : null,
      fileSize: fileSizeArg(r, "update_mods"),
      fromVersionId: "fromVersionId" in r ? strArg(r, "fromVersionId", "update_mods") : null,
    };
  });
}

/** 「全部更新」这一次尝试实际换掉的 Mod（重试时只含这一次换的）与它们没有照办的前置。 */
interface UpdatesOutcome {
  updated: UpdateItem[];
  skipped: modsIpc.SkipNoteDto[];
}

/** 组合安装任务里各项没有照办的前置；kept 是实例里已有同一个 Mod、因此没装的项数。 */
interface InstallsOutcome {
  skipped: modsIpc.SkipNoteDto[];
  kept: number;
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

/** 等 predicate 成立；超时以 timeoutError 拒绝。 */
function waitUntil(subscribe: (listener: () => void) => () => void, predicate: () => boolean, timeoutMs: number, timeoutError: () => Error): Promise<void> {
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

// ---------------------------------------------------------------- 改名

/**
 * 命令参数里指向实例的那一项：失败任务重试时按它重新调用命令。install_version 是要建的名字：新建失败留下的半成品改了名，
 * 重试按这个名字认出半成品改排补全，不跟过去的话会在旧名字下再装一份，半成品一直留着。
 */
const INSTANCE_ARG: Readonly<Record<string, string>> = {
  install_version: "targetName",
  // 失败的导入留下半成品时才改得到名字：任务跟着实例走，半成品占着名字时后端拒绝，玩家删掉它再导入，不在旧名字下悄悄再来一份
  install_modpack: "name",
  repair_instance: "id",
  install_mod: "versionId",
  install_mods: "versionId",
  install_resource: "versionId",
  update_mod: "versionId",
  update_mods: "versionId",
  backup_world: "id",
  export_world: "id",
  restore_world_backup: "id",
  [IMPORT_WORLDS_COMMAND]: "id",
  [COPY_WORLDS_COMMAND]: "id",
  [SWITCH_ISOLATION_COMMAND]: "id",
  export_modpack: "id",
  move_instance: "id",
  [UPDATE_MODPACK_COMMAND]: "id",
  [ROLLBACK_MODPACK_COMMAND]: "id",
  [FINISH_MODPACK_UPDATE_COMMAND]: "id",
  [ADOPT_MODPACK_FILES_COMMAND]: "id",
  // 与 install_modpack 同理
  import_foreign_instance: "name",
  [SUBSCRIBE_SIGNED_COMMAND]: "name",
  clone_instance: "id",
  upgrade_instance: "id",
};

/**
 * 换游戏目录后要重取的按需数据：实例 id 只在一个游戏目录里唯一，同名实例换了目录就是另一个；游玩统计按游戏目录分开记；
 * 多人游戏列表读的是该目录下的 servers.dat；PCL、HMCL 版本设置的预览读的是该目录下的各实例，留着旧目录的预览再写入，
 * 会按旧目录看到的结果写进新目录的同名实例。
 */
const GAME_DIR_SCOPED_RESOURCES = [
  "mods",
  "content",
  "settings",
  "history",
  "crash",
  "log",
  "mod-updates",
  "mod-changelog",
  "pack-updates",
  "plan",
  "match",
  "installed-sources",
  "memory-advice",
  "play-stats",
  "servers:known",
  WORLD_BACKUPS_RESOURCE,
  MODPACK_UPDATE_RESOURCE,
  MODPACK_SYNC_STATUS_RESOURCE,
  SIGNED_STATUS_RESOURCE,
  MODPACK_VERSIONS_RESOURCE,
  MODPACK_PLAN_RESOURCE,
  MODPACK_HISTORY_RESOURCE,
  MODPACK_ADOPTABLE_RESOURCE,
  LAUNCHER_SETTINGS_RESOURCE,
  UPGRADE_RECORD_RESOURCE,
] as const;

/**
 * key 里带实例 id 的按需数据（<前缀>:<实例 id>…）。实例删除、改名后原 id 下没人订阅的条目还留在缓存里，之后再有实例
 * 用上这个 id（新建、导入同名实例，或把别的实例改成这个名字）时一订阅就直接拿到前一个实例的 Mod、设置、日志与安装计划，
 * 所以 id 一落到新实例上就丢掉它们。不在改名当时丢原 id 的：改名发起的页面那一刻还订阅着原 id，失效会让它按已经不在的
 * 实例重取、在缓存里留下一条报错。
 */
const INSTANCE_SCOPED_RESOURCES = [
  "mods",
  "content",
  "history",
  "crash",
  "log",
  "settings",
  "mod-updates",
  "mod-changelog",
  "pack-updates",
  "plan",
  "memory-advice",
  WORLD_BACKUPS_RESOURCE,
  MODPACK_UPDATE_RESOURCE,
  MODPACK_SYNC_STATUS_RESOURCE,
  SIGNED_STATUS_RESOURCE,
  MODPACK_VERSIONS_RESOURCE,
  MODPACK_PLAN_RESOURCE,
  MODPACK_HISTORY_RESOURCE,
  MODPACK_ADOPTABLE_RESOURCE,
  CLONE_PREVIEW_RESOURCE,
  UPGRADE_PREVIEW_RESOURCE,
  UPGRADE_RECORD_RESOURCE,
] as const;

/** 批量动作里失败几项的通知正文：后端给的原因只有一种时照写原文，不止一种时不挑一条代表全部。 */
function batchFailureReason(errors: readonly { code: string; message: string; detail?: unknown }[]): string {
  const distinct = [...new Set(errors.map(itemFailureReason))];
  if (distinct.length === 0) throw new Error("没有失败项却要写失败原因");
  return distinct.length === 1 ? distinct[0] : TOAST_COPY.mixedReasons;
}

/**
 * 改名、删除只差游玩记录没跟上时命令以这个码拒绝：目录、侧栏固定与当前选中都已改好，照成功处理再提示；
 * 没改成的记录由后端记着，之后读写游玩记录时补上。其余错误照常冒泡。
 */
function playRecordsLag(err: unknown): IpcError {
  if (isIpcError(err) && err.code === instancesIpc.PLAY_RECORDS_FAILED_ERROR_CODE) return err;
  throw err;
}

/**
 * 改名只差游玩记录或存档备份没跟上时命令以这两个码之一拒绝：目录、侧栏固定与当前选中都已改好，照成功处理再分别提示。
 * 两样都没跟上时后端报的是游玩记录那一个。其余错误照常冒泡。
 */
function renameLag(err: unknown): IpcError {
  if (isIpcError(err) && (err.code === instancesIpc.PLAY_RECORDS_FAILED_ERROR_CODE || err.code === instancesIpc.WORLD_BACKUPS_NOT_MOVED_ERROR_CODE)) return err;
  throw err;
}

/** world_backups_not_moved 的 detail.path：留在旧名下的备份目录。缺了就是契约被破坏。 */
function strandedBackups(err: IpcError): string {
  const detail = err.detail;
  if (typeof detail === "object" && detail !== null && "path" in detail && typeof detail.path === "string") return detail.path;
  throw new Error(`改名报 ${err.code} 却没给出 detail.path：${err.message}`);
}

/** 改名报 play_records_failed 或 world_backups_not_moved 时的 detail.renamed_to：改名已落盘后的新 id。缺了就是契约被破坏。 */
function renamedTo(err: IpcError): string {
  const detail = err.detail;
  if (typeof detail === "object" && detail !== null && "renamed_to" in detail && typeof detail.renamed_to === "string") return detail.renamed_to;
  throw new Error(`改名报 ${err.code} 却没给出 detail.renamed_to：${err.message}`);
}

/**
 * 实例改名后任务里的实例 id 一并换掉：任务行的「查看实例」、重试时重新调用的命令参数都要指向新名字，行上写的实例名也一样。
 * 后端拒绝的是正占着实例的任务，这里换的是还没开始的（排队中）与已结束的（失败的可以重试）。
 * 标题只有补全、移动、复制与升级任务写的是实例：别的写 Mod 或存档名，存档与实例同名时也不能跟着改。
 */
function renamedTitle(task: Task, to: string): string {
  if (task.spec.command === MOVE_TASK_COMMAND) return TASK_TEXT.moveTitle(to);
  if (task.spec.command === CLONE_TASK_COMMAND) return TASK_TEXT.cloneTitle(to);
  if (task.spec.command === UPGRADE_TASK_COMMAND) return addsLoaderTask(task) ? addLoaderTitle(task, to) : TASK_TEXT.upgradeTitle(to);
  if (task.spec.command !== "repair_instance") return task.title;
  return task.spec.args.reinstallLoader === true ? TASK_TEXT.reinstallLoaderTitle(to) : TASK_TEXT.repairTitle(to);
}

/** 「安装加载器」发起的升级任务的标题：装的是哪个加载器从参数的目标里读。 */
function addLoaderTitle(task: Task, instance: string): string {
  const meta = metaFromSpec(task);
  if (meta === null || meta.type !== "upgrade" || meta.loader === "vanilla") throw new Error(`任务 ${task.id} 标着安装加载器，目标里却没有加载器`);
  return TASK_TEXT.addLoaderTitle(instance, LOADER_NAME[meta.loader]);
}

function renamedTask(task: Task, from: string, to: string): Task {
  // 复制存档另按 target 指着目标实例（可以就是自己）：目标改了名，重试要复制进新名字，不能落到旧名字（之后可能是另一个实例）上
  const retargeted =
    task.spec.command === COPY_WORLDS_COMMAND && task.spec.args.target === from
      ? { ...task, detail: TASK_TEXT.renamedDetail(task.detail, from, to), spec: { ...task.spec, args: { ...task.spec.args, target: to } } }
      : task;
  if (retargeted.instanceId !== from) return retargeted;
  const key = INSTANCE_ARG[retargeted.spec.command];
  const args = key !== undefined && retargeted.spec.args[key] === from ? { ...retargeted.spec.args, [key]: to } : retargeted.spec.args;
  const title = renamedTitle(retargeted, to);
  return { ...retargeted, instanceId: to, title, detail: TASK_TEXT.renamedDetail(retargeted.detail, from, to), spec: { ...retargeted.spec, args } };
}

/** 入队上下文里指向实例的字段：落地时的失效、通知文案与装好后的启动、固定都按它走。 */
function renamedMeta(meta: TaskMeta, from: string, to: string): TaskMeta {
  const swap = (value: string | null) => (value === from ? to : value);
  switch (meta.type) {
    case "mods":
    case "starter":
    case "dep_repair":
    case "resource":
    case "update":
    case "switch":
    case "updates":
    case "world":
    case "move":
    case "modpack_update":
    case "clone":
    case "upgrade":
      return meta.instanceId === from ? { ...meta, instanceId: to } : meta;
    case "java":
      return meta.launchAfter === from || meta.pinFor === from ? { ...meta, launchAfter: swap(meta.launchAfter), pinFor: swap(meta.pinFor) } : meta;
    case "worlds":
      return meta.instanceId === from || meta.target === from ? { ...meta, instanceId: meta.instanceId === from ? to : meta.instanceId, target: meta.target === from ? to : meta.target } : meta;
    case "create":
    case "modpack":
      return meta.name === from ? { ...meta, name: to } : meta;
    case "repair":
    case "export":
    case "saved":
    case "java_update":
      return meta;
  }
}

/** 等登录后继续的启动挂在实例上：改名在弹窗开着时落盘的话，登录后要启动的是新名字。 */
function renamedLogin(login: LoginState | null, from: string, to: string): LoginState | null {
  if (login === null || login.intent.kind !== "launch" || login.intent.instanceId !== from) return login;
  return { ...login, intent: { ...login.intent, instanceId: to } };
}

function renameRecordKey<T>(record: Readonly<Record<string, T>>, from: string, to: string): Readonly<Record<string, T>> {
  if (!(from in record)) return record;
  const { [from]: moved, ...rest } = record;
  return { ...rest, [to]: moved };
}

function omitRecordKey<T>(record: Readonly<Record<string, T>>, key: string): Readonly<Record<string, T>> {
  if (!(key in record)) return record;
  const { [key]: _removed, ...rest } = record;
  return rest;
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
function prunedTaskRefs(raw: RawState): Partial<RawState> {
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

type CreationMeta = Extract<TaskMeta, { type: "create" | "modpack" }>;

/**
 * install 标记里记下的这次要装的内容，换成实例摘要的说法。别的种类的标记、没有标记或标记里没记安装内容时为 null；标记里的加载器
 * 这一版认不出时（降级后读到新版写下的标记）也为 null，由调用方用扫到的内容，不把类型之外的键带进实例摘要。
 * 单独安装的 OptiFine 同样取标记里的：重装它期间盘上是补丁前的原版 JSON，扫不出它。版本号拼成扫描到的那种写法（`1.20.1_HD_U_I6`），
 * 装好重扫后标签不变样。与 Forge 一起安装的不给：它放进 mods，不在版本 JSON 里，装好后扫不出这个标签，安装期间也不该有。
 */
function markedInstall(inst: InstanceSummary): (Pick<InstanceSummary, "loader" | "loaderVersion" | "extraLoaders"> & { mcVersion: string }) | null {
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
function scannedOptifine(inst: Pick<InstanceSummary, "extraLoaders">): string | null {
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
class StateDeriver {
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

// ---------------------------------------------------------------- 容器

export class LauncherStore {
  private raw: RawState = initialRaw();
  private view: LauncherState | null = null;
  private viewOf: RawState | null = null;
  private readonly deriver = new StateDeriver();
  private listeners = new Set<() => void>();

  private started = false;
  private booted = false;
  private unlisteners: UnlistenFn[] = [];
  private disposed = false;
  private subscriptionGen = 0;

  private toastTimer: ReturnType<typeof setTimeout> | null = null;
  /** 已结束（stopped）的会话各自的停留计时，按会话 id 记（见 scheduleLingers）。 */
  private readonly lingerTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private deviceTimer: ReturnType<typeof setTimeout> | null = null;
  private journalTimer: ReturnType<typeof setTimeout> | null = null;
  private loginGen = 0;
  private lastScanAt = 0;
  /** 已经为之重扫过的各次启动（见 onLaunchPhase）。 */
  private readonly launchScanned = new Set<string>();
  /** 收到过几次游戏退出，以及每个实例最近一次退出是第几次（见 adoptRunningGame）。 */
  private exitSeq = 0;
  private readonly lastExitSeq = new Map<string, number>();
  /** 实例重扫的发出序号与已采纳的最晚序号（见 fetchInstances）。 */
  private scanIssued = 0;
  private scanApplied = 0;
  /** 重扫又撞上的、实例库已经原位说着的同一个数据格式拒绝（见 adoptScanRefusal）：report 不再为它们发通知。 */
  private readonly repeatedRefusals = new WeakSet<IpcError>();
  /** 账户读取的发出序号与已采纳的最晚序号（见 fetchAccounts）。 */
  private accountsIssued = 0;
  private accountsApplied = 0;
  /** 全局设置与侧栏固定读取的发出序号与已采纳的最晚序号（见 fetchSettings、fetchPins）。 */
  private settingsIssued = 0;
  private settingsApplied = 0;
  private pinsIssued = 0;
  private pinsApplied = 0;
  /**
   * 最近一次写入的当前实例，以及写入发出时设置读取已发出到第几次（见 selectInstance、fetchSettings）。
   * 写入没有返回整份配置，晚到的旧读取不能整份丢掉（里面可能有改设置之后读到的别的字段），只把当前实例按写入改正。
   */
  private selectionWrite: { id: string; readsIssued: number } | null = null;
  private failureBatch: { toastId: string; startedAt: number; reasons: string[]; taskIds: string[] } | null = null;
  /**
   * 任务失败通知报的是哪些任务：通知 id 到任务 id。这些任务都离开失败（重试排回队列、改排补全、被接替或中断前已装完而撤下、
   * 被清除）之后撤下这条通知：它说的失败已经不成立，上面的「重试」再点会因任务不在失败态被拒。
   */
  private readonly failureToasts = new Map<string, Set<string>>();
  private renameSeq = 0;
  private moveSeq = 0;
  /** 这次运行里落盘过的改名，按先后：等着 IPC 的流程把手里的 id 跟到现在的名字（见 renamedSince）。 */
  private readonly renames: { from: string; to: string }[] = [];
  /**
   * 任务日志读没读出来。unread 期间（首查进行中，或读失败、还可能读出来）不写回：写回会用内存里的表覆盖那份没读到的历史。
   * invalid 是文件损坏或版本不符，内容本来就救不回来，照常写回，免得任务表从此再也存不下来。
   */
  private journalState: "unread" | "read" | "invalid" = "unread";
  /** 最近一次写任务日志用的序号；读到日志后从盘上那份的序号之后接着编（见 saveJournal）。 */
  private journalSeq = 0;
  /** 首次启动向导的第一步已经提交（后端已记下向导完成）。 */
  private firstRunCommitted = false;
  /**
   * 已请求取消、还没落定的尝试（attemptTaskId）。后端只记「取消时不在运行」的 id：组合任务的某一项在取消宽限期内
   * 照常做完时按成功返回，同一个 id 再登记拿到的是全新的令牌，下一项会照常开始。所以取消要由前端记着，每开始一项前查一次。
   */
  private readonly cancelRequested = new Set<string>();
  /** 运行中组合任务的进度游标（按 attemptTaskId）：它的下载进度按整体折算，见 CompositeProgress。 */
  private readonly composites = new Map<string, CompositeProgress>();
  /**
   * 实例正在被删除、完成后不再落地的任务（任务 id）。删除前取消它们，但取消可能没赶上：任务在取消宽限期内照常做完时，
   * 写封面、写固定、弹「已就绪」都是对一个马上要删掉的实例做的，提示也会和结果对不上。
   */
  private readonly discardLanding = new Set<string>();
  /** 固定服务器的读改写排成一条链：两次切换并发时，后一次要等前一次写完再读，否则先写的那台会被后写的覆盖。 */
  private serverPinChain: Promise<void> = Promise.resolve();
  /**
   * 侧栏固定的读改写同样排成一条链：每一次都按 raw.pins 算出整份新列表写回，前一次还没写完时读到的是旧列表，
   * 两次固定、或装好的新实例落地自动固定撞上用户取消固定，后写的会把先写的那一项冲掉。
   */
  private sidebarPinChain: Promise<void> = Promise.resolve();
  /**
   * 实例设置只能整份写入，改一项要先读出整份再写回。设置页连着改两项（或装好的 Java 落地固定、崩溃页一键调内存撞上
   * 用户在改设置）时，两次都读到改前的那份，后写的会把先写的那一项冲回去。所以同一实例（键不分大小写）的读改写排成一条链。
   */
  private readonly settingsChains = new Map<string, Promise<void>>();
  /** 首次读取实例列表后触发一次后台预取；整个运行期只触发一次。 */
  private packPrefetched = false;
  /** 每次启动前整合包检查的自增令牌，用于丢弃已被取消或跳过的过时结果。 */
  private packCheckSeq = 0;
  /** 正在检查的实例对应的启动上下文，供「跳过检查」立刻切换为本地核对。 */
  private readonly packCheckContext = new Map<string, { accountUuid: string; quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean }>();
  /** 正在展示门禁卡或执行门禁后续动作的实例集合，防止等待期间同实例重入启动。 */
  private readonly packGatePending = new Set<string>();
  /** 平台连不上的放行通知，每个平台一次运行只提示一次。 */
  private readonly notifiedUnreachablePlatforms = new Set<Platform>();

  readonly actions: LauncherActions;
  private readonly net: NetworkMonitor;
  private unobserveResources: (() => void) | null = null;

  /** network 供测试注入；应用里用全应用唯一的联网状态。 */
  constructor(options: { network?: NetworkMonitor } = {}) {
    this.net = options.network === undefined ? appNetwork : options.network;
    this.actions = observeFailures(this.createActions(), (error) => this.net.reportFailure(error));
  }

  // ---------------------------------------------------------------- 订阅

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getState = (): LauncherState => {
    if (this.view === null || this.viewOf !== this.raw) {
      this.view = this.deriver.derive(this.raw);
      this.viewOf = this.raw;
    }
    return this.view;
  };

  private set(patch: Partial<RawState> | ((raw: RawState) => Partial<RawState>)): void {
    const next = typeof patch === "function" ? patch(this.raw) : patch;
    const before = this.raw;
    const merged = { ...this.raw, ...next };
    // 任务只会经任务表与 landing 离开，它们变了才核对挂在任务 id 上的记录
    this.raw = next.tasks !== undefined || next.landing !== undefined ? { ...merged, ...prunedTaskRefs(merged) } : merged;
    if (next.toasts !== undefined && next.toasts !== before.toasts) this.scheduleToastExpiry();
    if (next.sessions !== undefined && next.sessions !== before.sessions) this.scheduleLingers();
    for (const listener of [...this.listeners]) listener();
  }

  // ---------------------------------------------------------------- 生命周期

  /**
   * 建立事件订阅；第一次订阅就绪后加载初始数据。可重复调用（StrictMode 的卸载再挂载），数据只加载一次。
   * 每次 start 是新的一代：上一代的订阅晚于 stop 才就绪时直接撤销，不会和这一代的订阅叠成两份。
   */
  start(): void {
    if (this.started) return;
    this.started = true;
    this.disposed = false;
    const gen = ++this.subscriptionGen;
    const subscriptions = [
      tasksIpc.onCoreEvent((e) => this.onCoreEvent(e)),
      accountsIpc.onDeviceCode((code) => this.onDeviceCode(code)),
      accountsIpc.onAccountChanged((e) => this.onAccountChanged(e)),
      launchIpc.onLaunchPhase((e) => this.onLaunchPhase(e)),
      launchIpc.onGameLog((e) => this.onGameLog(e)),
      launchIpc.onGameExit((e) => this.onGameExit(e)),
      launchIpc.onWorldBackup((e) => this.onWorldBackup(e)),
      pluginsIpc.onPluginEvent((e) => this.onPluginEvent(e)),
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
      this.recoverRunningGame(),
    ]);
  }

  /** 找回此刻已经在运行的游戏；失败与首查的切片一样发通知，不往外抛。 */
  private async recoverRunningGame(): Promise<void> {
    await this.adoptRunningGame().catch((error: unknown) => this.report(ACTION_ERROR.recoverGame, error));
  }

  /**
   * 会话只在内存里，开机与渲染进程重载后都是空的：问后端此刻有哪些已经跑起来的游戏（关闭前启动、这次打开后接回的，
   * 或这个后端进程自己启动的），逐局建运行态会话，会话 id 用后端给的。表里已有这个会话 id 的、玩家在这期间点了
   * 同一实例的启动（已有活动会话）的、查询途中已经退出的，都跳过。
   */
  private async adoptRunningGame(): Promise<void> {
    const exitsBefore = this.exitSeq;
    const { games, broken_records: broken } = await launchIpc.runningGame();
    for (const record of broken) this.announceBrokenRecord(record);
    // 账户类型不合契约是发布缺陷：先全部换算一遍，抛出时一局都不建，不留下只建了一半的列表
    const found = games.map((game) => ({ game, account: { uuid: game.account.uuid, name: game.account.name, kind: accountKindFromDto(game.account.account_type) } }));
    for (const { game, account } of found) {
      // 查询在路上时这一局已经退出：退出事件到的时候还没有会话，只做了失效与崩溃通知；再建运行态就会一直卡在运行中
      const exited = this.lastExitSeq.get(game.version_id);
      if (exited !== undefined && exited > exitsBefore) continue;
      if (sessionById(this.raw, game.session_id) !== null || activeSession(this.raw, game.version_id) !== null) continue;
      const session = reattachedSession(game.version_id, game.session_id, account, { startedAt: game.started_at, runningSince: game.running_since }, Date.now());
      this.set((raw) => ({ sessions: withSession(raw.sessions, session) }));
      if (game.reattached) this.pushToast("info", TOAST_COPY.gameReattached(game.version_id));
      this.background(ACTION_ERROR.backfillSessionLog, this.backfillReattachedLogs(game.version_id, game.session_id, game.started_at));
    }
  }

  /**
   * 日志面板与状态岛只看会话里的日志，找回的会话是空的：读这一局的会话日志，把尾部垫在前面。
   * 读回来时这一局已从列表里拿掉就不写；读到的不是这一局的日志（开始时刻对不上）也不垫，免得把上一局的输出当成这一局的。
   */
  private async backfillReattachedLogs(instanceId: string, taskId: string, startedAt: number): Promise<void> {
    const log = await lastLaunchLog(instanceId);
    if (log === null) return;
    if (log.started_at !== startedAt) {
      console.warn(`「${instanceId}」最近一次的会话日志不是接回的这一局，不垫进日志面板`, { log: log.started_at, game: startedAt });
      return;
    }
    const lines = log.lines.slice(-SESSION_LOG_LIMIT).map(logLineFromDto);
    this.updateSession(taskId, (s) => backfillSessionLogs(s, taskId, lines));
  }

  /** 按会话 id 改那一条；查不到、或改完与原来是同一个对象时不动。 */
  private updateSession(taskId: string, change: (s: SessionState) => SessionState): void {
    const cur = sessionById(this.raw, taskId);
    if (cur === null) return;
    const next = change(cur);
    if (next !== cur) this.set((raw) => ({ sessions: raw.sessions.map((s) => (s === cur ? next : s)) }));
  }

  /** 按会话 id 拿掉那一条；查不到时不动。 */
  private removeSession(taskId: string): void {
    if (sessionById(this.raw, taskId) === null) return;
    this.set((raw) => ({ sessions: raw.sessions.filter((s) => s.taskId !== taskId) }));
  }

  /** 上次关闭前在跑的一局记录读不出来：这一局的时长与诊断补不上了。原文与两个路径交给「复制错误信息」。 */
  private announceBrokenRecord(broken: launchIpc.BrokenRecordDto): void {
    console.warn(broken.message, broken);
    const raw = [broken.message, broken.path, ...(broken.moved_to === null ? [] : [broken.moved_to])].join("\n");
    const copy = TOAST_COPY.brokenGameRecord(broken.path, broken.moved_to);
    this.pushToast("warning", copy.title, copy.body, { label: TOAST_COPY.copyErrorAction, run: () => navigator.clipboard.writeText(raw), errorTitle: TOAST_COPY.copyFailed });
  }

  private setStatus(slice: Slice, status: SliceStatus): void {
    this.set((raw) => ({ status: { ...raw.status, [slice]: status } }));
  }

  /** 加载一个切片；失败记进该切片的状态（页面原位呈现）并发一条通知，不往外抛。 */
  private async loadSlice(slice: Slice): Promise<void> {
    this.setStatus(slice, { kind: "loading" });
    const loaders: Record<Slice, () => Promise<void>> = {
      settings: () => this.fetchSettings(),
      accounts: () => this.fetchAccounts(),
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
  private async fetchSettings(): Promise<void> {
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
   * 读账户列表与当前账户。两条命令各自进后端的账户库锁，中间夹着另一路的增删时，读出的当前账户可能不在读出的列表里
   * （activeAccount 据此抛错，账户页与标题栏渲染失败）：对不上就重读，连着几次都对不上才报错。几处会同时发起读取
   * （启动加载、账户动作落定），先发出的那次可能后回来，所以与实例重扫一样只采纳比已采纳的那次更晚发出的结果。
   */
  private async fetchAccounts(): Promise<void> {
    const seq = ++this.accountsIssued;
    for (let attempt = 1; ; attempt += 1) {
      const [list, current] = await Promise.all([accountsIpc.listAccounts(), accountsIpc.currentAccount()]);
      if (current === null || list.some((a) => a.uuid === current.uuid)) {
        if (seq > this.accountsApplied) {
          this.accountsApplied = seq;
          this.set({ accounts: list.map(accountFromDto), currentAccountId: current === null ? null : current.uuid });
        }
        return;
      }
      if (attempt === ACCOUNT_READ_ATTEMPTS) throw new Error(`当前账户 ${current.uuid} 不在账户列表里，连读 ${ACCOUNT_READ_ATTEMPTS} 次都对不上`);
    }
  }

  /**
   * 重扫实例列表。几处会同时发起重扫（窗口获得焦点、游戏退出、任务落地、删除与改名），先发出的那次可能后回来：
   * 它读的是更早的盘面，照单采纳会让刚删掉的实例回到列表、刚改名的实例变回旧名。所以只采纳比已采纳的那次更晚发出的结果；
   * 晚到的旧结果丢掉，但 extra（撤占位项）照样套在已采纳的那份更新的列表上。被拒的结果同样参与排序（见 adoptScanRefusal）。
   */
  private async fetchInstances(extra?: (raw: RawState) => Partial<RawState>): Promise<void> {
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
  private async fetchPins(): Promise<void> {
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
  private async writePins(pins: string[]): Promise<void> {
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
    const loaded = journal.tasks.map((record) => journalTask(taskFromRecord(record)));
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
    if (changed) this.scheduleJournal();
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
  private report(title: string, error: unknown): void {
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
    const current = this.currentGameDir();
    const moving = this.movingInstances();
    const failed = this.raw.tasks.filter((t) => batchRetryable(t, current, moving)).length;
    const copy = TOAST_COPY.networkRestored(failed);
    const action: ToastAction | undefined =
      failed === 0 ? undefined : { label: TOAST_COPY.retryAllAction, run: () => void this.actions.retryFailedTasks(), errorTitle: ACTION_ERROR.install };
    this.pushToast("info", copy.title, "body" in copy ? copy.body : undefined, action);
  }

  private background(title: string, work: Promise<unknown>): void {
    work.catch((error: unknown) => this.report(title, error));
  }

  private pushToast(tone: ToastTone, title: string, body?: string, action?: ToastAction): string {
    const input = { tone, title, ...(body === undefined ? {} : { body }), ...(action === undefined ? {} : { action }) };
    const { state, id } = pushToast(this.raw.toasts, input, Date.now());
    this.set({ toasts: state });
    return id;
  }

  private scheduleToastExpiry(): void {
    if (this.toastTimer !== null) clearTimeout(this.toastTimer);
    this.toastTimer = null;
    const deadline = nextToastDeadline(this.raw.toasts);
    if (deadline === null) return;
    this.toastTimer = setTimeout(() => {
      this.toastTimer = null;
      this.set({ toasts: expireToasts(this.raw.toasts, Date.now()) });
    }, Math.max(0, deadline - Date.now()));
  }

  // ---------------------------------------------------------------- 查询辅助

  private instance(id: string): InstanceSummary {
    const found = this.getState().instances.find((i) => i.id === id);
    if (found === undefined) throw new Error(`实例 ${id} 不存在`);
    return found;
  }

  private instanceIds(): string[] {
    return this.getState().instances.map((i) => i.id);
  }

  /**
   * 实例的名字是否落在启动时交给 Java 的路径上：改名、复制出来的名字据此拦不拦 Java 读不了的字符。
   * 列表里还没有它（失败的新建留下的半成品、没重扫到）时这里不拦，由后端照盘上的布局判。
   */
  private nameOnJavaPath(id: string): boolean {
    const found = this.getState().instances.find((i) => i.id === id);
    return found !== undefined && found.nameOnJavaPath;
  }

  /** 正在移到别的游戏目录的实例（见 movingKeys），按派生后的实例列表取：排着的移动任务也算。 */
  private movingInstances(): Set<string> {
    return movingKeys(this.getState().instances);
  }

  private currentAccount(): Account | null {
    const id = this.raw.currentAccountId;
    if (id === null) return null;
    const account = this.raw.accounts.find((a) => a.uuid === id);
    if (account === undefined) throw new Error(`当前账户 ${id} 不在账户列表里`);
    return account;
  }

  private sessionActiveFor(instanceId: string): boolean {
    return activeSession(this.raw, instanceId) !== null;
  }

  /**
   * 实例里的 Mod 变了：该实例的列表、历史、可更新项与安装计划失效。发现页的落位矩阵按「装没装、装的哪一版」判定可装与否，
   * 它的 key 按工程而不是按实例划分，装上的前置也会改变别的工程的判定，所以整个 match 前缀一起失效。
   * 「已安装到 n 个实例」一次读全部实例的已装来源，同样整个前缀失效。自动内存按启用的 Mod 估算，内存建议跟着失效。
   * 整合包状态里记着整合包带来的 Mod 有没有被单独改过（Mod 页据此标注），也要重读。
   * 不隔离的实例共用同一个 mods 目录，别的不隔离实例的这几份同样过时。换游戏目录之后才落地的任务，实例不在当前列表里，
   * 只失效它自己的。
   */
  private modsChanged(instanceId: string): void {
    const listed = this.getState().instances.some((i) => i.id === instanceId);
    for (const id of listed ? this.sharingPackFolders(instanceId) : [instanceId]) {
      for (const prefix of ["mods", "history", "mod-updates", "plan", "memory-advice", MODPACK_SYNC_STATUS_RESOURCE, SIGNED_STATUS_RESOURCE]) invalidateResources(`${prefix}:${id}`);
    }
    invalidateResources("match");
    invalidateResources("installed-sources");
  }

  /**
   * 实例的资源包或光影变了：资源与存档列表失效。不隔离的实例共用同一个工作目录（同一份 options.txt、同一个资源包文件夹），
   * 别的不隔离实例的列表也跟着变。
   */
  private packsChanged(instanceId: string): void {
    for (const id of this.sharingPackFolders(instanceId)) invalidateResources(`content:${id}`);
  }

  /**
   * 资源包或光影文件夹里的文件变了（装、更新、移除、添加）：资源与存档列表失效，平台来源与可更新项也要重查。启停与排序
   * 只改设置，不走这里：重查要算全部包的哈希、问平台。
   */
  private packFilesChanged(instanceId: string): void {
    this.packsChanged(instanceId);
    for (const id of this.sharingPackFolders(instanceId)) invalidateResources(`pack-updates:${id}`);
  }

  /** 与 instanceId 共用资源包与光影文件夹的实例，含它自己：不隔离的实例共用同一个工作目录。 */
  private sharingPackFolders(instanceId: string): string[] {
    if (this.instance(instanceId).isolated !== false) return [instanceId];
    return [instanceId, ...this.getState().instances.filter((other) => other.id !== instanceId && other.isolated === false).map((other) => other.id)];
  }

  /**
   * 实例升级过、升级被退回或回滚过：游戏版本、加载器、Mod 与历史都可能变了。Mod 一族照 modsChanged 失效，资源与存档列表、
   * 资源包与光影的可更新项（按游戏版本挑）、升级记录与升级预检也一并失效。就地升级开工前给每个存档写了一份手动备份，无论升级
   * 成败都已在盘上，存档备份列表同样失效。升到按全局档位不再隔离的版本时后端把实例的隔离设为开启，实例设置跟着重读。
   */
  private upgradeChanged(instanceId: string): void {
    this.modsChanged(instanceId);
    for (const prefix of ["content", "pack-updates", "settings", UPGRADE_RECORD_RESOURCE, UPGRADE_PREVIEW_RESOURCE]) invalidateResources(`${prefix}:${instanceId}`);
    invalidateResources(WORLD_BACKUPS_RESOURCE);
  }

  /** 改名已照成功落地，只差存档备份没挪过来：原因留在控制台，提示备份还在哪里，给出打开那个文件夹。 */
  private backupsLagged(name: string, err: IpcError): void {
    const path = strandedBackups(err);
    console.warn(err.message, err.detail);
    const copy = TOAST_COPY.backupsNotMoved(name, path);
    this.pushToast("warning", copy.title, copy.body, { label: TOAST_COPY.openFolderAction, run: () => this.actions.revealPath(path), errorTitle: ACTION_ERROR.openFolder });
  }

  /** 改名、删除已照成功落地，只差游玩记录：原因留在控制台，提示玩家记录之后会补上。 */
  private playRecordsLagged(name: string, err: IpcError): void {
    console.warn(err.message, err.detail);
    const copy = TOAST_COPY.playRecordsLagging(name);
    this.pushToast("warning", copy.title, copy.body);
  }

  /**
   * 存档在游戏里显示的名字（level.dat 里的名字）。与实例页、发现页的存档列表读同一份实例内容，多数时候已在缓存里。
   * level.dat 读不出名字时界面一向写文件夹名；列表里已没有这个存档时也写文件夹名，存档不在由安装本身报出。
   */
  private async worldDisplayName(instanceId: string, dir: string): Promise<string> {
    const content = await resources.read(`content:${instanceId}`, () => instancesIpc.listInstanceContent(instanceId));
    const found = content.worlds.find((w) => w.dir_name === dir);
    return found === undefined || found.name === null ? dir : found.name;
  }

  /** Mod 文件操作的锁：运行中（含加载中）JVM 占着文件，安装中任务在写目录。界面已禁用入口，这里是第二道防线。 */
  private assertModsEditable(instanceId: string): void {
    if (this.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.modsInUse(instanceId));
    if (this.instance(instanceId).status === "installing") throw new Error(STATE_ERROR_COPY.completingFiles(instanceId));
  }

  // ---------------------------------------------------------------- 事件

  private onCoreEvent(event: CoreEvent): void {
    // 不带 task_id 的事件属于启动会话或非任务命令（离线用户名告警）；启动的进度走 launch-phase，日志走 game-log
    if (event.task_id === null) return;
    // 换源只出现在启动器自更新的下载里，状态归更新状态机管（state/updater）；它不是任务，也不能当阶段事件去重扫基底
    if (event.kind === "source") return;
    // 基底的占用随阶段事件重扫（见 rescanHoldingBases），步骤事件不再多扫一遍
    if (event.kind === "phase") {
      const attemptId = event.task_id;
      const index = event.index;
      const plan = installPhasesFromDto(event.plan);
      this.set((raw) => ({ tasks: applyTaskPhase(raw.tasks, attemptId, plan, index) }));
      if (index === 0) this.rescanMovingBases(attemptId);
      return;
    }
    if (event.kind === "download") {
      const attemptId = event.task_id;
      const snapshot: DownloadSnapshot = { batch: event.batch, total: event.total, finished: event.finished, bytes: event.bytes, totalBytes: event.total_bytes, transferred: event.transferred, speed: event.speed };
      const cursor = this.composites.get(attemptId);
      if (cursor === undefined) {
        this.set((raw) => ({ tasks: applyTaskDownload(raw.tasks, attemptId, snapshot) }));
        return;
      }
      // 组合任务的每一项都带着序号调用，后端把它标在每条事件上；缺了说明约定破了，按快照去猜正是要消灭的误判
      if (event.step === undefined) throw new Error(`组合任务 ${attemptId} 收到了不带项序号的进度`);
      const next = applyCompositeDownload(this.raw.tasks, attemptId, cursor, event.step, snapshot);
      if (next === null) return;
      this.composites.set(attemptId, next.cursor);
      this.set({ tasks: next.tasks });
      return;
    }
    if (event.kind === "warning") {
      const task = taskByAttempt(this.raw.tasks, event.task_id);
      console.warn(`任务 ${task === undefined ? event.task_id : task.title} 的提醒：${event.message}`);
      return;
    }
    this.rescanHoldingBases(event.task_id);
  }

  /**
   * 任务占着基底的话，基底的改名、补全、删除、移动与启动要按「被使用」禁用，而占用只有后端知道，列表是开工前扫的。补全与导入
   * 的进度阶段都推在占住基底之后（导入下载整合包那几条在占住之前，所以每个阶段都重扫，不止第一个），结束时
   * rescanHeld 再读一遍放开。阶段一个任务只有几条，下载进度不走这里。
   */
  private rescanHoldingBases(attemptId: string): void {
    const task = taskByAttempt(this.raw.tasks, attemptId);
    if (task === undefined || !BASE_HOLDING_COMMANDS.has(task.spec.command)) return;
    this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
  }

  /**
   * 移动同样占着基底，但只推步骤与下载、没有阶段事件：后端占住基底之后才报第一步，第一步一到重扫一次。整合包的更新、回滚
   * 与收尾也是这样。
   */
  private rescanMovingBases(attemptId: string): void {
    const task = taskByAttempt(this.raw.tasks, attemptId);
    if (task === undefined || (task.spec.command !== MOVE_TASK_COMMAND && !MODPACK_SYNC_COMMANDS.has(task.spec.command))) return;
    this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
  }

  private onDeviceCode(code: accountsIpc.DeviceCode): void {
    const login = this.raw.login;
    if (login === null || login.kind !== "microsoft") return;
    if (login.device.status !== "requesting" && login.device.status !== "waiting") return;
    this.clearDeviceTimer();
    const device: DeviceLogin = {
      status: "waiting",
      userCode: code.user_code,
      verificationUri: code.verification_uri,
      expiresAt: Date.now() + code.expires_in * 1000,
      intervalSec: code.interval,
    };
    this.set({ login: { ...login, device } });
  }

  /**
   * 后端在后台改写了账户记录（提前续期、启动前的验证、外置角色档案的后台同步）：重读账户列表，名字、状态与验证时刻跟着换；
   * 档案里的皮肤可能也换了，这个账户的皮肤重取。不知道是哪个账户（后端的通知积压挤掉了几条）时所有账户的皮肤都重取。
   * 界面自己发起的刷新与登录做完就重读，后端不为它们推这个事件。
   */
  private onAccountChanged(event: accountsIpc.AccountChangedEvent): void {
    invalidateResources(event.uuid === null ? "skin" : `skin:${event.uuid}`);
    this.background(ACTION_ERROR.refreshAccounts, this.fetchAccounts());
  }

  private onLaunchPhase(event: launchIpc.LaunchPhaseEvent): void {
    const taskId = event.task_id;
    const s = sessionById(this.raw, taskId);
    if (s === null) return;
    const download = event.download === undefined ? null : sessionDownloadFromDto(event.download);
    this.updateSession(taskId, (cur) => applyPhase(cur, { taskId, phase: event.phase, stageIndex: event.stage_index, download }, Date.now()));
    // 第一条阶段事件推出来时后端已占住实例与基底，一局游戏可能开几个小时，不重扫的话基底这段时间一直按空闲显示。
    // 下载进度也走这个事件，所以一次启动只扫一回；结束时退出事件与备份事件各自重扫，启动被拒时 startLaunch 重扫。
    if (!this.launchScanned.has(taskId)) {
      this.launchScanned.add(taskId);
      this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
      // 这时后端也已建好这一局的日志、把上一局归了档：日志页的对局列表要重读才有这一局
      invalidateResources(`log:${s.instanceId}`);
    }
  }

  /** 按会话 id 落进那一局；查不到（已收起、或不是这个渲染进程知道的局）的原样丢弃。 */
  private onGameLog(event: launchIpc.GameLogEvent): void {
    if (sessionById(this.raw, event.session_id) === null) return;
    const lines = event.lines.map(logLineFromDto);
    this.updateSession(event.session_id, (s) => appendSessionLogs(s, event.version_id, lines));
  }

  private onGameExit(event: launchIpc.GameExitEvent): void {
    const id = event.version_id;
    this.exitSeq += 1;
    this.lastExitSeq.set(id, this.exitSeq);
    const s = sessionById(this.raw, event.session_id);
    let crashedSession = false;
    if (s !== null && isSessionActive(s)) {
      const next = sessionExited(s, { versionId: id, crashed: event.crashed, killed: event.killed }, Date.now());
      this.set((raw) => ({ sessions: raw.sessions.map((cur) => (cur === s ? next : cur)) }));
      crashedSession = next.phase === "crashed";
    }
    // 游玩时长、上次游玩与崩溃报告在推送前已由后端写好。这一局可能新建了存档，游玩统计也多了一段：
    // 没人订阅的缓存条目随之丢弃，之后重新挂载的页面会重取，不靠页面自己观察签名变化
    invalidateResources(`log:${id}`);
    // 游戏退出时还按内存里的状态写回了资源包与光影设置。不隔离时设置与存档都在共用的工作目录里，别的不隔离实例的列表
    // 也要重读：资源页照旧列表整份写回启用列表，会盖掉这一局在游戏里改的。接回的局可能来自别的游戏目录、不在实例列表里
    const listed = this.getState().instances.some((i) => i.id === id);
    if (listed) this.packsChanged(id);
    else invalidateResources(`content:${id}`);
    // 玩家常常在资源管理器里往 mods 目录放了文件就直接启动：诊断页要拿日志点名的 Mod 对列表，旧列表里没有它，
    // 开关与「停用」就都出不来。自动内存按启用的 Mod 估算，手动放进 mods 目录的文件同样改了它；建议里的空闲内存
    // 也随游戏退出变了。不隔离的实例共用同一个 mods 目录，别的不隔离实例的这两份一并重读
    for (const affected of listed ? this.sharingPackFolders(id) : [id]) {
      invalidateResources(`mods:${affected}`);
      invalidateResources(`memory-advice:${affected}`);
    }
    invalidateResources("play-stats");
    // 启动时缺 Java，后端也会自己下载运行时
    invalidateResources("java");
    this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
    if (crashedSession || (event.crashed && !event.killed)) this.background(ACTION_ERROR.loadCrash, this.announceCrash(id));
  }

  /**
   * 游戏退出后的自动备份做完了：备份列表与实例的活动（后端在备份期间记着 backing_up）都要重读。
   * 有存档没备份成时发一条 error 通知，正文是第一个失败存档的原文，「复制错误原文」带上全部失败与结构化详情。
   */
  private onWorldBackup(event: launchIpc.WorldBackupEvent): void {
    invalidateResources(WORLD_BACKUPS_RESOURCE);
    this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
    const first = event.failed[0];
    if (first === undefined) return;
    for (const failure of event.failed) console.error(`「${event.instance_id}」的存档 ${failure.world} 自动备份没有完成`, failure.error);
    const raw = event.failed
      .map((f) => `${STATE_ERROR_COPY.autoBackupRaw(f.world, f.error.message)}${f.error.detail === undefined ? "" : `\n${JSON.stringify(f.error.detail)}`}`)
      .join("\n");
    const copy = TOAST_COPY.autoBackupFailed(event.instance_id, errorRecordText(first.error));
    this.pushToast("error", copy.title, copy.body, { label: TOAST_COPY.copyErrorAction, run: () => navigator.clipboard.writeText(raw), errorTitle: TOAST_COPY.copyFailed });
  }

  /** 读崩溃报告的主线索，写进这个实例那条崩溃的会话并发崩溃通知。读不出时会话标为 unavailable，错误照常抛出。 */
  private async announceCrash(instanceId: string): Promise<void> {
    invalidateResources(`crash:${instanceId}`);
    // 读报告期间落盘的改名：这时通知还不存在，migrateRenamed 迁不到它，发的时候按当下的名字来
    const mark = this.renames.length;
    const current = () => this.renamedSince(instanceId, mark);
    const toCrashPage = (): ToastAction => ({ label: TOAST_COPY.viewCrashAction, to: { page: "instance", id: current(), tab: "crash" } });
    const setClue = (crash: SessionCrash) => {
      const s = sessionOf(this.raw, current());
      if (s !== null) this.updateSession(s.taskId, (cur) => sessionCrashClue(cur, current(), crash));
    };
    const report = await resources.read(`crash:${instanceId}`, () => lastCrash(instanceId)).catch((error: unknown) => {
      setClue({ status: "unavailable" });
      this.pushToast("error", TOAST_COPY.crashed(current()), undefined, toCrashPage());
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
    this.pushToast("error", TOAST_COPY.crashed(current()), body, toCrashPage());
  }

  /**
   * 插件系统推来的事件，限流与第三方文字过滤已由后端做完。通知的标题只用落樱自己的文字，正文是插件给的：
   * 过滤判为引导输入登录代码的不显示原文、换成警告；提到运行命令的原文照显示，警告放在原文前面，
   * 通知正文只显示前几行，长原文挤不掉警告。宿主停用插件转成 warning 通知，插件状态随之重读。
   */
  private onPluginEvent(event: pluginsIpc.PluginEventDto): void {
    switch (event.kind) {
      case "notify": {
        const title = PLUGIN_COPY.notifyTitle(event.plugin_name);
        if (event.screened === "device_code") this.pushToast("warning", title, PLUGIN_COPY.screenedDeviceCodeNotice);
        else if (event.screened === "run_command") this.pushToast("warning", title, PLUGIN_COPY.screenedRunCommandNotice(event.text));
        else this.pushToast(event.tone, title, event.text);
        return;
      }
      case "disabled":
        this.pushToast("warning", PLUGIN_COPY.disabled[event.reason](event.plugin_name));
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
  private scheduleLingers(): void {
    const stopped = new Map(this.raw.sessions.filter((s) => s.phase === "stopped").map((s) => [s.taskId, s]));
    for (const [taskId, timer] of this.lingerTimers) {
      if (stopped.has(taskId)) continue;
      clearTimeout(timer);
      this.lingerTimers.delete(taskId);
    }
    for (const [taskId, s] of stopped) {
      if (this.lingerTimers.has(taskId)) continue;
      const timer = setTimeout(() => {
        this.lingerTimers.delete(taskId);
        const cur = sessionById(this.raw, taskId);
        if (cur !== null && cur.phase === "stopped") this.removeSession(taskId);
      }, Math.max(0, s.phaseSince + STOPPED_LINGER_MS - Date.now()));
      this.lingerTimers.set(taskId, timer);
    }
  }

  private waitSessionEnd(taskId: string): Promise<void> {
    return waitUntil(
      this.subscribe,
      () => {
        const s = sessionById(this.raw, taskId);
        return s === null || !isSessionActive(s);
      },
      STOP_TIMEOUT_MS,
      () => new Error(STATE_ERROR_COPY.stopTimeout(STOP_TIMEOUT_MS / 1000)),
    );
  }

  // ---------------------------------------------------------------- 下载任务

  /** origin 是跟着别的任务排进来的后续任务继承的游戏目录；不给就记此刻的当前目录。 */
  private enqueue(draft: Omit<TaskDraft, "id" | "gameDir">, meta: TaskMeta | null, subject: string, origin?: string | null): Task | null {
    const duplicate = findDuplicate(this.raw.tasks, draft.spec);
    if (duplicate !== undefined) {
      this.pushToast("info", TASK_TOAST.duplicate(subject).title);
      return null;
    }
    if (!TASK_COMMANDS.has(draft.spec.command)) throw new Error(`不是可排队的命令：${draft.spec.command}`);
    // 记下这一刻的游戏目录：重试前与当前的比对，命令也带上它供后端核对。不知道当前目录就排不出能重试的任务
    const gameDir = origin === undefined ? this.currentGameDir() : origin;
    if (gameDir === null && !GAME_DIR_FREE_COMMANDS.has(draft.spec.command)) throw new Error(`还没读到当前的游戏目录，不能排「${subject}」`);
    const task = newTask({ ...draft, id: freshId("task"), gameDir }, Date.now());
    this.set((raw) => ({
      tasks: [...raw.tasks, task],
      taskMeta: meta === null ? raw.taskMeta : { ...raw.taskMeta, [task.id]: meta },
    }));
    this.tasksChanged();
    return task;
  }

  /**
   * 整合包的更新、回滚、收尾与改用配置：同一实例同时只排一个，去重键不分这四条命令，撞上时提示的是已在队列里的那一个，
   * 不是这次想排的。
   */
  private enqueueModpackSync(
    draft: Omit<TaskDraft, "id" | "gameDir">,
    op: ModpackSyncOp,
    launchAfter?: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean },
  ): Task | null {
    const instanceId = draft.instanceId;
    if (instanceId === null) throw new Error(`整合包任务 ${draft.spec.command} 没有挂在实例上`);
    const existing = findDuplicate(this.raw.tasks, draft.spec);
    return this.enqueue(
      draft,
      { type: "modpack_update", instanceId, op, ...(launchAfter === undefined ? {} : { launchAfter }) },
      existing === undefined ? draft.title : existing.title,
    );
  }

  /**
   * 入队一次复制，返回任务 id；同样的复制已在队里时返回那一个（fresh 为 false，入队已提示过重复）。新名字先按命名规则校验：
   * 界面已校验过，这里是第二道防线，后端开工前照样再校验。
   */
  private enqueueClone(id: string, newName: string): { id: string; fresh: boolean } {
    const nameError = instanceNameError(newName, this.instanceIds(), null, this.nameOnJavaPath(id));
    if (nameError !== null) throw new Error(nameError);
    const title = TASK_TEXT.cloneTitle(id);
    const spec = { command: CLONE_TASK_COMMAND, args: { id, newName } };
    const task = this.enqueue({ kind: "instance_clone", title, detail: TASK_TEXT.cloneDetail(newName), instanceId: id, spec }, { type: "clone", instanceId: id, newName }, title);
    if (task !== null) return { id: task.id, fresh: true };
    const existing = findDuplicate(this.raw.tasks, spec);
    if (existing === undefined) throw new Error(`${title}没有入队，队列里也没有同样的任务`);
    return { id: existing.id, fresh: false };
  }

  /**
   * 取消一个实例上的全部活动任务，等它们都落了结局再返回（删除实例前用）。
   * 排队的先一次性标为取消，再取消运行中的：反过来的话，运行中的一结束就空出通道，同实例排队的下一个会被立即拉起。
   * 排队的取消不逐条发通知，删除完成的那条通知已经交代了结果；运行中的仍按命令返回 cancelled 的常规路径落态。
   */
  private async cancelInstanceTasks(instanceId: string): Promise<void> {
    const pending = this.raw.tasks.filter((t) => isActiveTask(t) && t.instanceId === instanceId);
    if (pending.length === 0) return;
    const now = Date.now();
    this.set((raw) => ({ tasks: trimHistory(this.cancelQueued(raw.tasks, pending.filter((t) => t.status === "queued"), now)) }));
    this.tasksChanged();
    const ids = new Set(pending.map((t) => t.id));
    await Promise.all(this.raw.tasks.filter((t) => ids.has(t.id) && isStartedTask(t)).map((t) => this.requestCancel(t)));
    await waitUntil(
      this.subscribe,
      () => !this.raw.tasks.some((t) => ids.has(t.id) && isActiveTask(t)),
      STOP_TIMEOUT_MS,
      () => new Error(STATE_ERROR_COPY.cancelTimeout(instanceId, pending.length)),
    );
  }

  /**
   * 把排着的任务标为取消。其中的复制还没开工，副本建不成，挂在副本名下排着的任务（在副本上升级）一并取消（见 strandedByClone）：
   * 复制一取消就不再挡着它们，留着的话调度会接着把它们拉起来，升级一个不存在、或者此间被别的实例占了这个名字的实例。
   */
  private cancelQueued(tasks: Task[], queued: readonly Task[], now: number): Task[] {
    const stranded = queued.flatMap((t) => (t.spec.command === CLONE_TASK_COMMAND ? strandedByClone(tasks, t) : []));
    return [...queued, ...stranded].reduce((acc, t) => markCancelled(acc, t.id, now), tasks);
  }

  /** 任务表变化后：防抖写日志、调度空出来的通道、撤下所报任务都已离开失败的失败通知。 */
  private tasksChanged(): void {
    this.scheduleJournal();
    this.pump();
    this.settleFailureToasts();
  }

  private scheduleJournal(): void {
    if (this.journalTimer !== null) clearTimeout(this.journalTimer);
    this.journalTimer = setTimeout(() => {
      this.journalTimer = null;
      this.background(ACTION_ERROR.saveJournal, this.saveJournal());
    }, TASK_JOURNAL_DEBOUNCE_MS);
  }

  private async saveJournal(): Promise<void> {
    if (this.journalState === "unread") return;
    // 序号与表在同一步取：序号大的那份一定是更新的表，防抖写入与关窗前的立即写入并发时后端据此丢掉晚到的旧表
    const seq = ++this.journalSeq;
    await tasksIpc.saveTaskJournal(seq, this.raw.tasks.map(taskToRecord));
  }

  private pump(): void {
    for (const task of tasksToStart(this.raw.tasks, sharedSavesKeys(this.raw.scanned))) {
      this.set((raw) => ({ tasks: markRunning(raw.tasks, task.id, Date.now()) }));
      const attempt = task.attempt;
      const attemptId = attemptTaskId(task);
      this.execute(task).then(
        (result) => {
          this.attemptSettled(task, attemptId);
          this.onTaskDone(task.id, attempt, result);
        },
        (error: unknown) => {
          this.attemptSettled(task, attemptId);
          this.onTaskFailed(task.id, attempt, error);
        },
      );
    }
  }

  /** 一次尝试落定，成败都走这里。 */
  private attemptSettled(task: Task, attemptId: string): void {
    this.cancelRequested.delete(attemptId);
    this.composites.delete(attemptId);
    if (MAY_DOWNLOAD_JAVA.has(task.spec.command)) invalidateResources("java");
  }

  /** 请后端取消运行中的这一次尝试，并记下请求：组合任务据此不再开始下一项。返回后端此刻是否在运行它。 */
  private requestCancel(task: Task): Promise<boolean> {
    const attemptId = attemptTaskId(task);
    this.cancelRequested.add(attemptId);
    return tasksIpc.cancelTask(attemptId);
  }

  /**
   * 逐项执行组合任务：每开始一项前查一次取消（见 cancelRequested），进度按各项的声明大小折成整体（见 CompositeProgress）。
   * 每一项拿到自己的序号（从 0 计），调后端命令时带上，它的进度事件据此归到这一项。
   * 游标留到这一次尝试落定才清：最后一项做完到任务落为完成之间晚到的进度也按组合任务的口径记账，不会把进度条拉回单项。
   */
  private async runSteps(attemptId: string, steps: readonly { size: number | null; run: (step: number) => Promise<unknown> }[]): Promise<void> {
    const start = compositeProgress(steps.map((step) => step.size));
    this.composites.set(attemptId, start);
    this.set((raw) => ({ tasks: startComposite(raw.tasks, attemptId, start) }));
    for (const [index, step] of steps.entries()) {
      if (this.cancelRequested.has(attemptId)) throw new IpcError(CANCELLED_ERROR_CODE, "已取消");
      await step.run(index);
      const cursor = this.composites.get(attemptId);
      if (cursor === undefined) throw new Error(`组合任务 ${attemptId} 的进度游标不见了`);
      const next = completeCompositeStep(this.raw.tasks, attemptId, cursor);
      this.composites.set(attemptId, next.cursor);
      this.set({ tasks: next.tasks });
    }
  }

  private async execute(task: Task): Promise<unknown> {
    const taskId = attemptTaskId(task);
    const { command, args } = task.spec;
    if (!TASK_COMMANDS.has(command)) throw new Error(`任务日志里有不可重放的命令：${command}`);
    const gameDir = commandGameDir(task);
    // 组合任务逐个调后端命令，复用同一个 taskId
    if (command === "install_mods") {
      const versionId = strArg(args, "versionId", command);
      const skipped: modsIpc.SkipNoteDto[] = [];
      const items = modItems(args);
      const kept = new Set<string>();
      const dir = requiredGameDir(gameDir, command);
      try {
        await this.runSteps(
          taskId,
          items.map((item) => ({
            size: item.fileSize,
            run: async (step) => {
              // 补装的一项只补要求方缺的前置：执行时它已不是计划里的版本（被更新或移除）就跳过，按 installMod 的口径会降级或装回来
              if (args.depRepair === true) {
                const outcome = await modsIpc.installMissingDependencies(taskId, dir, versionId, item.platform, item.projectId, item.modVersionId, step);
                skipped.push(...outcome.skipped);
                return;
              }
              // 装主项时后端已连同前置一起算过，认出实例里已有它：再装一次只会重新下载一遍再丢掉
              if (item.asDependency && kept.has(item.projectId)) return;
              const outcome = await installMod(taskId, dir, versionId, item.platform, item.projectId, item.modVersionId, step, item.asDependency);
              skipped.push(...outcome.skipped);
              for (const project of outcome.kept) kept.add(project);
            },
          })),
        );
      } catch (error) {
        // 开局 Mod 与补装前置都不经发现页那样逐项列出的计划：停在中途时已经装上的几项没有照办的前置要在这里说
        if (args.starter === true || args.depRepair === true) this.reportSkippedDeps(task.id, versionId, skipped);
        throw error;
      }
      const outcome: InstallsOutcome = { skipped, kept: items.filter((item) => item.asDependency && kept.has(item.projectId)).length };
      return outcome;
    }
    if (command === "update_mods") {
      const versionId = strArg(args, "versionId", command);
      const dir = requiredGameDir(gameDir, command);
      const items = task.attempt > 1 ? await this.pendingUpdates(versionId, dir, updateItems(args)) : updateItems(args);
      const updated: UpdateItem[] = [];
      const skipped: modsIpc.SkipNoteDto[] = [];
      try {
        await this.runSteps(
          taskId,
          items.map((item) => ({
            size: item.fileSize,
            run: async (step) => {
              const outcome = await modsIpc.updateMod(taskId, dir, versionId, item.fileName, item.modVersionId, step);
              // 已随前面某个 Mod 的更新换掉（更新 Iris 时换掉它指定版本的 Sodium），或已被移除
              if (outcome === null) return;
              updated.push(item);
              skipped.push(...outcome.skipped);
            },
          })),
        );
      } catch (error) {
        // 停在中途时前面几项已经换好：失败与取消的通知只说这次停了，它们没有照办的前置要在这里说
        this.reportSkippedDeps(task.id, versionId, skipped);
        throw error;
      }
      const outcome: UpdatesOutcome = { updated, skipped };
      return outcome;
    }
    // starterMods 只供前端在重启后恢复「就绪后接着装」，后端的新建与补全命令没有这个参数，不往下传
    const wire: Record<string, unknown> = { ...args, taskId, ...(gameDir === null ? {} : { gameDir }) };
    delete wire.starterMods;
    return invoke<unknown>(command, wire);
  }

  /** 此刻的当前游戏目录；设置还没读到时为 null。 */
  private currentGameDir(): string | null {
    return this.raw.settings === null ? null : this.raw.settings.gameDir;
  }

  /**
   * 重试「全部更新」时，上一次尝试里已经换过的不再更新。按工程重新对一遍：Mod 已被移除不再有更新的、装着的已不是入队时那一版的
   * 跳过，其余用它现在的文件名。换成了别的版本的也不再追到目标版本：那是随别的 Mod 的更新换上的，往上更新会超出那个 Mod 指定的版本。
   * 较早的记录没写入队时的版本，只跳过已经是目标版本的。
   * 带上任务发起时的目录：之后的各项更新由后端核对，这一步按名字查的话，排队期间切了目录就读到新目录里的同名实例，
   * 还会给它反查身份写卷宗；那边没有可更新的，组合任务就零项做完，原任务被误记为完成。
   */
  private async pendingUpdates(versionId: string, gameDir: string, items: UpdateItem[]): Promise<UpdateItem[]> {
    const { candidates } = await modsIpc.checkUpdates(versionId, gameDir);
    return items.flatMap((item) => {
      const current = candidates.find((c) => c.latest.platform === item.platform && c.latest.project_id === item.projectId);
      if (current === undefined || current.current_version_id === item.modVersionId) return [];
      if (item.fromVersionId !== null && current.current_version_id !== item.fromVersionId) return [];
      return [{ ...item, fileName: current.file_name }];
    });
  }

  /**
   * 更新不走确认计划，新版本要的必需前置没有照办时玩家没有别处可知：补一条通知，并把全文记进任务详情。
   * 通知正文最多三行、还会消失，全文要到下载任务页去看。几项撞上同一个前置时只说一次。
   */
  private reportSkippedDeps(taskId: string, instanceId: string, skipped: readonly modsIpc.SkipNoteDto[]): void {
    const notes = [...new Set(skipped.map(skipNoteText))];
    if (notes.length === 0) return;
    const copy = TASK_TOAST.updateDepsSkipped(instanceId, notes);
    this.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === taskId ? { ...t, detail: TASK_TEXT.updateDetailWithDeps(t.detail, copy.body) } : t)) }));
    this.scheduleJournal();
    this.pushToast("warning", copy.title, copy.body, { label: TASK_TOAST.viewAction, to: { page: "tasks" } });
  }

  private findTask(id: string): Task {
    const task = this.raw.tasks.find((t) => t.id === id);
    if (task === undefined) throw new Error(`没有任务 ${id}`);
    return task;
  }

  private metaOf(task: Task): TaskMeta | null {
    const meta = this.raw.taskMeta[task.id];
    return meta === undefined ? metaFromSpec(task) : meta;
  }

  /**
   * 重试时补上入队上下文：重启后恢复的任务没有它，而实例列表的占位项、结束时留占位到重扫落定、装好后自动固定都只认
   * taskMeta。不补的话，重试上次关闭时中断的新建或导入，安装期间实例不在列表里，任务行的「查看实例」也无处可去。
   */
  private restoredMeta(raw: RawState, task: Task): Partial<RawState> {
    if (raw.taskMeta[task.id] !== undefined) return {};
    const meta = metaFromSpec(task);
    return meta === null ? {} : { taskMeta: { ...raw.taskMeta, [task.id]: meta } };
  }

  private onTaskDone(id: string, attempt: number, result: unknown): void {
    const before = this.findTask(id);
    if (!isStartedTask(before) || before.attempt !== attempt) return;
    const repaired = before.spec.command === "repair_instance" ? before.instanceId : null;
    // 补全、整合包更新/回滚与升级成功没有占位项，也一样记进 landing：落地重扫回来之前实例照旧按安装中派生
    const synced = MODPACK_SYNC_COMMANDS.has(before.spec.command);
    const upgraded = before.spec.command === UPGRADE_TASK_COMMAND;
    const keep = this.keepsPlaceholder(before) || ((repaired !== null || synced || upgraded) && !this.discardLanding.has(id));
    const moved = before.spec.command === MOVE_TASK_COMMAND;
    // 移走的实例上还排着的任务开始了也做不成（见 strandedByMove）：与完成记在同一次更新里取消，下面的调度才不会先把它们拉起来
    const stranded = moved ? strandedByMove(this.raw.tasks, before) : [];
    this.set((raw) => {
      const now = Date.now();
      const settled = stranded.reduce((tasks, t) => markCancelled(tasks, t.id, now), markDone(raw.tasks, id, attempt, now));
      // 随之取消的与之前失败、取消的一起跟着实例记到目标目录，切过去就能重试（见 followMove）
      const done = trimHistory(moved ? followMove(settled, before) : settled);
      return { tasks: repaired === null ? done : dropSuperseded(done, repaired, before.gameDir), ...(keep ? { landing: [...raw.landing, id] } : {}) };
    });
    this.tasksChanged();
    this.rescanHeld(before.instanceId);
    if (this.discardLanding.has(id)) return;
    const mark = this.renames.length;
    const landed = this.landTask(before, result).then(() => this.reportMissingAssets(before, mark, result));
    this.background(
      ACTION_ERROR.landTask(before.title),
      landed.finally(() => {
        this.endLanding(id);
        // 排在完成通知与跟进提醒之后：先说移到了哪里，再说哪些任务因此取消；落地失败也照样说，任务已经取消了
        if (stranded.length > 0) this.reportStranded(before, stranded);
      }),
    );
  }

  /** 装游戏文件的任务成了、有少量资源文件先放过：完成通知之后补一条。只有这类任务的结果里有 missing_assets。 */
  private reportMissingAssets(task: Task, mark: number, result: unknown): void {
    if (typeof result !== "object" || result === null || !("missing_assets" in result)) return;
    if (typeof result.missing_assets !== "number") throw new Error(`任务 ${task.spec.command} 的 missing_assets 应为数字`);
    if (task.instanceId === null) throw new Error(`任务 ${task.id} 没有挂在实例上`);
    const copy = TASK_TOAST.assetsMissing(this.renamedSince(task.instanceId, mark), result.missing_assets);
    this.pushToast("info", copy.title, copy.body);
  }

  /** 移动完成时随之取消的排队任务：补一条通知列出它们，「查看」去下载任务的失败与取消。 */
  private reportStranded(move: Task, stranded: readonly Task[]): void {
    if (move.instanceId === null) throw new Error(`移动任务 ${move.id} 没有挂在实例上`);
    const copy = TASK_TOAST.moveQueueCancelled(move.instanceId, stranded.map((t) => t.title));
    this.pushToast("warning", copy.title, copy.body, { label: TASK_TOAST.viewAction, to: { page: "tasks", filter: "failed" } });
  }

  /**
   * 任务进行中的重扫把后端当时的占用记进了列表，派生时留着它。任务结束时后端已放开，有的任务落地时不重扫（更新 Mod、
   * 导出整合包），不重读的话改名、删除、补全一直按占用禁用到下一次重扫。落地也重扫的按序号采纳后一次，多扫一遍无妨。
   */
  private rescanHeld(instanceId: string | null): void {
    if (instanceId === null) return;
    const key = instanceId.toLowerCase();
    if (this.raw.scanned.some((i) => i.id.toLowerCase() === key && i.activity !== null)) this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
  }

  /** 新建与导入任务结束时它的占位项要留到落地重扫落定（见 RawState.landing）；用户正在删除它时不留。 */
  private keepsPlaceholder(task: Task): boolean {
    const meta = this.raw.taskMeta[task.id];
    return meta !== undefined && (meta.type === "create" || meta.type === "modpack") && !this.discardLanding.has(task.id);
  }

  private withoutLanding(raw: RawState, taskId: string): Partial<RawState> {
    return raw.landing.includes(taskId) ? { landing: raw.landing.filter((id) => id !== taskId) } : {};
  }

  /** 落地重扫没走到（之前的步骤失败）或重扫本身失败时，占位项也不再留着。 */
  private endLanding(taskId: string): void {
    if (this.raw.landing.includes(taskId)) this.set((raw) => this.withoutLanding(raw, taskId));
  }

  private onTaskFailed(id: string, attempt: number, error: unknown): void {
    const before = this.findTask(id);
    if (!isStartedTask(before) || before.attempt !== attempt) return;
    const keep = this.keepsPlaceholder(before);
    const landing = (raw: RawState): Partial<RawState> => (keep ? { landing: [...raw.landing, id] } : {});
    // 副本没建成，挂在新实例名上排着的任务（在副本上升级）开工也做不成（见 strandedByClone）：与失败、取消记在同一次更新里
    const stranded = before.spec.command === CLONE_TASK_COMMAND ? strandedByClone(this.raw.tasks, before) : [];
    const withStranded = (tasks: Task[], now: number): Task[] => stranded.reduce((acc, t) => markCancelled(acc, t.id, now), tasks);
    if (isCancelled(error)) {
      this.set((raw) => {
        const now = Date.now();
        return { tasks: trimHistory(withStranded(markCancelled(raw.tasks, id, now), now)), ...landing(raw) };
      });
      if (KEEPS_DOWNLOADS_COMMANDS.has(before.spec.command)) {
        const toast = TASK_TOAST.cancelledKeeping(before.title);
        this.pushToast("info", toast.title, toast.body);
      } else {
        this.pushToast("info", TASK_TOAST.cancelled(before.title).title);
      }
    } else {
      console.error(`任务失败：${before.title}`, error);
      this.net.reportFailure(error);
      const record = failureRecord(error);
      const now = Date.now();
      this.set((raw) => ({
        tasks: trimHistory(withStranded(markFailed(raw.tasks, id, attempt, record, now), now)),
        unseenFailures: [...raw.unseenFailures, attemptTaskId(before)],
        ...landing(raw),
      }));
      if (WORLD_TASK_COMMANDS.has(before.spec.command)) this.worldFailureToast(before, taskFailureReason(record));
      else this.failureToast(before, record);
    }
    this.tasksChanged();
    this.rescanHeld(before.instanceId);
    // 恢复没做完时原来的存档可能已经进了回收站；备份失败也可能清掉了半截的临时文件；导入、复制就位到一半时已放好的那几个留着。
    // 列表、存档与实例的活动都按盘上重读
    if (WORLD_TASK_COMMANDS.has(before.spec.command) && before.instanceId !== null) {
      invalidateResources(WORLD_BACKUPS_RESOURCE);
      invalidateResources(`content:${before.instanceId}`);
      const copyTarget = copyWorldsTarget(before);
      if (copyTarget !== null) invalidateResources(`content:${copyTarget}`);
      this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
    }
    // 新建与导入取消后后端删除实例，修复失败或取消后实例带着未完成标记，都要重扫。占位项与重扫结果在同一次
    // 更新里交接：盘上留了目录就由扫描项接替，没留就移除。固定列表一并重读：半成品目录在的时候后端认这个名字，
    // 配置里留着同名的旧固定时它就在读到的固定列表里；目录删掉之后不重读，下一次固定或排序把整份列表写回去，
    // 后端按找不到拒掉，那次操作整个落空
    if (INSTANCE_TASK_COMMANDS.has(before.spec.command)) {
      this.background(
        ACTION_ERROR.refreshInstances,
        Promise.all([this.fetchInstances((raw) => this.withoutLanding(raw, id)).finally(() => this.endLanding(id)), this.fetchPins()]),
      );
    }
    // 升级失败或取消时后端已按升级记录退回，版本、Mod 与历史可能都动过又回来了，按盘上重读
    if (before.spec.command === UPGRADE_TASK_COMMAND && before.instanceId !== null) this.upgradeChanged(before.instanceId);
    // 整合包导入删掉半成品、新建被取消删掉目录时，后端连同固定一起去掉了配置里对这个名字的当前选中与固定服务器记住的实例
    // （新建入队时就把它设成了当前实例）。手里的设置不重读，主页一直指着已删的名字；同一会话里再建同名实例后，选中它会因
    // 与旧值相同而跳过写入，后端记下的当前实例一直是空的
    if (before.spec.command === "install_modpack" || before.spec.command === "import_foreign_instance" || before.spec.command === SUBSCRIBE_SIGNED_COMMAND || (before.spec.command === "install_version" && isCancelled(error))) {
      this.background(BOOT_SLICE_ERROR.settings, this.fetchSettings());
      invalidateResources("servers");
    }
    // 整合包操作在替换文件途中停下会留下未完成的状态（卡上给出继续完成与回到中断前的版本），收尾也会写记录。停下之前已经
    // 换掉的文件不撤回，Mod 列表与资源、存档照盘上重读，不停在任务开始前（modsChanged 已含整合包状态）
    if (MODPACK_SYNC_COMMANDS.has(before.spec.command) && before.instanceId !== null) {
      this.modsChanged(before.instanceId);
      invalidateResources(`content:${before.instanceId}`);
      invalidateResources(`pack-updates:${before.instanceId}`);
      invalidateResources(modpackHistoryKey(before.instanceId));
    }
    // 组合任务停下之前做完的那几项已经落盘，Mod 列表与数目不能停在任务开始前
    if (COMPOSITE_TASKS.has(before.spec.command) && before.instanceId !== null) {
      this.modsChanged(before.instanceId);
      this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
    }
  }

  /** 备份、导出、恢复存档失败：各自一条，不并进下载失败的合并通知（它们不是下载）。 */
  private worldFailureToast(task: Task, reason: string): void {
    const copy = TASK_TOAST.worldFailed(task.title, reason);
    this.trackFailureToast(
      this.pushToast("error", copy.title, copy.body, { label: TASK_TOAST.retryAction, run: () => this.actions.retryTask(task.id), errorTitle: ACTION_ERROR.install }),
      [task.id],
    );
  }

  /**
   * 单个失败一条「下载失败」；10 s 内再有失败合并成一条「n 个下载失败」，操作改为查看失败筛选。
   * 导出与导入整合包不是下载：它们的失败各自单独一条，不并进也不开启下载失败的合并。
   */
  private failureToast(task: Task, error: TaskError): void {
    const reason = taskFailureReason(error);
    const now = Date.now();
    if (task.kind === "modpack_export") {
      const copy = TASK_TOAST.exportFailed(task.title, reason);
      this.trackFailureToast(
        this.pushToast("error", copy.title, copy.body, { label: TASK_TOAST.retryAction, run: () => this.actions.retryTask(task.id), errorTitle: ACTION_ERROR.exportModpack }),
        [task.id],
      );
      return;
    }
    if (task.kind === "instance_move" || task.kind === "instance_clone") {
      const copy = TASK_TOAST.moveFailed(task.title, reason);
      const errorTitle = task.kind === "instance_move" ? ACTION_ERROR.moveInstance : ACTION_ERROR.cloneInstance;
      this.trackFailureToast(this.pushToast("error", copy.title, copy.body, { label: TASK_TOAST.retryAction, run: () => this.actions.retryTask(task.id), errorTitle }), [task.id]);
      return;
    }
    // 整合包的就地更新同属 modpack 类别，但不是导入：启动前自动更新/回滚失败或含需要手动下载的文件时单独成条
    if (task.kind === "modpack" && MODPACK_SYNC_COMMANDS.has(task.spec.command)) {
      const meta = this.raw.taskMeta[task.id];
      if (meta?.type === "modpack_update" && meta.launchAfter !== undefined) {
        if (meta.op === "rollback") {
          const action: ToastAction = { label: PACK_GATE_COPY.rollbackFailed.viewDetail, to: { page: "tasks", filter: "failed" } };
          this.trackFailureToast(this.pushToast("error", PACK_GATE_COPY.rollbackFailed.title(meta.instanceId), reason, action), [task.id]);
          return;
        }
        const launchAfter = meta.launchAfter;
        const action: ToastAction =
          error.blocked_files !== undefined
            ? { label: PACK_GATE_COPY.updateFailed.viewDetail, to: { page: "tasks", filter: "failed" } }
            : instanceAction(meta.instanceId, (id) => ({
                label: PACK_GATE_COPY.updateFailed.launchCurrent,
                run: () => this.requestLaunch(id, launchAfter.quickPlay, launchAfter.sameAccountConfirmed, "local_only"),
                errorTitle: ACTION_ERROR.launch(id),
              }));
        this.trackFailureToast(this.pushToast("error", PACK_GATE_COPY.updateFailed.title(meta.instanceId), reason, action), [task.id]);
        return;
      }
      if (error.blocked_files !== undefined) {
        const single = TASK_TOAST.failed(task.title, reason);
        this.trackFailureToast(this.pushToast("error", single.title, single.body, this.failedTaskAction(task, error)), [task.id]);
        return;
      }
    }
    if (task.kind === "modpack" && !MODPACK_SYNC_COMMANDS.has(task.spec.command)) {
      const copy = TASK_TOAST.importFailed(strArg(task.spec.args, "name", task.spec.command), reason);
      this.trackFailureToast(this.pushToast("error", copy.title, copy.body, this.failedTaskAction(task, error)), [task.id]);
      return;
    }
    const batch = this.failureBatch;
    if (batch !== null && now - batch.startedAt <= FAILURE_TOAST_MERGE_MS) {
      this.failureToasts.delete(batch.toastId);
      this.set({ toasts: dismissToast(this.raw.toasts, batch.toastId) });
      const reasons = [...batch.reasons, reason];
      const taskIds = [...batch.taskIds, task.id];
      const merged = TASK_TOAST.failedMany(reasons.length, reasons);
      const toastId = this.pushToast("error", merged.title, merged.body, { label: TASK_TOAST.viewAction, to: { page: "tasks", filter: "failed" } });
      this.trackFailureToast(toastId, taskIds);
      this.failureBatch = { toastId, startedAt: batch.startedAt, reasons, taskIds };
      return;
    }
    const single = task.kind === "repair" || task.kind === "instance_upgrade" ? TASK_TOAST.repairFailed(task.title, reason) : TASK_TOAST.failed(task.title, reason);
    const toastId = this.pushToast("error", single.title, single.body, this.failedTaskAction(task, error));
    this.trackFailureToast(toastId, [task.id]);
    this.failureBatch = { toastId, startedAt: now, reasons: [reason], taskIds: [task.id] };
  }

  private trackFailureToast(toastId: string, taskIds: readonly string[]): void {
    // 文案相同的通知会并进同一条（toasts.ts 的去重），同一个通知 id 可能先后对应几个任务
    const tracked = this.failureToasts.get(toastId);
    const set = tracked === undefined ? new Set<string>() : tracked;
    for (const id of taskIds) set.add(id);
    this.failureToasts.set(toastId, set);
  }

  /** 见 failureToasts。任务表变化之后调用；玩家自己关掉的、被挤出的通知顺手忘掉。 */
  private settleFailureToasts(): void {
    if (this.failureToasts.size === 0) return;
    let toasts = this.raw.toasts;
    for (const [toastId, taskIds] of this.failureToasts) {
      if (!toasts.items.some((t) => t.id === toastId)) {
        this.failureToasts.delete(toastId);
        continue;
      }
      if ([...taskIds].some((id) => this.raw.tasks.some((t) => t.id === id && t.status === "failed"))) continue;
      this.failureToasts.delete(toastId);
      toasts = dismissToast(toasts, toastId);
      // 合并窗口里的那条撤了，下一个失败另起一条，不把已经重试的原因并进去
      if (this.failureBatch !== null && this.failureBatch.toastId === toastId) this.failureBatch = null;
    }
    if (toasts !== this.raw.toasts) this.set({ toasts });
  }

  /**
   * 带手动下载清单的失败，通知上不给重试，转去失败筛选看清单：「自动下载受限的 CurseForge 文件」关着时原样重跑只会再失败；
   * 开着时清单里能直接点「重新安装」再试。原样重试必然同样失败的（见 retryRepeatsReason）同样不给重试、转去失败筛选：出路写在
   * 原因的末尾（如「换一个实例名再导入」），通知正文最多三行，长的原因到那里被截掉；任务行按页面宽度排一行，悬停时给出全文。
   */
  private failedTaskAction(task: Task, error: TaskError): ToastAction {
    return error.blocked_files === undefined && retryRepeatsReason({ error }) === null
      ? { label: TASK_TOAST.retryAction, run: () => this.actions.retryTask(task.id), errorTitle: ACTION_ERROR.install }
      : { label: TASK_TOAST.viewAction, to: { page: "tasks", filter: "failed" } };
  }

  private withRunningSuffix(instanceId: string, body: string): string {
    return this.sessionActiveFor(instanceId) ? `${body}${NEXT_LAUNCH_SUFFIX}` : body;
  }

  private launchAction(instanceId: string): ToastAction {
    return instanceAction(instanceId, (id) => ({ label: TASK_TOAST.launchAction, run: () => this.actions.launch(id), errorTitle: ACTION_ERROR.launch(id) }));
  }

  /**
   * 新建、导入、补全、存档备份以及带着实例的 Java 下载落地时，发起它的游戏目录已经不是当前目录：返回那个目录；还是当前目录时为 null。
   * 跟着要做的事（写封面、自动固定、接着启动、固定 Java、通知上的启动与查看备份按钮）都按实例名作用在当前目录上，目录换了还照做就落到这边的同名实例上。
   * 还没读到当前目录时同样不做：说不准是哪个目录。
   */
  private landedElsewhere(task: Task): string | null {
    if (task.gameDir === null) throw new Error(`任务 ${task.id} 没有记下发起时的游戏目录`);
    const current = this.currentGameDir();
    return current !== null && sameGameDir(task.gameDir, current) ? null : task.gameDir;
  }

  /**
   * 新建、导入的实例：写封面；固定列表按后端重读，要固定且侧栏此刻没满时追加到末尾。重扫结果与撤下占位项在同一次更新里。
   *
   * 后端在新建、导入结束时去掉了配置里与它同名的旧固定（在落樱之外删掉的同名实例留下的）。手里的固定列表可能还留着那一项：
   * 按它判断，要固定的会当成已经固定、不再写入，之后一读就没了；不要固定的照样画成已固定。所以不论要不要固定都先重读。
   */
  private async settleNewInstance(taskId: string, id: string, cover: string | null, pin: boolean): Promise<void> {
    if (cover !== null) {
      await this.queueInstanceSettings(id, async () => {
        const current = instanceSettingsFromDto(await instancesIpc.getInstanceSettings(id));
        await instancesIpc.setInstanceSettings(id, instanceSettingsToDto({ ...current, cover }));
      });
    }
    await this.queueSidebarPins(async () => {
      await this.fetchPins();
      if (!pin) return;
      const pins = this.raw.pins;
      if (pins.length < SIDEBAR_PIN_LIMIT && !pins.includes(id)) await this.writePins([...pins, id]);
    });
    this.instanceIdTaken(id);
    await this.fetchInstances((raw) => this.withoutLanding(raw, taskId));
  }

  /** 排进侧栏固定的链（见 sidebarPinChain）：前一次落定后才开始；这一次的结果与失败照常交给调用方，不挡后面排着的。 */
  private queueSidebarPins<T>(work: () => Promise<T>): Promise<T> {
    const run = this.sidebarPinChain.then(work);
    this.sidebarPinChain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  /**
   * 排进这个实例的设置读改写链（见 settingsChains）：前一次落定后才开始；这一次的结果与失败照常交给调用方，不挡后面排着的。
   * 链在排空时撤掉，不随用过的实例 id 越积越多。
   */
  private queueInstanceSettings<T>(id: string, work: () => Promise<T>): Promise<T> {
    const key = id.toLowerCase();
    const previous = this.settingsChains.get(key);
    const run = (previous === undefined ? Promise.resolve() : previous).then(work);
    const settled = run.then(
      () => undefined,
      () => undefined,
    );
    this.settingsChains.set(key, settled);
    void settled.then(() => {
      if (this.settingsChains.get(key) === settled) this.settingsChains.delete(key);
    });
    return run;
  }

  /** 这个 id 落到了一个新实例上：丢掉之前用过这个 id 的实例留下的按需数据（见 INSTANCE_SCOPED_RESOURCES）。 */
  private instanceIdTaken(id: string): void {
    for (const prefix of INSTANCE_SCOPED_RESOURCES) invalidateResources(`${prefix}:${id}`);
  }

  /**
   * 改名已落盘：内存里挂在旧 id 上的引用一次迁到新 id，不等之后的重扫与读取（它们失败时任务重试、会话修复动作都还指着
   * 已经不在的旧名字）。实例列表里那一项就地改名、与 lastRename 在同一次更新里：外壳按 lastRename 改写历史、按实例列表
   * 剪路由，新 id 晚一帧进列表，实例页就被当成已删除剪掉。后端随改名迁了侧栏固定与当前实例，这里同样就地换掉；
   * 改名之前发出、还没回来的重扫与读取读的是改名前的盘面，晚到时不再采纳。
   *
   * dir 是发起改名那一刻的游戏目录：后端按那一刻的快照改名，等后端期间切换了目录，改的仍是那个目录里的实例。
   */
  private migrateRenamed(from: string, to: string, dir: string | null): void {
    this.scanApplied = this.scanIssued;
    this.pinsApplied = this.pinsIssued;
    this.settingsApplied = this.settingsIssued;
    this.renameSeq += 1;
    const seq = this.renameSeq;
    this.renames.push({ from, to });
    this.set((raw) => {
      // 别的目录里同名实例的任务不跟着改，否则切回去重试就落到那边另一个实例上
      const elsewhere = new Set(raw.tasks.filter((t) => !inGameDir(t, dir)).map((t) => t.id));
      const tasks = raw.tasks.map((t) => (elsewhere.has(t.id) ? t : renamedTask(t, from, to)));
      const taskMeta = Object.fromEntries(Object.entries(raw.taskMeta).map(([taskId, meta]) => [taskId, elsewhere.has(taskId) ? meta : renamedMeta(meta, from, to)]));
      // 等后端期间已经切到了别的目录：手里的列表、固定、设置与页面都是那个目录的，同名的是那边另一个实例，只迁任务
      const current = raw.settings === null ? null : raw.settings.gameDir;
      if (dir !== null && current !== null && !sameGameDir(dir, current)) return { tasks, taskMeta };
      return {
        lastRename: { from, to, seq },
        scanned: raw.scanned.map((i) => (i.id === from ? { ...i, id: to, name: to } : i)),
        // 与后端同一口径：与新名字同名（不分大小写）的别的固定是在落樱之外删掉的同名旧实例留下的，去掉，否则有两项新名字，
        // 之后整组写回都按重复被拒
        pins: raw.pins.filter((p) => p === from || p.toLowerCase() !== to.toLowerCase()).map((p) => (p === from ? to : p)),
        settings: raw.settings === null || raw.settings.selectedVersion !== from ? raw.settings : { ...raw.settings, selectedVersion: to },
        tasks,
        taskMeta,
        // 已结束的失败、崩溃会话不算占用，允许改名；它的修复动作与「查看诊断」都按会话里的实例 id 走，必须一起迁过去
        sessions: raw.sessions.some((s) => s.instanceId === from) ? raw.sessions.map((s) => (s.instanceId === from ? { ...s, instanceId: to } : s)) : raw.sessions,
        toasts: retargetToasts(raw.toasts, from, to),
        login: renamedLogin(raw.login, from, to),
        launchPrompt:
          raw.launchPrompt === null
            ? null
            : {
                ...raw.launchPrompt,
                instanceId: raw.launchPrompt.instanceId === from ? to : raw.launchPrompt.instanceId,
                sharedWith: raw.launchPrompt.sharedWith === from ? to : raw.launchPrompt.sharedWith,
              },
        packChecks: renameRecordKey(raw.packChecks, from, to),
        packEntryHints: renameRecordKey(raw.packEntryHints, from, to),
      };
    });
    const currentDir = this.raw.settings === null ? null : this.raw.settings.gameDir;
    if (dir === null || currentDir === null || sameGameDir(dir, currentDir)) {
      const ctx = this.packCheckContext.get(from);
      if (ctx !== undefined) {
        this.packCheckContext.delete(from);
        this.packCheckContext.set(to, ctx);
      }
      if (this.packGatePending.delete(from)) {
        this.packGatePending.add(to);
      }
      renamePackGatePrompt(from, to);
    }
  }

  /** mark（当时的 renames.length）之后 id 改成了什么；没改过原样返回。 */
  private renamedSince(id: string, mark: number): string {
    return this.renames.slice(mark).reduce((cur, r) => (r.from === cur ? r.to : cur), id);
  }

  /** 还在新建或导入的实例：它的任务与入队上下文；没有为 null。装到一半被重扫扫到的半成品目录也算。 */
  private creationOf(id: string): { taskId: string; meta: CreationMeta } | null {
    for (const task of this.raw.tasks) {
      if (!isActiveTask(task)) continue;
      const meta = this.raw.taskMeta[task.id];
      if (meta !== undefined && (meta.type === "create" || meta.type === "modpack") && meta.name === id) return { taskId: task.id, meta };
    }
    return null;
  }

  /**
   * 还在安装、还没写进固定列表的新建或导入实例：它的任务与入队上下文；不是这种实例为 null。装到一半被重扫扫到的半成品目录也算，
   * 与派生里的自动固定一致：取消固定、拖动排序只改装好后的打算，不把半成品写进固定列表。已在固定列表里的照常经后端改。
   */
  private pendingCreate(id: string): { taskId: string; meta: CreationMeta } | null {
    return this.raw.pins.includes(id) ? null : this.creationOf(id);
  }

  /** 任务完成后的落地与通知（任务完成一律弹，不论用户此时在哪一页）。 */
  private async landTask(task: Task, result: unknown): Promise<void> {
    const meta = this.metaOf(task);
    const command = task.spec.command;
    if (meta === null) {
      if (task.instanceId !== null) {
        this.modsChanged(task.instanceId);
        invalidateResources(`content:${task.instanceId}`);
        await this.fetchInstances();
      }
      this.pushToast("success", TASK_TOAST.finished(task.title).title);
      if (command === "update_mod") this.reportSkippedDeps(task.id, strArg(task.spec.args, "versionId", command), (result as modsIpc.ModUpdateOutcomeDto).skipped);
      return;
    }
    switch (meta.type) {
      case "create": {
        const outcome = result as InstallResultDto;
        const id = outcome.id;
        const elsewhere = this.landedElsewhere(task);
        if (elsewhere === null) {
          await this.settleNewInstance(task.id, id, meta.cover, meta.autoPin);
          const copy = TASK_TOAST.ready(id);
          this.pushToast("success", copy.title, undefined, this.launchAction(id));
        } else {
          await this.fetchInstances((raw) => this.withoutLanding(raw, task.id));
          const copy = TASK_TOAST.readyElsewhere(id, elsewhere, meta.cover !== null, meta.autoPin);
          this.pushToast("success", copy.title, copy.body);
        }
        // 勾选与否以任务参数为准：重启后恢复的任务没有入队时的上下文，参数里仍记着
        if (task.spec.args.useTemplate === true) {
          const template = outcome.template;
          if (template === null || template === undefined) throw new Error(`新建「${id}」请求了沿用默认设置，安装结果里却没有套用结果`);
          if (template.status === "skipped") {
            const skipped = TASK_TOAST.templateSkipped(id, template.reason);
            this.pushToast("info", skipped.title, skipped.body);
          }
        }
        if (meta.starter.length > 0) this.enqueueStarter(id, meta.starter, task.gameDir);
        return;
      }
      case "modpack": {
        const subscribed = command === SUBSCRIBE_SIGNED_COMMAND;
        const id = subscribed ? (result as packSignedIpc.SubscribeSignedOutcomeDto).instance_id : (result as ModpackInstallOutcomeDto).version_id;
        // 订阅成功时后端已把勾选的服务器并进固定服务器
        if (subscribed) invalidateResources("servers");
        const elsewhere = this.landedElsewhere(task);
        if (elsewhere !== null) {
          await this.fetchInstances((raw) => this.withoutLanding(raw, task.id));
          const copy = TASK_TOAST.importedElsewhere(id, elsewhere, meta.cover !== null, meta.autoPin);
          this.pushToast("success", copy.title, copy.body);
          return;
        }
        await this.settleNewInstance(task.id, id, meta.cover, meta.autoPin);
        if (meta.followAfter === "auto") {
          requestAutoFollow(id);
          this.pushToast("success", AUTO_FOLLOW_COPY.followAfterTitle(id), AUTO_FOLLOW_COPY.followAfterBody, {
            label: AUTO_FOLLOW_COPY.followAfterAction,
            to: { page: "instance", id, tab: "overview" },
          });
          return;
        }
        if (subscribed) {
          this.pushToast("success", TASK_TOAST.subscribed(id).title, undefined, this.launchAction(id));
          return;
        }
        // 重启后恢复的导入任务不知道 Mod 数，正文省略
        const copy = TASK_TOAST.imported(id, meta.modCount);
        this.pushToast("success", copy.title, "body" in copy ? copy.body : undefined, this.launchAction(id));
        return;
      }
      case "repair": {
        const mark = this.renames.length;
        // 撤下 landing 与新的列表在同一次更新里：分两次的话中间那一拍实例又按补全前扫的那份画成损坏
        await this.fetchInstances((raw) => this.withoutLanding(raw, task.id));
        const id = this.renamedSince(strArg(task.spec.args, "id", command), mark);
        // 补全会按未完成标记装回升级前的版本，升级记录对不对得上要重读
        invalidateResources(`${UPGRADE_RECORD_RESOURCE}:${id}`);
        // 排在接着启动之前：启动可能停在登录弹窗上不换会话，失败卡留着的话入口只剩再修一次，和修好了对不上
        this.dismissRepairedFailure(id, ["repair", "reinstall_loader"]);
        if (meta.starter.length > 0) this.enqueueStarter(id, meta.starter, task.gameDir);
        const elsewhere = this.landedElsewhere(task);
        if (elsewhere !== null) {
          const copy = TASK_TOAST.repairedElsewhere(id, elsewhere, task.spec.args.reinstallLoader === true, meta.launchAfter);
          this.pushToast("success", copy.title, copy.body);
          return;
        }
        // 被准入规则挡住时这次启动只会被拒，改为发带「启动」的通知，由玩家等挡路那一局之后再点
        if (meta.launchAfter && activeSession(this.raw, id) === null && launchAdmission(this.getState(), this.instance(id)) === null) {
          // 接着的启动不并进落地：落地失败的标题是「补全已完成，后续设置未写入」，启动被拒或出错时与事实对不上。
          // 与登录后接着启动一样转到后台，失败按启动自己的标题报
          this.background(ACTION_ERROR.launch(id), this.actions.launch(id));
          return;
        }
        const copy = task.spec.args.reinstallLoader === true ? TASK_TOAST.loaderReinstalled(id) : TASK_TOAST.repaired(id);
        this.pushToast("success", copy.title, undefined, this.launchAction(id));
        return;
      }
      case "java": {
        const runtime = result as InstalledRuntimeDto;
        this.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === task.id ? { ...t, detail: TASK_TEXT.javaDetail(javaVersionText(runtime.version)) } : t)) }));
        this.scheduleJournal();
        invalidateResources("java");
        // 装进的是已有的托管目录时，那一份换成了清单上的版本
        invalidateResources(JAVA_UPDATES_RESOURCE);
        // 运行时装在数据目录里、哪个目录都能用；固定与通知上的启动却按实例名作用在当前目录上，下载途中切了目录就落到这边的同名实例上
        const target = meta.pinFor !== null ? meta.pinFor : meta.launchAfter;
        const elsewhere = target === null ? null : this.landedElsewhere(task);
        if (target !== null && elsewhere !== null) {
          const copy = TASK_TOAST.javaElsewhere(meta.major, target, elsewhere, meta.pinFor !== null);
          this.pushToast("success", copy.title, copy.body);
          return;
        }
        const mark = this.renames.length;
        if (meta.pinFor !== null) await this.actions.updateInstanceSettings(meta.pinFor, { java: runtime.java_executable });
        const copy = meta.pinFor === null ? TASK_TOAST.java(meta.major) : TASK_TOAST.javaPinned(meta.major, this.renamedSince(meta.pinFor, mark));
        this.pushToast("success", copy.title, copy.body, meta.launchAfter === null ? undefined : this.launchAction(this.renamedSince(meta.launchAfter, mark)));
        return;
      }
      case "java_update": {
        const outcome = result as JavaUpdateOutcomeDto;
        const detail =
          outcome.status === "updated"
            ? TASK_TEXT.javaUpdatedDetail(outcome.to)
            : outcome.status === "deferred"
              ? TASK_TEXT.javaUpdateDeferredDetail(outcome.to)
              : TASK_TEXT.javaCurrentDetail(outcome.version);
        this.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === task.id ? { ...t, detail } : t)) }));
        this.scheduleJournal();
        invalidateResources("java");
        invalidateResources(JAVA_UPDATES_RESOURCE);
        if (outcome.status === "updated") this.pushToast("success", TASK_TOAST.javaUpdated(meta.major, outcome.to).title);
        else if (outcome.status === "deferred") {
          const copy = TASK_TOAST.javaUpdateDeferred(meta.major, outcome.to);
          this.pushToast("info", copy.title, copy.body);
        } else if (!meta.auto) this.pushToast("info", TASK_TOAST.javaCurrent(meta.major).title);
        return;
      }
      case "mods": {
        this.modsChanged(meta.instanceId);
        await this.fetchInstances();
        const { kept, skipped } = result as InstallsOutcome;
        const dependencies = Math.max(0, meta.dependencies - kept);
        if (kept > 0) {
          // 入队时按计划写的前置个数里有几个其实没装
          this.set((raw) => ({ tasks: raw.tasks.map((t) => (t.id === task.id ? { ...t, detail: TASK_TEXT.installDetail(meta.instanceId, dependencies) } : t)) }));
          this.scheduleJournal();
        }
        // 主项早已装着、要补的前置实例里也都有：这一次什么都没装
        if (kept > meta.dependencies) this.pushToast("info", TASK_TOAST.alreadyInstalled(meta.name, meta.instanceId).title);
        else {
          const copy = TASK_TOAST.modInstalled(meta.name, dependencies, kept, meta.instanceId);
          this.pushToast("success", copy.title, this.withRunningSuffix(meta.instanceId, copy.body));
        }
        // 其余说明在确认计划里已经列过，只有落盘时才认出来的要在这里说
        this.reportSkippedDeps(task.id, meta.instanceId, skipped.filter((note) => note.kind === "kept_existing"));
        return;
      }
      case "starter": {
        this.modsChanged(meta.instanceId);
        await this.fetchInstances();
        this.pushToast("success", TASK_TOAST.starterInstalled(meta.instanceId, meta.count).title);
        // 发现页的安装在确认计划里已经列过，开局 Mod 没有这一步
        this.reportSkippedDeps(task.id, meta.instanceId, (result as InstallsOutcome).skipped);
        return;
      }
      case "dep_repair": {
        this.modsChanged(meta.instanceId);
        await this.fetchInstances();
        this.pushToast("success", TASK_TOAST.depRepaired(meta.instanceId).title);
        // 执行时按要求方重算的计划可能与确认时不同，以这一次实际没有照办的为准
        this.reportSkippedDeps(task.id, meta.instanceId, (result as InstallsOutcome).skipped);
        return;
      }
      case "resource": {
        const outcome = result as ResourceInstallOutcomeDto;
        invalidateResources(`content:${meta.instanceId}`);
        // 换游戏目录之后才落地的任务，实例不在当前列表里，没有要重查的
        if ((outcome.resource_type === "resource_pack" || outcome.resource_type === "shader") && this.getState().instances.some((i) => i.id === meta.instanceId)) {
          this.packFilesChanged(meta.instanceId);
        }
        invalidateResources("match");
        const copy =
          outcome.resource_type === "resource_pack"
            ? TASK_TOAST.resourcePack(meta.name, outcome)
            : outcome.resource_type === "shader"
              ? TASK_TOAST.shader(meta.name, meta.instanceId, outcome)
              : outcome.resource_type === "data_pack"
                ? TASK_TOAST.datapack(meta.name, meta.worldName, outcome)
                : TASK_TOAST.modInstalled(meta.name, 0, 0, meta.instanceId);
        if (outcome.resource_type === "mod") {
          this.modsChanged(meta.instanceId);
          await this.fetchInstances();
        }
        // 资源包与光影在运行中的游戏里就能选上，不接「下次启动生效」
        const inGame = outcome.resource_type === "resource_pack" || outcome.resource_type === "shader";
        this.pushToast("success", copy.title, inGame ? copy.body : this.withRunningSuffix(meta.instanceId, copy.body));
        return;
      }
      case "saved": {
        // 不改实例：没有要失效的缓存
        const outcome = result as SavedFileDto;
        const copy = TASK_TOAST.saved(outcome.file_name, outcome.path);
        this.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.openContainingAction, run: () => this.actions.revealPath(outcome.path), errorTitle: ACTION_ERROR.openFolder });
        return;
      }
      case "update": {
        this.modsChanged(meta.instanceId);
        const copy = TASK_TOAST.modUpdated(meta.name, meta.instanceId);
        this.pushToast("success", copy.title, this.withRunningSuffix(meta.instanceId, copy.body));
        this.reportSkippedDeps(task.id, meta.instanceId, (result as modsIpc.ModUpdateOutcomeDto).skipped);
        return;
      }
      case "switch": {
        const outcome = result as modsIpc.ModUpdateOutcomeDto;
        this.modsChanged(meta.instanceId);
        if (meta.offerLock) {
          const copy = TASK_TOAST.modSwitchedBehind(meta.name, meta.version, meta.instanceId);
          // 换下来的文件名已作废：锁定按落盘的新文件名写卷宗
          const hold: modsIpc.UpdateHold = { kind: "pinned", version_id: meta.versionId };
          const action = instanceAction(meta.instanceId, (id) => ({
            label: TASK_TOAST.lockVersionAction,
            run: () => this.actions.setModUpdateHold(id, outcome.file_name, meta.name, hold),
            errorTitle: ACTION_ERROR.updateHold,
          }));
          this.pushToast("success", copy.title, this.withRunningSuffix(meta.instanceId, copy.body), action);
        } else {
          const copy = TASK_TOAST.modSwitched(meta.name, meta.version, meta.instanceId);
          this.pushToast("success", copy.title, this.withRunningSuffix(meta.instanceId, copy.body));
        }
        this.reportSkippedDeps(task.id, meta.instanceId, outcome.skipped);
        return;
      }
      case "updates": {
        // 重试时上一次尝试已经换掉的不再计入：通知只说这一次实际换了什么
        const { updated, skipped } = result as UpdatesOutcome;
        this.modsChanged(meta.instanceId);
        if (updated.length === 0) {
          const latest = TASK_TOAST.modsAlreadyLatest(meta.instanceId);
          this.pushToast("info", latest.title, latest.body);
          return;
        }
        const only = updated.length === 1 ? updated[0].title : null;
        const copy = only === null ? TASK_TOAST.modsUpdated(updated.length, meta.instanceId) : TASK_TOAST.modUpdated(only, meta.instanceId);
        this.pushToast("success", copy.title, this.withRunningSuffix(meta.instanceId, copy.body));
        this.reportSkippedDeps(task.id, meta.instanceId, skipped);
        return;
      }
      case "world": {
        // 共用存档的几个实例看到同一份备份表，整个前缀一起失效；恢复换掉了存档，存档列表跟着重读
        invalidateResources(WORLD_BACKUPS_RESOURCE);
        invalidateResources(`content:${meta.instanceId}`);
        const mark = this.renames.length;
        await this.fetchInstances();
        if (meta.op === "backup") {
          const outcome = result as BackupResultDto;
          // 「查看备份」按实例名跳实例页：备份途中切了目录，就跳到这边的同名实例上。按推通知这一刻比对，读实例列表期间切的也算
          const elsewhere = this.landedElsewhere(task);
          if (elsewhere !== null) {
            const copy = TASK_TOAST.worldBackedUpElsewhere(meta.name, outcome.backup.size_bytes, outcome.pruned, elsewhere);
            this.pushToast("success", copy.title, copy.body);
            return;
          }
          const copy = TASK_TOAST.worldBackedUp(meta.name, outcome.backup.size_bytes, outcome.pruned);
          this.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.viewBackupsAction, to: { page: "instance", id: this.renamedSince(meta.instanceId, mark), tab: "overview" } });
          return;
        }
        if (meta.op === "export") {
          const outcome = result as ExportResultDto;
          const copy = TASK_TOAST.worldExported(meta.name, outcome.path);
          this.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.openContainingAction, run: () => this.actions.revealPath(outcome.path), errorTitle: ACTION_ERROR.openFolder });
          return;
        }
        const outcome = result as RestoreResultDto;
        // 从别处找回时撞上同名存档会另起文件夹名，说出来，免得在存档列表里认不出是哪一个
        const copy = outcome.world === meta.world ? TASK_TOAST.worldRestored(meta.name, outcome.previous_in_recycle_bin) : TASK_TOAST.worldRestoredAs(meta.name, outcome.world);
        this.pushToast("success", copy.title, "body" in copy ? copy.body : undefined);
        return;
      }
      case "worlds": {
        invalidateResources(`content:${meta.instanceId}`);
        invalidateResources(`content:${meta.target}`);
        const mark = this.renames.length;
        await this.fetchInstances();
        if (meta.op === "import") {
          this.pushToast("success", TASK_TOAST.worldsImported(meta.names).title);
          return;
        }
        if (meta.op === "isolate") {
          invalidateResources(`settings:${meta.instanceId}`);
          // 换了工作目录，应用游戏设置前留的备份跟着换成新目录里的那份
          invalidateResources(`${GAME_SETTINGS_BACKUP_KEY}:${meta.instanceId}`);
          const copy = TASK_TOAST.isolationSwitched(meta.names);
          this.pushToast("success", copy.title, "body" in copy ? copy.body : undefined);
          return;
        }
        if (meta.target.toLowerCase() === meta.instanceId.toLowerCase()) {
          this.pushToast("success", TASK_TOAST.worldsCopied(meta.names, null).title);
          return;
        }
        const target = this.renamedSince(meta.target, mark);
        const copy = TASK_TOAST.worldsCopied(meta.names, target);
        this.pushToast("success", copy.title, "body" in copy ? copy.body : undefined, { label: TASK_TOAST.viewAction, to: { page: "instance", id: target, tab: "overview" } });
        return;
      }
      case "export": {
        // 导出不改实例：没有要失效的缓存，也不追加「下次启动生效」
        const outcome = result as ModpackExportOutcomeDto;
        const copy = TASK_TOAST.exported(meta.name, outcome.bundled_mods.length);
        this.pushToast("success", copy.title, "body" in copy ? copy.body : undefined, {
          label: TASK_TOAST.revealAction,
          run: () => this.actions.revealPath(outcome.path),
          errorTitle: ACTION_ERROR.revealExport,
        });
        return;
      }
      case "move":
        await this.landMove(result as MoveOutcomeDto);
        return;
      case "modpack_update":
        await this.landModpackSync(task, meta, result as ModpackSyncOutcomeDto);
        return;
      case "clone": {
        // 新实例与固定列表一起重读：后端在复制成功后去掉了配置里与新名字同名的旧固定
        const outcome = result as CloneOutcomeDto;
        this.instanceIdTaken(outcome.new_id);
        await Promise.all([this.fetchInstances(), this.queueSidebarPins(() => this.fetchPins())]);
        const copy = TASK_TOAST.cloned(outcome.new_id);
        this.pushToast("success", copy.title, copy.body);
        return;
      }
      case "upgrade": {
        const outcome = result as UpgradeOutcomeDto;
        this.upgradeChanged(meta.instanceId);
        const mark = this.renames.length;
        // 撤下 landing 与新的列表在同一次更新里：分两次的话中间那一拍实例按升级前扫的那份画成旧版本
        await this.fetchInstances((raw) => this.withoutLanding(raw, task.id));
        // 原版在同一游戏版本上装好了加载器：说装了什么，带着去发现页给它装 Mod 的入口。入口按实例名跳，做的途中切了游戏目录
        // 就会落到这边的同名实例上，那时不带
        if (outcome.from.loader === null && outcome.to.loader !== null && outcome.to.loader_version !== null && outcome.from.mc_version === outcome.to.mc_version) {
          const id = this.renamedSince(meta.instanceId, mark);
          const copy = TASK_TOAST.loaderAdded(id, LOADER_NAME[outcome.to.loader], outcome.to.loader_version);
          const action = this.landedElsewhere(task) === null ? { label: TASK_TOAST.findModsAction, to: { page: "discover" as const, kind: "mod" as const, forInstance: id } } : undefined;
          this.pushToast("success", copy.title, undefined, action);
          return;
        }
        const to = versionWithLoader(outcome.to.mc_version, outcome.to.loader === null ? "vanilla" : outcome.to.loader, outcome.to.loader_version, " · ");
        const copy = TASK_TOAST.upgraded(meta.instanceId, to, outcome.migrated.length, outcome.disabled.length, outcome.failed.length);
        this.pushToast("success", copy.title, copy.body);
        return;
      }
    }
  }

  /**
   * 整合包的更新、回滚或收尾做完：Mod、资源（连同资源包与光影的可更新项）、整合包状态、版本表、更新记录与新版本检查都换了，
   * 一并失效；普通更新撤下 landing 与新的列表在同一次更新里（同补全）。通知标题固定，正文里的版本号是第三方文字，先过滤；「查看」跳到
   * 整合包卡的更新记录。做的途中切了游戏目录时不给「查看」：它按实例名跳，会落到当前目录里的同名实例上。
   */
  private async landModpackSync(task: Task, meta: Extract<TaskMeta, { type: "modpack_update" }>, outcome: ModpackSyncOutcomeDto): Promise<void> {
    // modsChanged 已含整合包状态
    this.modsChanged(meta.instanceId);
    for (const prefix of ["content", "pack-updates", MODPACK_VERSIONS_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_ADOPTABLE_RESOURCE, MODPACK_UPDATE_RESOURCE]) invalidateResources(`${prefix}:${meta.instanceId}`);
    const mark = this.renames.length;
    // 启动前自动对齐时，让撤下 landing 与接续启动发生在同一轮，存档入口不会短暂失去直达目标。
    await this.fetchInstances(meta.launchAfter === undefined ? (raw) => this.withoutLanding(raw, task.id) : undefined);
    if (meta.launchAfter !== undefined) this.endLanding(task.id);
    const id = this.renamedSince(meta.instanceId, mark);
    const elsewhere = this.landedElsewhere(task);
    if (meta.launchAfter !== undefined && elsewhere === null && activeSession(this.raw, id) === null && launchAdmission(this.getState(), this.instance(id)) === null) {
      const { quickPlay, sameAccountConfirmed } = meta.launchAfter;
      this.background(ACTION_ERROR.launch(id), this.requestLaunch(id, quickPlay, sameAccountConfirmed, "local_only"));
      if (outcome.unlinked.length === 0) return;
    }
    const version = packVersion(outcome.version.version_number);
    const copy = {
      update: () => TASK_TOAST.modpackUpdated(id, version),
      rollback: () => TASK_TOAST.modpackRolledBack(id, version),
      adopt: () => TASK_TOAST.modpackAdopted(id, version),
      adopt_revert: () => TASK_TOAST.modpackAdoptReverted(id),
      resolve: () => TASK_TOAST.modpackResolved(id, version),
    }[meta.op]();
    const body = outcome.unlinked.length === 0 ? copy.body : TASK_TOAST.modpackBodyWithUnlinked(copy.body, MODPACK_SYNC_COPY.unlinkedToast(outcome.unlinked.length));
    const action: ToastAction | undefined = elsewhere === null ? { label: TASK_TOAST.viewAction, to: { page: "instance", id, tab: "overview", open: "modpack-history" } } : undefined;
    this.pushToast("success", copy.title, body, action);
  }

  /**
   * 移动完成：实例已不在当前游戏目录，按删除的口径撤掉挂在它身上的通知动作、结束了的会话与按需数据；后端随移动去掉了
   * 侧栏固定与当前选中（配置没存上时留到下次打开再去，跟进项里有 config），一并重读。重扫结果与 lastMove 在同一次更新里
   * 到达，外壳据此把开着的实例页送回实例库。目标目录的版本数变了，新记进列表的目录也要出现，目录列表一并失效。
   */
  private async landMove(outcome: MoveOutcomeDto): Promise<void> {
    const id = outcome.id;
    this.moveSeq += 1;
    const seq = this.moveSeq;
    this.set((raw) => ({
      toasts: detachToasts(raw.toasts, id),
      sessions: raw.sessions.some((s) => s.instanceId === id) ? raw.sessions.filter((s) => s.instanceId !== id) : raw.sessions,
    }));
    // 实例已不在这个目录里：之后在这里再建同名实例，不能挂上它的排查结论
    forgetBisectOutcome(this.currentGameDir(), id);
    await Promise.all([this.fetchInstances(() => ({ lastMove: { id, seq } })), this.fetchPins(), this.fetchSettings()]);
    for (const prefix of INSTANCE_SCOPED_RESOURCES) invalidateResources(`${prefix}:${id}`);
    // 游玩记录随实例挪到了目标目录那本账下，记住它的固定服务器也忘掉了
    invalidateResources("play-stats");
    invalidateResources("servers");
    invalidateResources(GAME_DIRS_RESOURCE);
    const copy = TASK_TOAST.moved(id, outcome.target_name);
    this.pushToast("success", copy.title, copy.body, { label: TASK_TOAST.switchAction, run: () => this.switchToMoved(outcome.target), errorTitle: ACTION_ERROR.gameDirectory });
    if (outcome.follow_ups.length > 0) {
      const notes = TASK_TOAST.moveFollowUps(id, outcome.follow_ups.map(wordedMoveFollowUp));
      this.pushToast("warning", notes.title, notes.body);
    }
  }

  /**
   * 移动完成通知上的「切换过去」。通知里已经说清楚实例在那边，点它就是要切，不再弹页面上那一步确认；有游戏或读写游戏目录的
   * 任务在进行时照页面上的规矩不切，原因经通知动作的统一错误处理报出来。
   */
  private async switchToMoved(target: string): Promise<void> {
    if (gameDirInUse(this.getState())) throw new Error(GAME_DIR_SWITCH_COPY.busyReason);
    await this.actions.setGameDirectory(target);
    invalidateResources(GAME_DIRS_RESOURCE);
  }

  /**
   * 新实例就绪后接着装开局 Mod：排一个组合任务，在下载任务里只占一行。它是实例之外的一步，失败照任务失败呈现，
   * 实例本身照常可用；重试时前面已经装上的几项后端认出已装、直接跳过。
   */
  /**
   * 开局 Mod 跟着新建、补全记下的游戏目录（gameDir），不按落地那一刻的当前目录记：落地前切了目录的话，后端按它核对拒绝，
   * 任务落为失败并说明原因，切回去能重试，不会装进当前目录的同名实例。
   */
  private enqueueStarter(instanceId: string, starter: readonly StarterPick[], gameDir: string | null): void {
    const title = TASK_TEXT.starterTitle(starter.length);
    this.enqueue(
      {
        kind: "mod",
        title,
        detail: TASK_TEXT.starterDetail(instanceId),
        instanceId,
        spec: {
          command: "install_mods",
          args: {
            versionId: instanceId,
            platform: "modrinth",
            projectId: starter[0].projectId,
            starter: true,
            items: starter.map((pick) => ({ platform: "modrinth", projectId: pick.projectId, modVersionId: pick.modVersionId, title: pick.title, fileSize: pick.fileSize })),
          },
        },
      },
      { type: "starter", instanceId, count: starter.length },
      title,
      gameDir,
    );
  }

  // ---------------------------------------------------------------- 登录内部

  private clearDeviceTimer(): void {
    if (this.deviceTimer !== null) clearTimeout(this.deviceTimer);
    this.deviceTimer = null;
  }

  private loginIntent(kind: LoginState["kind"]): LoginIntent {
    const login = this.raw.login;
    return login !== null && login.kind === kind ? login.intent : MANUAL_LOGIN;
  }

  /**
   * 登录或添加账户成功后关掉对应弹窗并发通知；由启动拦截触发的，通知正文改为「正在启动」并继续这次启动。
   * 只关同一种登录的弹窗：从向导等别处直接添加账户时，不误关此刻开着的其他登录弹窗。
   * 接着的启动不并进添加动作：添加在这里就已做完，调用方等启动回来的话，启动的失败会按「无法添加离线账户」这类标题报，
   * 与账户已经加上的事实相反。所以启动转到后台，失败按启动自己的标题报。
   */
  private afterAccountAdded(kind: LoginState["kind"], intent: LoginIntent, toast: { title: string; body?: string }): void {
    if (this.raw.login !== null && this.raw.login.kind === kind) this.set({ login: null });
    if (intent.kind === "launch") {
      this.pushToast("success", toast.title, TOAST_COPY.continuingLaunch(intent.instanceId));
      this.background(ACTION_ERROR.launch(intent.instanceId), this.requestLaunch(intent.instanceId, intent.quickPlay));
      return;
    }
    this.pushToast("success", toast.title, toast.body);
  }

  // ---------------------------------------------------------------- 启动内部

  /**
   * 普通启动与直达共用的拦截链：同一实例已在加载或运行时直接返回；安装中抛错；损坏的：补全修不好的报出原因，
   * 直达抛错；被准入规则挡住（另一局在加载、与在跑的局共用工作目录）时抛错；修得好的损坏实例的普通启动转成
   * 「修复并启动」；没有账户先登录，登录后带着同一个 quickPlay 继续；账户正被另一局用着时先弹同号确认。
   * sameAccountConfirmed：玩家已在同号确认里点了启动，这一遍只跳过同号这一步，其余照判。
   */
  /** 启动前通用前置拦截（同步执行，避免普通启动与门禁启动在切入加载/检查态前多出一拍微任务）：确认实例存在、无重入、非安装/损坏、准入通过、有活动账户且通过同号校验。 */
  private launchPreflight(
    id: string,
    quickPlay: launchIpc.QuickPlayArg | null,
    sameAccountConfirmed: boolean,
    confirmedAccountUuid: string | null,
    skipPreLaunch: boolean,
  ): { kind: "ready"; inst: InstanceSummary; account: Account } | { kind: "repair" } | { kind: "stop" } {
    const inst = this.instance(id);
    // 同一实例在多个入口上点启动或正在做启动前检查/门禁确认，只有第一次生效
    if (activeSession(this.raw, id) !== null || this.raw.packChecks[id] !== undefined || this.packGatePending.has(id)) {
      return { kind: "stop" };
    }
    const refusal = this.launchRefusal(inst, quickPlay);
    if (refusal !== null) throw new Error(refusal);
    // 排在转修复之前：被挡时玩家点的是启动，报出挡路的原因，不改成悄悄排一个补全
    const admission = launchAdmission(this.getState(), inst);
    if (admission !== null) throw new Error(LAUNCH_COPY.admission(admission));
    if (inst.status === "broken") return { kind: "repair" };
    const account = this.currentAccount();
    if (account === null) {
      this.set({ login: { kind: "no_account", intent: { kind: "launch", instanceId: id, quickPlay } } });
      return { kind: "stop" };
    }
    const confirmedForCurrentAccount = sameAccountConfirmed && (confirmedAccountUuid === null || account.uuid === confirmedAccountUuid);
    if (!confirmedForCurrentAccount) {
      const shared = sameAccountSession(this.raw, account);
      if (shared !== null) {
        this.set({ launchPrompt: { instanceId: id, sharedWith: shared.instanceId, accountName: account.name, quickPlay, skipPreLaunch } });
        return { kind: "stop" };
      }
    }
    return { kind: "ready", inst, account };
  }

  private async requestLaunch(id: string, quickPlay: launchIpc.QuickPlayArg | null, sameAccountConfirmed = false, gateMode: GateMode = "full"): Promise<void> {
    const pre = this.launchPreflight(id, quickPlay, sameAccountConfirmed, null, false);
    if (pre.kind === "stop") return;
    if (pre.kind === "repair") {
      await this.actions.repairInstance(id, { launchAfter: true });
      return;
    }
    const { inst, account } = pre;
    if ((inst.modpack !== null && inst.modpack.platform !== null && inst.modpack.projectId !== null) || inst.signedPack === true) {
      await this.runPackGate(id, account.uuid, quickPlay, sameAccountConfirmed, gateMode);
      return;
    }
    await this.startLaunch(id, account, quickPlay, false, false);
  }

  /**
   * 失败卡上的「本次跳过」：与重试一样按此刻的当前账户、过同样的准入与同号确认，只是这一局不执行启动前命令。
   * 不再做整合包的启动前检查：失败的那一次已经过了检查，启动前命令是在那之后才执行的。
   */
  private async launchSkippingPreLaunch(id: string, quickPlay: launchIpc.QuickPlayArg | null, sameAccountConfirmed: boolean): Promise<void> {
    const pre = this.launchPreflight(id, quickPlay, sameAccountConfirmed, null, true);
    if (pre.kind === "stop") return;
    if (pre.kind === "repair") {
      await this.actions.repairInstance(id, { launchAfter: true });
      return;
    }
    await this.startLaunch(id, pre.account, quickPlay, false, true);
  }

  /** 门禁检查或门禁卡等待结束后放行启动：重走实例存在/状态/准入/账户与同号校验，绝不沿用等待前的旧实例名或旧账户。 */
  private async launchAfterPackGate(
    id: string,
    quickPlay: launchIpc.QuickPlayArg | null,
    sameAccountConfirmed: boolean,
    confirmedAccountUuid: string,
  ): Promise<void> {
    const pre = this.launchPreflight(id, quickPlay, sameAccountConfirmed, confirmedAccountUuid, false);
    if (pre.kind === "stop") return;
    if (pre.kind === "repair") {
      await this.actions.repairInstance(id, { launchAfter: true });
      return;
    }
    await this.startLaunch(pre.inst.id, pre.account, quickPlay, false, false);
  }

  /** 启动前整合包检查：以 token 隔离取消与跳过，以 renamedSince 追踪在途改名；结果落定后按结论放行、排更新或挂出门禁卡。 */
  private async runPackGate(
    id: string,
    accountUuid: string,
    quickPlay: launchIpc.QuickPlayArg | null,
    sameAccountConfirmed: boolean,
    mode: GateMode,
  ): Promise<void> {
    const renameMark = this.renames.length;
    const currentId = () => this.renamedSince(id, renameMark);
    const token = ++this.packCheckSeq;
    const startedAt = Date.now();
    this.packCheckContext.set(id, { accountUuid, quickPlay, sameAccountConfirmed });
    this.set((raw) => ({ packChecks: { ...raw.packChecks, [id]: { quickPlay, startedAt, token } } }));
    let verdict: PackGateVerdictDto;
    try {
      verdict = await packGateIpc.packGateCheck(id, mode);
    } catch (error) {
      const curId = currentId();
      if (this.disposed || this.raw.packChecks[curId]?.token !== token) return;
      this.clearPackCheck(curId, token);
      throw error;
    }
    const curId = currentId();
    if (this.disposed || this.raw.packChecks[curId]?.token !== token) return;
    const needsPrompt = verdict.kind === "confirm" || verdict.kind === "takedown" || verdict.kind === "blocked";
    // 检查会记下核对时刻，也可能见到新清单；整合包卡开着时跟着刷新
    invalidateResources(signedStatusKey(curId));
    // 进入门禁卡等待前先占住 packGatePending，再清 packChecks，保证重入拦截无空窗
    if (needsPrompt) this.packGatePending.add(curId);
    this.clearPackCheck(curId, token);
    await this.applyPackGateVerdict(id, renameMark, { kind: "launch", accountUuid, quickPlay, sameAccountConfirmed }, verdict);
  }

  /**
   * 签名档整合包卡上的「立即更新」。从检查到确认卡作答一直占着 packGatePending：这期间点启动按重入挡掉，
   * 不会并行再跑一遍启动前检查、排出第二个更新任务。
   */
  private async runUpdateNow(id: string, known: PackGateVerdictDto | undefined): Promise<PackGateVerdictDto | null> {
    this.instance(id);
    if (this.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
    // 启动前检查或它的门禁卡正占着这个实例：同一个新版本由那边处理
    if (this.raw.packChecks[id] !== undefined || this.packGatePending.has(id)) return null;
    const renameMark = this.renames.length;
    const currentId = () => this.renamedSince(id, renameMark);
    this.packGatePending.add(id);
    try {
      let verdict = known;
      if (verdict === undefined) {
        verdict = await packGateIpc.packGateCheck(id, "full");
        // 检查会记下核对时刻，也可能见到新清单
        invalidateResources(signedStatusKey(currentId()));
        invalidateResources(modpackSyncStatusKey(currentId()));
      }
      if (this.disposed) return null;
      return await this.applyPackGateVerdict(id, renameMark, { kind: "update" }, verdict);
    } finally {
      this.packGatePending.delete(currentId());
    }
  }

  private clearPackCheck(id: string, token?: number): void {
    const current = this.raw.packChecks[id];
    if (current === undefined) return;
    if (token !== undefined && current.token !== token) return;
    this.packCheckContext.delete(id);
    this.set((raw) => ({ packChecks: omitRecordKey(raw.packChecks, id) }));
  }

  private cancelPackCheck(id: string): void {
    this.clearPackCheck(id);
  }

  private async skipPackCheck(id: string): Promise<void> {
    const ctx = this.packCheckContext.get(id);
    if (this.raw.packChecks[id] === undefined || ctx === undefined) return;
    await this.runPackGate(id, ctx.accountUuid, ctx.quickPlay, ctx.sameAccountConfirmed, "local_only");
  }

  private handlePackGateNotice(id: string, notice: PackGateNoticeDto | null): void {
    if (notice === null) {
      if (this.raw.packEntryHints[id] !== undefined) this.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, id) }));
      return;
    }
    if (notice.kind !== "takedown_acknowledged" && this.raw.packEntryHints[id] !== undefined) {
      this.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, id) }));
    }
    switch (notice.kind) {
      case "unreachable": {
        if (this.notifiedUnreachablePlatforms.has(notice.platform)) return;
        this.notifiedUnreachablePlatforms.add(notice.platform);
        const version = thirdPartyPlain(notice.version_label, "version");
        this.pushToast(
          "warning",
          PACK_GATE_COPY.notice.unreachableTitle(notice.platform),
          PACK_GATE_COPY.notice.unreachableBody(notice.platform, notice.reason, version),
        );
        return;
      }
      case "not_verified": {
        const version = thirdPartyPlain(notice.version_label, "version");
        this.pushToast("warning", PACK_GATE_COPY.notice.notVerifiedTitle, PACK_GATE_COPY.notice.notVerifiedBody(version));
        return;
      }
      case "updates_paused":
        this.pushToast("info", PACK_GATE_COPY.notice.updatesPausedTitle, PACK_GATE_COPY.notice.updatesPausedBody[notice.scope]);
        return;
      case "deferred": {
        const version = thirdPartyPlain(notice.version_label, "version");
        this.pushToast("info", PACK_GATE_COPY.notice.deferredTitle, PACK_GATE_COPY.notice.deferredBody(version, formatDate(notice.apply_after_ms)));
        return;
      }
      case "content_changed": {
        const version = thirdPartyPlain(notice.version_label, "version");
        this.pushToast("warning", PACK_GATE_COPY.notice.contentChangedTitle, PACK_GATE_COPY.notice.contentChangedBody(version));
        return;
      }
      case "ownership_changed":
        invalidateResources(modpackSyncStatusKey(id));
        this.pushToast("warning", PACK_GATE_COPY.notice.ownershipChangedTitle, PACK_GATE_COPY.notice.ownershipChangedBody);
        return;
      case "takedown_acknowledged": {
        const hint = PACK_GATE_COPY.notice.takedownAcknowledgedHint(formatDate(notice.until_ms));
        this.set((raw) => ({ packEntryHints: { ...raw.packEntryHints, [id]: hint } }));
        return;
      }
    }
  }

  /** launchAfter：启动前检查排的更新，做完接着启动；「立即更新」排的不带。 */
  private enqueueGateUpdate(
    id: string,
    versionId: string,
    versionLabel: string,
    planDigest: string,
    confirmed: readonly string[],
    launchAfter: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean } | undefined,
  ): void {
    const inst = this.instance(id);
    const packName = inst.modpack?.name ?? inst.name;
    const fromVersion = inst.modpack?.version ?? null;
    const pack = thirdPartyPlain(packName, "project_name");
    const title = TASK_TEXT.modpackUpdateTitle(pack);
    const detail = TASK_TEXT.modpackUpdateDetail(packVersion(fromVersion), packVersion(versionLabel), id);
    const args = {
      id,
      versionId,
      planDigest,
      confirmed: [...confirmed],
      choices: { restore_missing: [], keep_missing: [], adopt_pack: [] },
    };
    this.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: UPDATE_MODPACK_COMMAND, args } }, "update", launchAfter);
  }

  private async enqueueGateRollback(
    id: string,
    renameMark: number,
    launchAfter: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean } | undefined,
  ): Promise<void> {
    const beforeId = this.renamedSince(id, renameMark);
    this.instance(beforeId);
    if (this.sessionActiveFor(beforeId)) throw new Error(STATE_ERROR_COPY.gameRunning(beforeId));
    const syncStatus = await modpackSyncIpc.modpackSyncStatus(beforeId);
    if (this.disposed) return;
    const curId = this.renamedSince(id, renameMark);
    const inst = this.instance(curId);
    if (this.sessionActiveFor(curId)) throw new Error(STATE_ERROR_COPY.gameRunning(curId));
    const target = syncStatus.rollback_target;
    if (target === null) throw new Error(STATE_ERROR_COPY.noModpackBackup(curId));
    const packName = inst.modpack?.name ?? inst.name;
    const title = TASK_TEXT.modpackRollbackTitle(thirdPartyPlain(packName, "project_name"));
    const detail = TASK_TEXT.modpackUpdateDetail(packVersion(inst.modpack?.version ?? null), packVersion(target.version.version_number), curId);
    const args = { id: curId, backupId: target.backup_id, allowUnlisted: true };
    this.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: curId, spec: { command: ROLLBACK_MODPACK_COMMAND, args } }, "rollback", launchAfter);
  }

  private handleSignedGateNotices(id: string, notices: readonly SignedNotice[] | undefined): void {
    if (notices === undefined || notices.length === 0) return;
    for (const notice of notices) {
      switch (notice.kind) {
        case "unreachable": {
          const copy = SIGNED_NOTICE_COPY.unreachable(notice.serial);
          this.pushToast("warning", copy.title, copy.body);
          break;
        }
        case "expired":
          this.pushToast("warning", SIGNED_NOTICE_COPY.expired.title, SIGNED_NOTICE_COPY.expired.body);
          break;
        case "retired":
          invalidateResources(signedStatusKey(id));
          this.pushToast("info", SIGNED_NOTICE_COPY.retired.title, SIGNED_NOTICE_COPY.retired.body);
          break;
        case "moved":
          invalidateResources(signedStatusKey(id));
          this.pushToast("info", SIGNED_NOTICE_COPY.moved.title, SIGNED_NOTICE_COPY.moved.body);
          break;
        case "signer_rotated": {
          invalidateResources(signedStatusKey(id));
          const copy = SIGNED_NOTICE_COPY.signerRotated(notice.signer.fingerprint);
          this.pushToast("info", copy.title, copy.body);
          break;
        }
        case "new_groups":
          invalidateResources(signedStatusKey(id));
          this.pushToast("info", SIGNED_NOTICE_COPY.newGroups.title, SIGNED_NOTICE_COPY.newGroups.body);
          break;
      }
    }
  }

  /**
   * 按门禁结论放行、排更新或挂出门禁卡。立即更新（follow 为 update）不启动游戏：放行的结论原样交回；门禁卡上除了取消
   * 没有别的可选时不挂卡，也把结论交回；在卡上点了取消同样交回。交回的结论由整合包卡显示，其余情形返回 null。
   */
  private async applyPackGateVerdict(initialId: string, renameMark: number, follow: GateFollowUp, verdict: PackGateVerdictDto): Promise<PackGateVerdictDto | null> {
    const currentId = () => this.renamedSince(initialId, renameMark);
    const launchAfter = follow.kind === "launch" ? { quickPlay: follow.quickPlay, sameAccountConfirmed: follow.sameAccountConfirmed } : undefined;
    switch (verdict.kind) {
      case "proceed": {
        if (follow.kind === "update") return verdict;
        const curId = currentId();
        if (this.getState().instances.some((i) => i.id === curId)) {
          this.handlePackGateNotice(curId, verdict.notice);
          this.handleSignedGateNotices(curId, verdict.signed?.notices);
        }
        await this.launchAfterPackGate(curId, follow.quickPlay, follow.sameAccountConfirmed, follow.accountUuid);
        return null;
      }
      case "update": {
        const curId = currentId();
        if (this.sessionActiveFor(curId)) return null;
        this.handleSignedGateNotices(curId, verdict.signed?.notices);
        this.enqueueGateUpdate(curId, verdict.version_id, verdict.version_label, verdict.plan_digest, [], launchAfter);
        return null;
      }
      case "confirm":
      case "takedown":
      case "blocked": {
        const purpose = follow.kind === "launch" ? "launch" : "update";
        if (follow.kind === "update" && allowedPackGateChoices(verdict, purpose).every((choice) => choice === "cancel")) return verdict;
        let holdingPending = true;
        const releasePending = () => {
          if (!holdingPending) return;
          holdingPending = false;
          this.packGatePending.delete(currentId());
        };
        try {
          const choice = await askPackGate({ instanceId: currentId(), verdict, purpose });
          const curId = currentId();
          if (this.disposed) return null;
          // 立即更新的卡上点了取消：这次检查的结论照样交回整合包卡显示，卡上还可以就地确认
          if (choice === "cancel") return follow.kind === "update" ? verdict : null;
          if (choice === "update_and_launch" && verdict.kind === "confirm") {
            if (this.sessionActiveFor(curId)) return null;
            this.enqueueGateUpdate(curId, verdict.version_id, verdict.version_label, verdict.plan_digest, packGateConfirmedKeys(verdict), launchAfter);
            return null;
          }
          if (choice === "launch_current") {
            const launch = launchFollowUp(follow, choice);
            releasePending();
            await this.launchAfterPackGate(curId, launch.quickPlay, launch.sameAccountConfirmed, launch.accountUuid);
            return null;
          }
          if (choice === "enable_restricted") {
            await this.actions.updateSettings({ downloadRestrictedCurseforgeFiles: true });
            if (this.disposed) return null;
            // 重跑的放行要过启动拦截链，占着会被当成重入挡掉；重跑同步占上 packChecks，放开与占上之间没有空窗。
            // 立即更新的重跑同样先放开，它进门时自己再占上
            releasePending();
            if (follow.kind === "update") return await this.runUpdateNow(currentId(), undefined);
            await this.runPackGate(currentId(), follow.accountUuid, follow.quickPlay, follow.sameAccountConfirmed, "full");
            return null;
          }
          if (choice === "roll_back") {
            await this.enqueueGateRollback(initialId, renameMark, launchAfter);
            return null;
          }
          if (choice === "use_latest") {
            invalidateResources(`${MODPACK_UPDATE_RESOURCE}:${curId}`);
            invalidateResources(`${MODPACK_VERSIONS_RESOURCE}:${curId}`);
            if (verdict.kind === "takedown" && verdict.latest !== null) {
              requestModpackVersion(curId, {
                versionId: verdict.latest.version_id,
                versionLabel: verdict.latest.version_label,
                packHash: null,
              });
            }
            return null;
          }
          if (choice === "launch_anyway") {
            const launch = launchFollowUp(follow, choice);
            this.instance(curId);
            const untilMs = await packGateIpc.packGateAcknowledgeTakedown(curId);
            if (this.disposed) return null;
            const afterAckId = currentId();
            if (this.getState().instances.some((i) => i.id === afterAckId)) {
              const hint = PACK_GATE_COPY.notice.takedownAcknowledgedHint(formatDate(untilMs));
              this.set((raw) => ({ packEntryHints: { ...raw.packEntryHints, [afterAckId]: hint } }));
            }
            releasePending();
            await this.launchAfterPackGate(afterAckId, launch.quickPlay, launch.sameAccountConfirmed, launch.accountUuid);
            return null;
          }
          if (choice === "detach") {
            const inst = this.instance(curId);
            if (inst.signedPack === true || verdict.signed?.block?.kind === "signer_revoked") {
              await packSignedIpc.unsubscribeSigned(curId, true);
              if (this.disposed) return null;
              const afterDetachId = currentId();
              this.modsChanged(afterDetachId);
              invalidateResources(signedStatusKey(afterDetachId));
              invalidateResources(modpackSyncStatusKey(afterDetachId));
              this.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, afterDetachId) }));
              await this.fetchInstances();
              this.pushToast("success", SIGNED_NOTICE_COPY.unsubscribed.title, SIGNED_NOTICE_COPY.unsubscribed.body);
              return null;
            }
            const outcome = await packGateIpc.detachModpack(curId);
            if (this.disposed) return null;
            const afterDetachId = currentId();
            this.modsChanged(afterDetachId);
            for (const prefix of [MODPACK_VERSIONS_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_UPDATE_RESOURCE]) {
              invalidateResources(`${prefix}:${afterDetachId}`);
            }
            this.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, afterDetachId) }));
            await this.fetchInstances();
            this.pushToast("success", PACK_GATE_COPY.detached.title, PACK_GATE_COPY.detached.body(outcome.disabled));
            return null;
          }
          throw new Error(`门禁卡 ${verdict.kind} 交回了无法处理的选择 ${choice}`);
        } finally {
          releasePending();
        }
      }
    }
  }

  /**
   * 启动拦截里与别的局无关的拒绝，能往下走为 null。拦截链里判一次；失败通知上的重试、同号确认之后再走拦截链时都会
   * 重新判：通知留着或确认框开着的工夫实例可能开始重装，或被重扫成修不好。
   */
  private launchRefusal(inst: InstanceSummary, quickPlay: launchIpc.QuickPlayArg | null): string | null {
    if (inst.status === "installing") return LAUNCH_COPY.stillInstalling;
    if (inst.status !== "broken") return null;
    // 入口都按原因禁用了修复并启动，还走到这里的是边角路径：失败通知上的重试点下去时实例已重扫成修不好、补全完成后
    // 接着启动时仍修不好。排上补全也只会被后端拒，不排任务，与「修复实例」一样把原因交给调用方的错误处理。
    // 排在直达之前，直达的重试也走到这里
    const refusal = repairRefusal(inst);
    if (refusal !== null) return refusal;
    // 修复完成后的自动启动是普通启动，带不上直达目标：入口按损坏禁用直达。直达失败后点重试、实例已重扫成修得好的
    // 损坏时会走到这里，报给玩家的是先修复，标题沿用调用方的启动失败
    return quickPlay !== null ? LAUNCH_COPY.needsRepair : null;
  }

  /**
   * offlineFallback：失败卡上的「以离线方式进单人」，这一局不刷新登录；能否放行由后端凭它记下的上一次失败判定。
   * skipPreLaunch：失败卡上的「本次跳过」，这一局不执行实例的启动前命令。
   */
  private async startLaunch(
    instanceId: string,
    account: Account,
    quickPlay: launchIpc.QuickPlayArg | null,
    offlineFallback: boolean,
    skipPreLaunch: boolean,
  ): Promise<void> {
    const taskId = freshId("launch");
    // 会话在调 IPC 之前建好：launch_game 返回前推来的阶段、启动器提醒与游戏输出都按这个会话 id 落进这一局
    const session = startSession(instanceId, taskId, account, Date.now(), quickPlay);
    // 不动 launchPrompt：别处在后台接着开的另一局（登录后、补全后）不该收走此刻开着的同号确认
    this.set((raw) => ({ sessions: withSession(raw.sessions, session) }));
    if (this.raw.settings !== null && this.raw.settings.selectedVersion !== instanceId) {
      this.background(ACTION_ERROR.selectInstance, this.actions.selectInstance(instanceId));
    }
    // 启动的结局（失败码、取消）是会话状态的一部分，不是异常：在这里转成会话；其余错误拿掉这一局的乐观会话后原样抛出
    await launchIpc.launchGame({ taskId, versionId: instanceId, accountUuid: account.uuid, offlineName: null, offlineFallback, skipPreLaunch, quickPlay }).then(
      (launched) => {
        this.updateSession(taskId, (s) => sessionLaunched(s, taskId, Date.now()));
        // 启动途中自动下载的托管运行时不经过 Java 任务，本机 Java 列表要在这里失效
        invalidateResources("java");
        if (launched.offline) {
          const copy = TOAST_COPY.offlineLaunched(instanceId);
          this.pushToast("info", copy.title, copy.body);
        }
        // 缺的文件波及整局游戏时要说出来：满屏方块、没有声音看上去像游戏或整合包坏了，只写在启动日志里玩家找不到
        if (launched.asset_effects !== undefined) {
          const copy = TOAST_COPY.assetsMissingInGame(instanceId, launched.asset_effects);
          this.pushToast("warning", copy.title, copy.body);
        }
      },
      (error: unknown) => {
        this.net.reportFailure(error);
        this.rescanHeld(instanceId);
        // 失败与取消也写下了这一局的结局，日志页的对局列表与最近一次启动的日志都要重读
        invalidateResources(`log:${instanceId}`);
        const s = sessionById(this.raw, taskId);
        if (s === null) throw error;
        if (isCancelled(error)) {
          this.updateSession(taskId, (cur) => sessionCancelled(cur, taskId, Date.now()));
          return;
        }
        if (isIpcError(error) && isFailureCode(error.code)) {
          this.failLaunch(s, error.code, error.detail);
          return;
        }
        // 登录已失效而被拒绝降级：失败卡改给「重新登录」；其余拒绝原因（离线账户、启动器重开后不记得上次的失败）交给外层
        const refusal = offlineFallback ? launchIpc.offlineFallbackRefusal(error) : null;
        if (refusal !== null && refusal.reason === "relogin_required") {
          this.failLaunch(s, "account_relogin", { account: refusal.account });
          return;
        }
        this.removeSession(taskId);
        // 直达的存档已被移走：入口手里的存档列表过时了，重读一遍，免得那一行留着让人再点
        if (quickPlay !== null && quickPlay.kind === "singleplayer" && isIpcError(error) && error.code === launchIpc.WORLD_NOT_FOUND_CODE) {
          invalidateResources(`content:${instanceId}`);
        }
        // 版本文件是在启动器之外没的：列表还当它完好，重扫之后入口才换成「修复并启动」，不然玩家只能对着通知一遍遍点启动
        if (isIpcError(error) && error.code === launchIpc.VERSION_NOT_INSTALLED_CODE) {
          this.background(ACTION_ERROR.refreshInstances, this.fetchInstances());
        }
        throw error;
      },
    );
  }

  /** 失败横幅的主按钮正是刚做完的这件事（done），横幅再留着就是过时的话。这件事管不到的失败（账户、网络）下次启动还会撞上，留着。 */
  private dismissRepairedFailure(id: string, done: readonly FailureFixKind[]): void {
    const s = sessionOf(this.raw, id);
    if (s === null || s.phase !== "failed" || s.failure === null) return;
    const { fix } = failureCopy(s.failure.code, s.failure.params, { accountName: s.accountName, accountKind: s.accountKind, javaPinned: false });
    if (done.includes(fix.kind)) this.removeSession(s.taskId);
  }

  private failLaunch(s: SessionState, code: FailureCode, detail: unknown): void {
    const params: Record<string, string | number> = {};
    if (typeof detail === "object" && detail !== null) {
      for (const [key, value] of Object.entries(detail as Record<string, unknown>)) {
        if (typeof value === "string" || typeof value === "number") params[key] = value;
        // 文件没备齐、进程起不来的原因带着种类与参数，在这里按界面语言写成字符串
        else if (typeof value === "object" && value !== null && "kind" in value) params[key] = launchCauseText(value as LaunchCauseDto);
      }
    }
    const failed = sessionFailed(s, s.taskId, { code, params }, Date.now());
    this.updateSession(s.taskId, () => failed);
    // 通知的操作是修复动作的第一个按钮。javaPinned 只影响第二个按钮，这里不读实例设置
    const copy = failureCopy(code, params, { accountName: s.accountName, accountKind: s.accountKind, javaPinned: false });
    const action = instanceAction(failed.instanceId, (instanceId) => ({ label: failureToastLabel(copy.fix), ...this.fixTarget({ ...failed, instanceId }, copy.fix.kind) }));
    this.pushToast("error", TOAST_COPY.launchFailed(s.instanceId), copy.title, action);
  }

  /** 启动失败的修复动作落到哪里：导航类给路由，命令类给要执行的函数。失败通知与启动入口共用这一份映射。 */
  private fixTarget(s: SessionState, kind: FailureFixKind): FailureFixTarget {
    const instanceId = s.instanceId;
    switch (kind) {
      case "retry": {
        // 重试、改为自动选择 Java 后立即重启、重新登录后继续，都是同一次启动再来一遍，直达目标一起带上；
        // 下载 Java 后的自动启动挂在下载任务上，按普通启动继续
        const quickPlay = s.quickPlay;
        return { run: () => this.requestLaunch(instanceId, quickPlay), errorTitle: ACTION_ERROR.launch(instanceId) };
      }
      case "repair":
        return {
          run: async () => {
            // 启动失败后会重扫，实例此刻可能已是补全修不好的：排上也会被后端拒，不排任务，把原因报出来
            const refusal = repairRefusal(this.instance(instanceId));
            if (refusal !== null) throw new Error(refusal);
            await this.actions.repairInstance(instanceId);
          },
          errorTitle: ACTION_ERROR.repair,
        };
      case "reinstall_loader":
        return { run: () => this.actions.repairInstance(instanceId, { reinstallLoader: true }), errorTitle: ACTION_ERROR.reinstallLoader };
      case "download_java": {
        const major = s.failure === null ? undefined : s.failure.params.major;
        if (typeof major !== "number") throw new Error("java_missing 缺少 major");
        return { run: () => this.actions.installJava(major, { launchAfter: instanceId }), errorTitle: ACTION_ERROR.installJava };
      }
      case "auto_java": {
        const quickPlay = s.quickPlay;
        return {
          run: async () => {
            await this.actions.updateInstanceSettings(instanceId, { java: JAVA_AUTO });
            await this.requestLaunch(instanceId, quickPlay);
          },
          errorTitle: ACTION_ERROR.launch(instanceId),
        };
      }
      case "auto_default_java": {
        const quickPlay = s.quickPlay;
        return {
          run: async () => {
            await this.actions.updateSettings({ defaultJava: JAVA_AUTO });
            await this.requestLaunch(instanceId, quickPlay);
          },
          errorTitle: ACTION_ERROR.launch(instanceId),
        };
      }
      case "relogin": {
        const accountUuid = s.accountUuid;
        const quickPlay = s.quickPlay;
        return { run: () => this.actions.relogin(accountUuid, { kind: "launch", instanceId, quickPlay }), errorTitle: ACTION_ERROR.relogin };
      }
      case "launch_offline_once": {
        const accountUuid = s.accountUuid;
        return {
          // 用失败的那一局的账户，不看此刻的当前账户：降级判据是这个账户上一次的失败
          run: async () => {
            if (activeSession(this.raw, instanceId) !== null) return;
            const inst = this.instance(instanceId);
            if (inst.status === "installing") throw new Error(LAUNCH_COPY.stillInstalling);
            if (inst.status === "broken") {
              // 失败通知留着时实例可能已被重扫成损坏：以离线方式进单人带不上补全，修不好的说为什么修不好，修得好的叫玩家先修复
              const refusal = repairRefusal(inst);
              throw new Error(refusal === null ? LAUNCH_COPY.needsRepair : refusal);
            }
            // 失败通知会一直留着，点下去时别的局可能正在加载或占着同一个工作目录。不走拦截链，所以在这里按同一条准入规则判；
            // 也不弹同号确认：离线令牌只能进单人，不会与另一局在服务器上互相顶下线
            const admission = launchAdmission(this.getState(), inst);
            if (admission !== null) throw new Error(LAUNCH_COPY.admission(admission));
            const account = this.raw.accounts.find((a) => a.uuid === accountUuid);
            if (account === undefined) throw new Error(`账户 ${accountUuid} 不存在`);
            // 以离线方式进单人只能玩单人：失败的那一局是直达存档时照旧直达那个存档，直达服务器的目标丢掉，进标题画面
            const quickPlay = s.quickPlay !== null && s.quickPlay.kind === "singleplayer" ? s.quickPlay : null;
            await this.startLaunch(instanceId, account, quickPlay, true, false);
          },
          errorTitle: ACTION_ERROR.launch(instanceId),
        };
      }
      case "skip_pre_launch_once": {
        const quickPlay = s.quickPlay;
        return { run: () => this.launchSkippingPreLaunch(instanceId, quickPlay, false), errorTitle: ACTION_ERROR.launch(instanceId) };
      }
      case "open_game_dir":
        return { run: () => this.actions.openFolder("game_dir"), errorTitle: ACTION_ERROR.openFolder };
      case "open_logs":
        return { to: { page: "instance", id: instanceId, tab: "logs" } };
      case "pick_java":
        return { to: { page: "instance", id: instanceId, tab: "settings" } };
      case "open_client_id_settings":
        // client_id 在常规分区的高级卡片里
        return { to: { page: "settings", section: "general" } };
      case "rename_instance":
        return { to: { page: "instance", id: instanceId, tab: "overview", open: "rename" } };
      case "change_game_dir":
        return { to: { page: "settings", section: "game" } };
    }
  }

  // ---------------------------------------------------------------- 动作

  private createActions(): LauncherActions {
    const store = this;
    const actions: LauncherActions = {
      toast(tone, title, body, opts) {
        return store.pushToast(tone, title, body, opts?.action);
      },
      dismissToast(id) {
        store.set({ toasts: dismissToast(store.raw.toasts, id) });
      },
      pauseToasts(reason) {
        store.set({ toasts: pauseToasts(store.raw.toasts, reason, Date.now()) });
      },
      resumeToasts(reason) {
        store.set({ toasts: resumeToasts(store.raw.toasts, reason, Date.now()) });
      },

      // ---- 账户与登录
      async selectAccount(uuid) {
        await accountsIpc.setCurrentAccount(uuid);
        await store.fetchAccounts();
      },
      async removeAccount(uuid) {
        const account = store.raw.accounts.find((a) => a.uuid === uuid);
        if (account === undefined) throw new Error(`账户 ${uuid} 不存在`);
        await accountsIpc.removeAccount(uuid);
        await store.fetchAccounts();
        store.pushToast("info", TOAST_COPY.accountDeleted(account.name));
      },
      async refreshAccount(uuid) {
        const outcome = await accountsIpc.refreshAccount(uuid).then(
          () => "refreshed" as const,
          (error: unknown) => {
            if (isIpcError(error) && error.code === RELOGIN_REQUIRED_CODE) return "expired" as const;
            if (isIpcError(error) && error.code === APP_NOT_APPROVED_CODE) return "not_approved" as const;
            if (isIpcError(error) && error.code === MSA_CLIENT_ID_MISSING_CODE) return "no_client_id" as const;
            throw error;
          },
        );
        await store.fetchAccounts();
        if (outcome === "refreshed") invalidateResources(`skin:${uuid}`);
        // 通用错误通知只有后端原文，玩家看不到换 client_id 的入口
        if (outcome === "not_approved") store.pushToast("error", APP_NOT_APPROVED.title, APP_NOT_APPROVED.toastBody, { label: APP_NOT_APPROVED.fixLabel, to: { page: "settings", section: "general" } });
        if (outcome === "no_client_id") store.pushToast("error", MSA_CLIENT_ID_MISSING.title, MSA_CLIENT_ID_MISSING.toastBody, { label: MSA_CLIENT_ID_MISSING.fixLabel, to: { page: "settings", section: "general" } });
        return outcome;
      },
      async addOfflineAccount(name) {
        const check = validateOfflineName(name, store.raw.accounts.map((a) => a.name));
        if (check.level === "error") throw new Error(check.message);
        const account = accountFromDto(await accountsIpc.createOfflineAccount(name));
        await store.fetchAccounts();
        store.afterAccountAdded("offline", store.loginIntent("offline"), { title: TOAST_COPY.offlineAdded(account.name) });
        return account;
      },
      async openLogin(kind, intent = MANUAL_LOGIN) {
        if (kind === "microsoft") return actions.startMicrosoftLogin(intent);
        // 从设备码弹窗换到别的登录方式（「改用离线账户」）：先停掉后端还在轮询的微软登录
        if (store.raw.login !== null && store.raw.login.kind === "microsoft") await actions.closeMicrosoftLogin();
        if (kind === "offline") store.set({ login: { kind, intent } });
        else store.set({ login: { kind, intent, prefill: null, dropped: null } });
      },
      async openAuthlibServer(serverUrl) {
        if (store.raw.login !== null && store.raw.login.kind === "microsoft") await actions.closeMicrosoftLogin();
        store.set({ login: { kind: "authlib", intent: MANUAL_LOGIN, prefill: null, dropped: serverUrl } });
      },
      async closeLogin() {
        const login = store.raw.login;
        if (login !== null && login.kind === "microsoft") return actions.closeMicrosoftLogin();
        store.set({ login: null });
      },
      async startMicrosoftLogin(intent = MANUAL_LOGIN) {
        const gen = ++store.loginGen;
        store.clearDeviceTimer();
        store.set({ login: { kind: "microsoft", intent, device: { status: "requesting", startedAt: Date.now() } } });
        store.deviceTimer = setTimeout(() => {
          store.deviceTimer = null;
          const login = store.raw.login;
          if (gen !== store.loginGen || login === null || login.kind !== "microsoft" || login.device.status !== "requesting") return;
          // 让这一次登录作废，再请后端停掉它：它随后以 cancelled 返回时按过期的一代丢弃
          store.loginGen += 1;
          store.set({
            login: {
              ...login,
              device: { status: "failed", code: DEVICE_CODE_TIMEOUT_CODE, message: `${DEVICE_CODE_FETCH_TIMEOUT_MS / 1000} 秒内未收到代码`, detail: null },
            },
          });
          store.background(ACTION_ERROR.cancelLogin, accountsIpc.cancelMicrosoftLogin());
        }, DEVICE_CODE_FETCH_TIMEOUT_MS);
        const existing = new Set(store.raw.accounts.map((a) => a.uuid));
        await accountsIpc.microsoftLogin().then(
          async (dto) => {
            if (gen !== store.loginGen) return;
            store.clearDeviceTimer();
            const account = accountFromDto(dto);
            await store.fetchAccounts();
            invalidateResources(`skin:${account.uuid}`);
            const login = store.raw.login;
            if (gen !== store.loginGen || login === null || login.kind !== "microsoft") return;
            if (login.intent.kind === "launch") {
              store.afterAccountAdded("microsoft", login.intent, { title: TOAST_COPY.loggedIn(account.name) });
              return;
            }
            store.set({ login: { ...login, device: { status: "success", account, updated: existing.has(account.uuid) } } });
          },
          (error: unknown) => {
            if (gen !== store.loginGen) return;
            store.clearDeviceTimer();
            store.net.reportFailure(error);
            if (isCancelled(error)) {
              store.set({ login: null });
              return;
            }
            const login = store.raw.login;
            if (login === null || login.kind !== "microsoft") throw error;
            const failed: DeviceLogin = isIpcError(error)
              ? { status: "failed", code: error.code, message: error.message, detail: error.detail }
              : { status: "failed", code: "unknown", message: describeError(error), detail: null };
            store.set({ login: { ...login, device: failed } });
          },
        );
      },
      async closeMicrosoftLogin() {
        const login = store.raw.login;
        store.loginGen += 1;
        store.clearDeviceTimer();
        store.set({ login: null });
        const pending = login !== null && login.kind === "microsoft" && (login.device.status === "requesting" || login.device.status === "waiting");
        if (pending) await accountsIpc.cancelMicrosoftLogin();
      },
      async probeAuthServer(url) {
        return authServerFromDto(await accountsIpc.probeAuthServer(url));
      },
      async authlibLogin(serverUrl, username, password) {
        const result = await accountsIpc.authlibLogin(serverUrl, username, password);
        if (result.status === "select_profile") {
          return { status: "select_profile", pendingId: result.pending_id, serverName: result.server_name, profiles: result.profiles.map(authlibProfileFromDto) };
        }
        const account = accountFromDto(result.account);
        await store.fetchAccounts();
        store.afterAuthlib(account);
        return { status: "logged_in", account };
      },
      async selectAuthlibProfile(pendingId, profileUuid) {
        const account = accountFromDto(await accountsIpc.selectAuthlibProfile(pendingId, profileUuid));
        await store.fetchAccounts();
        store.afterAuthlib(account);
        return account;
      },
      async relogin(accountUuid, intent) {
        const account = store.raw.accounts.find((a) => a.uuid === accountUuid);
        if (account === undefined) throw new Error(`账户 ${accountUuid} 不存在`);
        if (account.kind === "microsoft") return actions.startMicrosoftLogin(intent);
        if (account.kind === "authlib") {
          if (account.serverUrl === null || account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少验证服务器`);
          store.set({ login: { kind: "authlib", intent, prefill: { serverUrl: account.serverUrl, serverName: account.authServer, username: account.username }, dropped: null } });
          return;
        }
        throw new Error("离线账户没有登录状态，不需要重新登录");
      },

      // ---- 实例
      async selectInstance(id) {
        // 已经是当前实例时不再写配置（新建实例入队时已设过，新建流程收尾可能再设一次）
        if (store.raw.settings !== null && store.raw.settings.selectedVersion === id) return;
        const readsIssued = store.settingsIssued;
        await configIpc.updateConfig({ selectedVersion: id });
        store.selectionWrite = { id, readsIssued };
        store.set((raw) => ({ settings: raw.settings === null ? null : { ...raw.settings, selectedVersion: id } }));
      },
      togglePin(id) {
        return store.queueSidebarPins(async () => {
          // 侧栏显示的固定项含安装中自动固定的新实例，上限按显示的算
          const shown = store.getState().sidebarPins;
          if (!shown.includes(id) && shown.length >= SIDEBAR_PIN_LIMIT) {
            store.pushToast("warning", TOAST_COPY.pinLimit);
            return;
          }
          const creation = store.creationOf(id);
          if (creation !== null) {
            // 还在安装的新实例后端不认，只改它装好后要不要固定
            store.set((raw) => ({ taskMeta: { ...raw.taskMeta, [creation.taskId]: { ...creation.meta, autoPin: !shown.includes(id) } } }));
            // 配置里留着同名的旧固定、半成品目录建好后又被读回固定列表：取消固定还得从列表里去掉，否则它照旧显示、装好后照旧固定。
            // 先改打算再写：写入回来之前它靠固定列表留在原位，不会先跳到末尾
            if (!store.raw.pins.includes(id)) return;
          }
          const pins = store.raw.pins;
          const next = pins.includes(id) ? pins.filter((p) => p !== id) : [...pins, id];
          await store.writePins(next);
        });
      },
      setSidebarPins(ids) {
        return store.queueSidebarPins(async () => {
          // 安装中自动固定的新实例总排在末尾，不写进固定列表（装好后才写）
          const persisted = ids.filter((id) => store.pendingCreate(id) === null);
          const before = store.raw.pins;
          store.set({ pins: persisted });
          // 拖动排序先乐观改顺序；写入失败恢复原顺序后把错误原样交给外层
          try {
            await store.writePins(persisted);
          } catch (error) {
            store.set({ pins: before });
            throw error;
          }
        });
      },
      async createInstance(spec) {
        const nameError = instanceNameError(spec.name, store.instanceIds());
        if (nameError !== null) throw new Error(nameError);
        if (spec.loader !== "vanilla" && spec.loaderVersion === null) throw new Error(`${spec.loader} 实例需要加载器版本`);
        const loader = spec.loader === "vanilla" ? null : spec.loader;
        const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
        const useTemplate = spec.useTemplate === true;
        const starter = spec.starterMods === undefined ? [] : spec.starterMods;
        const optifine = spec.optifine === undefined ? null : spec.optifine;
        if (optifine !== null && spec.loader !== "vanilla" && spec.loader !== "forge") throw new Error(`OptiFine 不能与 ${spec.loader} 一起安装`);
        const task = store.enqueue(
          {
            kind: "game",
            title: TASK_TEXT.createTitle(spec.mcVersion, spec.loader, spec.loaderVersion, optifine),
            detail: TASK_TEXT.createDetail(spec.name),
            instanceId: spec.name,
            spec: {
              command: "install_version",
              // 不装 OptiFine 时不写这个键，命令参数与之前的版本一样
              args: { id: spec.mcVersion, loader, loaderVersion: loader === null ? null : spec.loaderVersion, targetName: spec.name, useTemplate, ...starterArgs(starter), ...(optifine === null ? {} : { optifine }) },
            },
          },
          { type: "create", name: spec.name, mcVersion: spec.mcVersion, loader: spec.loader, loaderVersion: spec.loaderVersion, optifine, cover: spec.cover, autoPin, starter },
          spec.name,
        );
        // 新实例即成为当前实例：主页「继续游玩」显示它的安装进度
        if (task !== null) await actions.selectInstance(spec.name);
        return spec.name;
      },
      async installModpack(spec) {
        const nameError = instanceNameError(spec.name, store.instanceIds());
        if (nameError !== null) throw new Error(nameError);
        const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
        const expectedPackHash = spec.expectedPackHash ?? null;
        const followAfter = spec.followAfter ?? null;
        store.enqueue(
          {
            kind: "modpack",
            title: TASK_TEXT.modpackTitle(spec.packName),
            detail: TASK_TEXT.modpackDetail(spec.packVersion, spec.modCount),
            instanceId: spec.name,
            spec: {
              command: "install_modpack",
              args: {
                source: spec.source,
                name: spec.name,
                excludedOptional: [...spec.excludedOptional],
                ...(expectedPackHash === null ? {} : { expectedPackHash }),
              },
            },
          },
          {
            type: "modpack",
            name: spec.name,
            cover: spec.cover,
            modCount: spec.modCount,
            mcVersion: spec.mcVersion,
            loader: spec.loader,
            loaderVersion: spec.loaderVersion,
            autoPin,
            followAfter,
          },
          spec.packName,
        );
        return spec.name;
      },
      async subscribeSignedPack(spec) {
        const nameError = instanceNameError(spec.name, store.instanceIds());
        if (nameError !== null) throw new Error(nameError);
        const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
        // 任务种类沿用 modpack：任务日志按封闭集合校验种类，新种类会让旧版本整份读不了日志
        store.enqueue(
          {
            kind: "modpack",
            title: TASK_TEXT.subscribeTitle(spec.packName),
            detail: TASK_TEXT.modpackDetail(spec.packVersion, null),
            instanceId: spec.name,
            spec: {
              command: SUBSCRIBE_SIGNED_COMMAND,
              args: { link: spec.link, digest: spec.digest, name: spec.name, groups: [...spec.groups], pinServers: [...spec.pinServers], mode: spec.mode },
            },
          },
          { type: "modpack", name: spec.name, cover: null, modCount: null, mcVersion: spec.mcVersion, loader: spec.loader, loaderVersion: spec.loaderVersion, autoPin },
          spec.packName,
        );
        return spec.name;
      },
      async exportModpack(id, options) {
        const inst = store.instance(id);
        const spec = { command: "export_modpack", args: { id, options } };
        const task = store.enqueue(
          { kind: "modpack_export", title: TASK_TEXT.exportTitle(options.name), detail: TASK_TEXT.exportDetail(options.version, inst.name), instanceId: id, spec },
          { type: "export", name: options.name },
          options.name,
        );
        if (task === null) {
          // 同一份导出（同实例、同参数、同位置）已在队列里：入队已经提示过，交回那个任务
          const existing = findDuplicate(store.raw.tasks, spec);
          if (existing === undefined) throw new Error(`导出「${options.name}」没有入队，队列里也没有同样的任务`);
          return existing.id;
        }
        const copy = TASK_TOAST.exportStarted(options.name);
        store.pushToast("info", copy.title, copy.body);
        return task.id;
      },
      async moveInstance(id, source, target, targetName) {
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const title = TASK_TEXT.moveTitle(id);
        const spec = { command: MOVE_TASK_COMMAND, args: { id, source, target } };
        const task = store.enqueue({ kind: "instance_move", title, detail: TASK_TEXT.moveDetail(targetName, target), instanceId: id, spec }, { type: "move", instanceId: id }, title);
        if (task === null) {
          const existing = findDuplicate(store.raw.tasks, spec);
          if (existing === undefined) throw new Error(`${title}没有入队，队列里也没有同样的任务`);
          return existing.id;
        }
        const copy = TASK_TOAST.moveStarted(id);
        store.pushToast("info", copy.title, copy.body);
        return task.id;
      },
      async cloneInstance(id, newName) {
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const task = store.enqueueClone(id, newName);
        if (task.fresh) {
          const copy = TASK_TOAST.cloneStarted(id);
          store.pushToast("info", copy.title, copy.body);
        }
        return task.id;
      },
      async upgradeInstance(plan) {
        const target = plan.cloneAs === null ? plan.id : plan.cloneAs;
        // 就地升级与复制都与运行中的游戏互斥
        if (store.sessionActiveFor(plan.id)) throw new Error(STATE_ERROR_COPY.gameRunning(plan.id));
        // 在副本上升级：复制排在前面，升级挂在副本名上，等复制做完才开工（见 tasks 的 excludes）；原实例的存档就是备份
        if (plan.cloneAs !== null) store.enqueueClone(plan.id, plan.cloneAs);
        const loader: LoaderKind = plan.target.loader === null ? "vanilla" : plan.target.loader;
        const adding = addsLoader(store.instance(plan.id), plan);
        const title = adding ? TASK_TEXT.addLoaderTitle(target, LOADER_NAME[loader]) : TASK_TEXT.upgradeTitle(target);
        const detail = adding ? TASK_TEXT.addLoaderDetail(plan.target.mc_version, loader, plan.target.loader_version) : TASK_TEXT.upgradeDetail(plan.target.mc_version, loader, plan.target.loader_version);
        const spec = {
          command: UPGRADE_TASK_COMMAND,
          args: {
            id: target,
            target: plan.target,
            migrations: plan.migrations,
            disable: plan.disable,
            backupWorlds: plan.cloneAs === null && plan.carryWorlds === null,
            ...(plan.carryWorlds === null ? {} : { carryWorlds: plan.carryWorlds }),
            // 后端不读。改名时重写标题、任务行挑类别都只看命令与参数（从任务日志恢复的任务也一样），靠它认出这是安装加载器
            ...(adding ? { addLoader: true } : {}),
          },
        };
        const task = store.enqueue(
          { kind: "instance_upgrade", title, detail, instanceId: target, spec },
          { type: "upgrade", instanceId: target, mcVersion: plan.target.mc_version, loader, loaderVersion: plan.target.loader_version },
          title,
        );
        if (task === null) {
          const existing = findDuplicate(store.raw.tasks, spec);
          if (existing === undefined) throw new Error(`${title}没有入队，队列里也没有同样的任务`);
          return existing.id;
        }
        const copy = adding ? TASK_TOAST.loaderStarted(target, LOADER_NAME[loader]) : TASK_TOAST.upgradeStarted(target);
        store.pushToast("info", copy.title, copy.body);
        return task.id;
      },
      async revertUpgrade(id) {
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const outcome = await revertInstanceUpgrade(id).catch((error: unknown) => {
          // 回滚停在中途时可能已退回了一部分，按盘上重读
          store.upgradeChanged(id);
          store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
          throw error;
        });
        store.upgradeChanged(id);
        // 回滚已经落盘，之后读不出来不是回滚失败：照成功返回，读取的失败按刷新失败另发通知
        await store.fetchInstances().catch((error: unknown) => store.report(ACTION_ERROR.refreshInstances, error));
        return outcome;
      },
      async previewInstanceDeletion(id) {
        return instancesIpc.previewInstanceDeletion(id);
      },
      async deleteInstance(id, worldCount) {
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        store.cancelPackCheck(id);
        cancelPackGateFor(id);
        store.packGatePending.delete(id);
        // 取消排队中的新建任务后占位项随之消失，先记下它是不是占位
        const placeholder = store.instance(id).placeholder;
        const doomed = store.raw.tasks.filter((t) => isActiveTask(t) && t.instanceId === id).map((t) => t.id);
        for (const taskId of doomed) store.discardLanding.add(taskId);
        let lagged: IpcError | null = null;
        try {
          await store.cancelInstanceTasks(id);
          // 占位实例的取消没赶上时（安装在宽限期内做完，或取消到达前就失败、留下了未完成的目录），实例已经在盘上，
          // 照样要删；赶上了的，后端已经删掉半成品。重扫一次按盘上的实际情况定
          if (placeholder) await store.fetchInstances();
          if (!placeholder || store.raw.scanned.some((i) => i.id === id)) {
            lagged = await instancesIpc.deleteInstance(id).then(
              () => null,
              (err: unknown) => playRecordsLag(err),
            );
          }
        } finally {
          for (const taskId of doomed) store.discardLanding.delete(taskId);
        }
        const ended = sessionOf(store.raw, id);
        if (ended !== null) store.removeSession(ended.taskId);
        store.cancelPackCheck(id);
        cancelPackGateFor(id);
        store.packGatePending.delete(id);
        store.set((raw) => ({ toasts: detachToasts(raw.toasts, id), packEntryHints: omitRecordKey(raw.packEntryHints, id) }));
        // 之后在这个目录里再建同名实例，不能挂上旧实例的排查结论
        forgetBisectOutcome(store.currentGameDir(), id);
        await Promise.all([store.fetchInstances(), store.fetchPins(), store.fetchSettings()]);
        for (const prefix of INSTANCE_SCOPED_RESOURCES) invalidateResources(`${prefix}:${id}`);
        // 后端随删除清掉了它的游玩记录，日历与洞察不能还算着它；记住它的固定服务器也一并忘掉了
        invalidateResources("play-stats");
        invalidateResources("servers");
        const copy = TOAST_COPY.instanceDeleted(id, worldCount);
        store.pushToast("info", copy.title, copy.body);
        if (lagged !== null) store.playRecordsLagged(id, lagged);
      },
      async renameInstance(id, name) {
        const nameError = instanceNameError(name, store.instanceIds(), id, store.nameOnJavaPath(id));
        if (nameError !== null) throw new Error(nameError);
        // 后端按此刻的快照改名：等它期间切换了目录，迁移也照这一刻的目录来
        const dir = store.currentGameDir();
        const { newId, lagged } = await instancesIpc.renameInstance(id, name).then(
          (outcome): { newId: string; lagged: IpcError | null } => ({ newId: outcome.id, lagged: null }),
          (err: unknown) => {
            const lag = renameLag(err);
            return { newId: renamedTo(lag), lagged: lag };
          },
        );
        store.instanceIdTaken(newId);
        // 游玩记录已迁到新名字下（没跟上的由后端在下一次读时补上）：主页日历按旧 id 找不到实例，会把改了名的说成已删除。
        // 记住它的固定服务器也跟到了新名字下
        invalidateResources("play-stats");
        invalidateResources("servers");
        store.migrateRenamed(id, newId, dir);
        store.dismissRepairedFailure(newId, ["rename_instance"]);
        // 旧名字下的排查结论不跟过去，也不留给之后同名的新实例
        forgetBisectOutcome(dir, id);
        store.scheduleJournal();
        if (lagged !== null && lagged.code === instancesIpc.WORLD_BACKUPS_NOT_MOVED_ERROR_CODE) store.backupsLagged(newId, lagged);
        else if (lagged !== null) store.playRecordsLagged(newId, lagged);
        // 改名已经落盘，之后读不出来不是改名失败：照成功返回，读取的失败按刷新失败另发通知，不说成没改成
        await Promise.all([store.fetchPins(), store.fetchSettings(), store.fetchInstances()]).catch((error: unknown) =>
          store.report(ACTION_ERROR.refreshInstances, error),
        );
        return newId;
      },
      async updateInstanceSettings(id, patch) {
        const saved = await store.queueInstanceSettings(id, async () => {
          const current = instanceSettingsFromDto(await instancesIpc.getInstanceSettings(id));
          return instanceSettingsFromDto(await instancesIpc.setInstanceSettings(id, instanceSettingsToDto({ ...current, ...patch })));
        });
        invalidateResources(`settings:${id}`);
        if (LISTED_INSTANCE_SETTINGS.some((key) => key in patch)) await store.fetchInstances();
        return saved;
      },
      async updateLaunchHooks(id, patch) {
        const saved = await store.queueInstanceSettings(id, async () => {
          const current = await instancesIpc.getLaunchHooks(id);
          return instancesIpc.setLaunchHooks(id, { ...current, ...patch });
        });
        invalidateResources(`settings:${id}:hooks`);
        return saved;
      },
      async importCoverImage(id, slot, path) {
        // 导入也写实例设置：与设置的读改写交错时，读改写拿导入之前读到的设置写回会冲掉新图的文件名，
        // 后端保存后随即清掉这张不再被引用的新图，所以排进同一条链
        const saved = await store.queueInstanceSettings(id, async () => instanceSettingsFromDto(await instancesIpc.importCoverImage(id, slot, path)));
        invalidateResources(`settings:${id}`);
        await store.fetchInstances();
        return saved;
      },
      async setScreenshotAsCover(id, fileName) {
        // 同 importCoverImage：写的是同一份实例设置，排进同一条读改写链
        const saved = await store.queueInstanceSettings(id, async () => instanceSettingsFromDto(await screenshotsIpc.setScreenshotAsCover(id, fileName)));
        invalidateResources(`settings:${id}`);
        await store.fetchInstances();
        return saved;
      },
      async repairInstance(id, opts = {}) {
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        store.enqueueRepair(id, opts.launchAfter === true, [], opts.reinstallLoader === true);
      },
      async updateModpack(spec) {
        const id = spec.instanceId;
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const pack = thirdPartyPlain(spec.packName, "project_name");
        const title = TASK_TEXT.modpackUpdateTitle(pack);
        const args = { id, versionId: spec.target.versionId, planDigest: spec.planDigest, confirmed: [...spec.confirmed], choices: spec.choices };
        const detail = TASK_TEXT.modpackUpdateDetail(packVersion(spec.fromVersion), packVersion(spec.target.versionNumber), id);
        store.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: UPDATE_MODPACK_COMMAND, args } }, "update");
      },
      async updateSignedPackNow(id, known) {
        return store.runUpdateNow(id, known);
      },
      async rollbackModpack(spec) {
        const id = spec.instanceId;
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const title = TASK_TEXT.modpackRollbackTitle(thirdPartyPlain(spec.packName, "project_name"));
        const args = { id, backupId: spec.backupId, allowUnlisted: spec.allowUnlisted };
        const detail = TASK_TEXT.modpackUpdateDetail(packVersion(spec.fromVersion), packVersion(spec.toVersion), id);
        store.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: ROLLBACK_MODPACK_COMMAND, args } }, "rollback");
      },
      async finishModpackUpdate(spec) {
        const id = spec.instanceId;
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const pack = thirdPartyPlain(spec.packName, "project_name");
        const complete = spec.mode === "complete";
        // 中断的种类一并记进参数（后端不读它）：重启后从任务日志恢复的任务据此认出改用配置，见 metaFromSpec
        const taskSpec = { command: FINISH_MODPACK_UPDATE_COMMAND, args: { id, mode: spec.mode, pendingKind: spec.pendingKind } };
        // 改用配置不换版本：做完的照改用配置说，回到中断前的说成回到改用之前，不说成回滚；详情都只写一版，不写成两端相同的「a → a」
        if (spec.pendingKind === "adopt") {
          const title = complete ? TASK_TEXT.modpackAdoptTitle(pack) : TASK_TEXT.modpackAdoptRevertTitle(pack);
          const detail = TASK_TEXT.modpackAdoptDetail(packVersion(complete ? spec.pendingTo : spec.pendingFrom), id);
          store.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: taskSpec }, complete ? "adopt" : "adopt_revert");
          return;
        }
        const title = complete ? TASK_TEXT.modpackResumeTitle(pack) : TASK_TEXT.modpackRevertTitle(pack);
        // 继续完成是去往中断时的目标，回到中断前的版本是反过来
        const [from, to] = complete ? [spec.pendingFrom, spec.pendingTo] : [spec.pendingTo, spec.pendingFrom];
        const detail = TASK_TEXT.modpackUpdateDetail(packVersion(from), packVersion(to), id);
        // 完成通知与进度同一个说法：中断的是回滚时继续完成算回滚、回到中断前算更新，不知道中断的是哪种时不分方向
        store.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: taskSpec }, finishModpackOp(spec.mode, spec.pendingKind));
      },
      async adoptModpackFiles(spec) {
        const id = spec.instanceId;
        if (store.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
        const title = TASK_TEXT.modpackAdoptTitle(thirdPartyPlain(spec.packName, "project_name"));
        const args = { id, paths: [...spec.paths] };
        const detail = TASK_TEXT.modpackAdoptDetail(packVersion(spec.version), id);
        store.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: ADOPT_MODPACK_FILES_COMMAND, args } }, "adopt");
      },
      async setModpackFollow(id, level) {
        await modpackSyncIpc.setModpackFollowLevel(id, level);
        invalidateResources(modpackSyncStatusKey(id));
      },
      async clearModpackBackups(id) {
        await modpackSyncIpc.clearModpackBackups(id, "all");
        invalidateResources(modpackSyncStatusKey(id));
        store.pushToast("success", MODPACK_SYNC_COPY.cleared);
      },
      async identifyModpackOrigin(id) {
        if (!(await modpackSyncIpc.identifyModpackOrigin(id))) return;
        // 账本与跟随状态都改写过：卡换成可更新的那张时重新读
        invalidateResources(modpackSyncStatusKey(id));
        await store.fetchInstances();
      },
      async saveInstanceAsTemplate(id) {
        await instancesIpc.saveInstanceAsTemplate(id);
        invalidateResources("template");
        const copy = TOAST_COPY.templateSaved(id);
        store.pushToast("success", copy.title, copy.body);
      },
      async clearTemplate() {
        await instancesIpc.clearTemplate();
        invalidateResources("template");
        store.pushToast("info", TOAST_COPY.templateCleared);
      },
      async applyGameSettings(source, targets, parts) {
        try {
          return await gameSettingsIpc.applyGameSettings(source, [...targets], [...parts]);
        } finally {
          invalidateResources(GAME_SETTINGS_BACKUP_KEY);
        }
      },
      async restoreGameSettings(ids) {
        try {
          // 逐个恢复，遇到失败就停下报出来：后面的实例备份还在，仍可在各自的菜单里恢复
          for (const id of ids) await gameSettingsIpc.restoreGameSettings(id);
        } finally {
          invalidateResources(GAME_SETTINGS_BACKUP_KEY);
        }
      },
      async openFolder(target, id = null, world = null) {
        await instancesIpc.openFolder(target, id, world);
      },
      async revealPath(path) {
        await instancesIpc.revealInFolder(path);
      },
      async openExternal(url) {
        const parsed = new URL(url);
        if (parsed.protocol !== "https:" && parsed.protocol !== "http:") throw new Error(`只能打开 http(s) 网址：${url}`);
        // 交给 opener 插件的命令而不是 target="_blank" 的链接：注入脚本接管链接点击时不等结果，打开失败就悄悄没了
        await invoke<void>(OPEN_URL_COMMAND, { url: parsed.href });
      },
      async downloadsFolder() {
        return downloadsFolder();
      },
      async claimBlockedFiles(folder, files) {
        return claimBlockedFiles(folder, files).then(
          (report): ClaimOutcome => {
            // 认领到的可能是整合包本体：之前因为它读不出来的摘要现在读得到了
            if (report.claimed.length > 0) invalidateResources(MODPACK_SUMMARY_RESOURCE);
            return { kind: "report", report };
          },
          (error: unknown): ClaimOutcome => {
            if (isIpcError(error) && error.code === IO_ERROR_CODE) return { kind: "folder_error", message: errorText(error) };
            throw error;
          },
        );
      },
      async claimFromDownloads(files) {
        const report = await claimBlockedFilesFromDownloads(files);
        // 认领到的可能是整合包本体：之前因为它读不出来的摘要现在读得到了
        if (report.claimed.length > 0) invalidateResources(MODPACK_SUMMARY_RESOURCE);
        return report;
      },
      async refreshInstances() {
        await store.fetchInstances();
      },
      async exportDiagnosticBundle(instanceId, dest) {
        // 只读、不改实例：没有要更新的状态，也没有要失效的缓存
        const outcome = await exportDiagnosticBundle(instanceId, dest);
        const copy = DIAG_BUNDLE_COPY.exported(outcome.path, outcome.skipped.length);
        store.pushToast("success", copy.title, copy.body, {
          label: TASK_TOAST.revealAction,
          run: () => store.actions.revealPath(outcome.path),
          errorTitle: ACTION_ERROR.revealExport,
        });
      },

      // ---- 启动会话
      async launch(id) {
        await store.requestLaunch(id, null);
      },
      async quickPlay(id, target) {
        await store.requestLaunch(id, target);
      },
      async launchFromShortcut(request) {
        if (request.kind === "invalid") throw new Error(SHORTCUT_COPY.invalid);
        const current = store.currentGameDir();
        if (current === null) throw new Error("还没读到当前的游戏目录，不能办快捷方式的启动请求");
        const gone = () => !store.getState().instances.some((i) => i.id === request.version_id);
        // 几个游戏目录里可以有同名实例：先回到快捷方式记下的那个目录再找实例
        if (!sameGameDir(current, request.game_dir)) {
          if (gameDirInUse(store.getState())) throw new Error(SHORTCUT_COPY.otherDirectoryBusy);
          await store.actions.setGameDirectory(request.game_dir);
          invalidateResources(GAME_DIRS_RESOURCE);
          // 实例已从那个目录删除、改名或移走时切回原来的目录：失效的快捷方式不该换掉玩家当前用的游戏目录
          if (gone()) {
            await store.actions.setGameDirectory(current);
            throw new Error(SHORTCUT_COPY.instanceGone(request.version_id));
          }
        }
        if (gone()) throw new Error(SHORTCUT_COPY.instanceGone(request.version_id));
        await store.requestLaunch(request.version_id, request.quick_play);
      },
      async createDesktopShortcut(id, quickPlay, name) {
        await shortcutsIpc.createDesktopShortcut(id, quickPlay, name);
        store.pushToast("success", SHORTCUT_COPY.created(name));
      },
      async stop(sessionId) {
        const s = sessionById(store.raw, sessionId);
        if (s === null || !isSessionActive(s)) return;
        // 10 s 时限从发出请求起算，覆盖 IPC 本身与之后等待结局的整段
        const ended = store.waitSessionEnd(sessionId);
        const request = (async () => {
          if (!isLoadingPhase(s.phase)) return launchIpc.stopGame(sessionId);
          const wasRunning = await tasksIpc.cancelTask(sessionId);
          // 取消到达时启动刚好完成：此时游戏已在运行，改为结束游戏
          const cur = sessionById(store.raw, sessionId);
          if (!wasRunning && cur !== null && cur.phase === "running") await launchIpc.stopGame(sessionId);
        })();
        await Promise.all([request, ended]);
      },
      dismissSession(sessionId) {
        const s = sessionById(store.raw, sessionId);
        if (s === null || isSessionActive(s)) return;
        store.removeSession(sessionId);
      },
      async resolveLaunchPrompt(accept) {
        const prompt = store.raw.launchPrompt;
        if (prompt === null) return;
        store.set({ launchPrompt: null });
        if (!accept) return;
        // 确认框开着的工夫别的局可能开始加载、实例可能开始重装：整条拦截链再走一遍，只跳过已经答过的同号这一步
        if (prompt.skipPreLaunch) await store.launchSkippingPreLaunch(prompt.instanceId, prompt.quickPlay, true);
        else await store.requestLaunch(prompt.instanceId, prompt.quickPlay, true);
      },
      async skipPackCheck(id) {
        await store.skipPackCheck(id);
      },
      cancelPackCheck(id) {
        store.cancelPackCheck(id);
      },
      failureFix(sessionId, kind) {
        const s = sessionById(store.raw, sessionId);
        if (s === null || s.phase !== "failed") throw new Error(`会话 ${sessionId} 不是启动失败的会话`);
        return store.fixTarget(s, kind);
      },

      // ---- Mod 与资源
      async toggleMod(instanceId, fileName, enabled) {
        store.assertModsEditable(instanceId);
        await modsIpc.setModEnabled(instanceId, fileName, enabled);
        invalidateResources(`mods:${instanceId}`);
      },
      async updateMod(instanceId, fileName) {
        store.assertModsEditable(instanceId);
        const candidate = (await modsIpc.checkUpdates(instanceId)).candidates.find((c) => c.file_name === fileName);
        if (candidate === undefined) throw new Error(`${fileName} 没有可用的更新`);
        store.enqueueUpdate(instanceId, candidate);
      },
      async toggleMods(instanceId, fileNames, enabled) {
        store.assertModsEditable(instanceId);
        const results = await modsIpc.setModsEnabled(instanceId, fileNames, enabled);
        invalidateResources(`mods:${instanceId}`);
        const failed = results.flatMap((r) => (r.status === "error" ? [r.error] : []));
        if (failed.length > 0) {
          store.pushToast("warning", TOAST_COPY.modsToggleFailed(failed.length, enabled), batchFailureReason(failed));
          return results;
        }
        if (enabled) store.pushToast("info", TOAST_COPY.modsEnabled(results.length));
        else {
          const copy = TOAST_COPY.modsDisabled(results.length);
          store.pushToast("info", copy.title, copy.body);
        }
        return results;
      },
      async addLocalMods(instanceId, paths) {
        if (paths.length === 0) throw new Error("添加本地 Mod 至少要有一个文件");
        store.assertModsEditable(instanceId);
        let results: modsIpc.LocalModResult[];
        try {
          results = await modsIpc.addLocalMods(instanceId, paths);
        } finally {
          // 落盘之后写历史失败也是整次报错，文件已经在 mods 里：列表、历史与可更新项不能停在动手之前
          store.modsChanged(instanceId);
        }
        await store.fetchInstances();
        const added = results.flatMap((r) => (r.status === "ok" ? [r.file_name] : []));
        const failed = results.flatMap((r) => (r.status === "error" ? [r.error] : []));
        if (failed.length > 0) store.pushToast("warning", TOAST_COPY.modsAddFailed(added.length, failed.length), batchFailureReason(failed));
        else store.pushToast("success", added.length === 1 ? TOAST_COPY.modAdded(added[0]) : TOAST_COPY.modsAdded(added.length));
      },
      async updateAllMods(instanceId, picked) {
        store.assertModsEditable(instanceId);
        let found: readonly modsIpc.UpdateCandidate[];
        if (picked === undefined) {
          found = (await modsIpc.checkUpdates(instanceId)).candidates;
          if (found.length === 0) {
            store.pushToast("info", TOAST_COPY.allModsLatest);
            return;
          }
        } else {
          if (picked.length === 0) throw new Error("更新预览至少要勾选一个 Mod");
          found = picked;
        }
        // 已有更新任务在换的文件这次不排：检查更新照样会报它们，更新预览开着时勾的也可能已经排上了；
        // 两个任务同时换同一个文件和卷宗，后跑的那个按旧文件名再换一遍
        const busy = modFilesBeingUpdated(store.raw.tasks, instanceId);
        const candidates = found.filter((c) => !busy.has(c.file_name));
        if (candidates.length === 0) {
          const only = found.length === 1 ? found[0] : null;
          const subject = only === null ? TASK_TEXT.updateAllTitle(found.length) : only.title === null ? only.file_name : only.title;
          store.pushToast("info", TASK_TOAST.duplicate(subject).title);
          return;
        }
        // 只有一个可更新时就是单个 Mod 的更新，标题与通知写 Mod 名；多个合成一个任务、一条通知
        if (candidates.length === 1) {
          store.enqueueUpdate(instanceId, candidates[0]);
          return;
        }
        store.enqueue(
          {
            kind: "mod",
            title: TASK_TEXT.updateAllTitle(candidates.length),
            detail: TASK_TEXT.updateAllDetail(instanceId),
            instanceId,
            spec: {
              command: "update_mods",
              args: {
                versionId: instanceId,
                items: candidates.map((c) => ({
                  fileName: c.file_name,
                  platform: c.latest.platform,
                  projectId: c.latest.project_id,
                  modVersionId: c.latest.version_id,
                  title: c.title === null ? c.file_name : c.title,
                  fileSize: c.latest.file_size,
                  fromVersionId: c.current_version_id,
                })),
              },
            },
          },
          { type: "updates", instanceId },
          TASK_TEXT.updateAllTitle(candidates.length),
        );
      },
      async removeMod(instanceId, fileName, name) {
        store.assertModsEditable(instanceId);
        await modsIpc.removeMod(instanceId, fileName);
        store.modsChanged(instanceId);
        await store.fetchInstances();
        store.pushToast("info", TOAST_COPY.modRemoved(name));
      },
      async removeMods(instanceId, files) {
        if (files.length === 0) throw new Error("批量移除至少要有一个 Mod");
        store.assertModsEditable(instanceId);
        const failed: IpcError[] = [];
        try {
          for (const file of files) {
            try {
              await modsIpc.removeMod(instanceId, file.fileName);
            } catch (err) {
              if (!isIpcError(err)) throw err;
              failed.push(err);
            }
          }
        } finally {
          // 中途出了意外也已经删掉了前面几个：列表、历史与可更新项不能停在动手之前
          store.modsChanged(instanceId);
        }
        await store.fetchInstances();
        if (failed.length > 0) store.pushToast("warning", TOAST_COPY.modsRemoveFailed(failed.length), batchFailureReason(failed));
        else store.pushToast("info", TOAST_COPY.modsRemoved(files.length));
      },
      async setResourcePacks(instanceId, enabled) {
        try {
          await packsIpc.setResourcePacks(instanceId, enabled);
        } finally {
          // 失败也重读：后端拒绝时列表退回盘上的状态，界面不停在乐观的那一份上
          store.packsChanged(instanceId);
        }
      },
      async selectShader(instanceId, fileName) {
        try {
          await packsIpc.selectShader(instanceId, fileName);
        } finally {
          store.packsChanged(instanceId);
        }
      },
      async removePack(instanceId, kind, fileName) {
        await packsIpc.removePack(instanceId, kind, fileName);
        store.packFilesChanged(instanceId);
        await store.fetchInstances();
        store.pushToast("info", TOAST_COPY.packRemoved(fileName));
      },
      async addLocalPacks(instanceId, paths) {
        if (paths.length === 0) throw new Error("添加本地资源包至少要有一个文件");
        let results: packsIpc.LocalPackResult[];
        try {
          results = await packsIpc.addLocalPacks(instanceId, paths);
        } finally {
          store.packFilesChanged(instanceId);
        }
        await store.fetchInstances();
        const added = results.flatMap((r) => (r.status === "ok" ? [r.file_name] : []));
        const failed = results.flatMap((r) => (r.status === "error" ? [r.error] : []));
        if (failed.length > 0) store.pushToast("warning", TOAST_COPY.packsAddFailed(added.length, failed.length), batchFailureReason(failed));
        else store.pushToast("success", added.length === 1 ? TOAST_COPY.packAdded(added[0]) : TOAST_COPY.packsAdded(added.length));
      },
      async updatePacks(instanceId, origins) {
        const projects = new Map<string, { origin: packsIpc.PackOriginDto; latest: modsIpc.ModVersionInfo }>();
        for (const origin of origins) {
          if (origin.latest === null) throw new Error(`${origin.file_name} 没有可更新到的版本`);
          // 同一工程的几个文件更新到的是同一个版本：后端按设置里指着的认出要换下的旧文件，排一次就够
          const key = packProjectKey(origin.platform, origin.project_id);
          if (!projects.has(key)) projects.set(key, { origin, latest: origin.latest });
        }
        for (const { origin, latest } of projects.values()) store.enqueuePackUpdate(instanceId, origin, latest);
      },
      async repairModDependencies(instanceId, plan) {
        const { targets } = plan;
        if (targets.length === 0) throw new Error("补装计划里没有可重装的要求方");
        store.enqueue(
          {
            kind: "mod",
            title: TASK_TEXT.depRepairTitle,
            detail: TASK_TEXT.depRepairDetail(instanceId, targets.length),
            instanceId,
            spec: {
              command: "install_mods",
              args: {
                versionId: instanceId,
                platform: targets[0].platform,
                projectId: targets[0].project_id,
                depRepair: true,
                items: targets.map((t) => ({
                  platform: t.platform,
                  projectId: t.project_id,
                  modVersionId: t.version_id,
                  title: t.title === null ? t.file_name.replace(/\.jar$/i, "") : t.title,
                  // 主项已装、不再下载，这一项的下载量就是它缺的前置之和
                  fileSize: t.download_bytes,
                })),
              },
            },
          },
          { type: "dep_repair", instanceId, count: targets.length },
          TASK_TEXT.depRepairTitle,
        );
      },
      async setModUpdateHold(instanceId, fileName, name, hold) {
        // 只写卷宗、不碰 jar，所以运行中照常可用；补全在写整个目录，界面已禁用入口，这里是第二道防线
        if (store.instance(instanceId).status === "installing") throw new Error(STATE_ERROR_COPY.completingFiles(instanceId));
        await modsIpc.setModUpdateHold(instanceId, fileName, hold);
        invalidateResources(`mods:${instanceId}`);
        invalidateResources(`mod-updates:${instanceId}`);
        if (hold === null) store.pushToast("info", TOAST_COPY.updateRestored(name));
        else {
          const copy = hold.kind === "pinned" ? TOAST_COPY.versionLocked(name) : TOAST_COPY.updateIgnored(name);
          store.pushToast("info", copy.title, copy.body);
        }
      },
      async setModsLocked(instanceId, targets, locked) {
        if (targets.length === 0) throw new Error("批量锁定或取消锁定至少要有一个 Mod");
        if (store.instance(instanceId).status === "installing") throw new Error(STATE_ERROR_COPY.completingFiles(instanceId));
        const failed: IpcError[] = [];
        try {
          for (const target of targets) {
            try {
              await modsIpc.setModUpdateHold(instanceId, target.fileName, locked ? { kind: "pinned", version_id: target.versionId } : null);
            } catch (err) {
              if (!isIpcError(err)) throw err;
              failed.push(err);
            }
          }
        } finally {
          // 中途出了意外也已经写了前面几个：列表与可更新项不能停在动手之前
          invalidateResources(`mods:${instanceId}`);
          invalidateResources(`mod-updates:${instanceId}`);
        }
        if (failed.length > 0) {
          const title = locked ? TOAST_COPY.modsLockFailed(failed.length) : TOAST_COPY.modsUnlockFailed(failed.length);
          store.pushToast("warning", title, batchFailureReason(failed));
          return;
        }
        if (locked) {
          const copy = TOAST_COPY.modsLocked(targets.length);
          store.pushToast("info", copy.title, copy.body);
        } else store.pushToast("info", TOAST_COPY.modsUnlocked(targets.length));
      },
      async switchModVersion(instanceId, change) {
        store.assertModsEditable(instanceId);
        const to = change.version.version_number;
        store.enqueue(
          {
            kind: "mod",
            title: TASK_TEXT.switchTitle(change.name),
            detail: TASK_TEXT.updateDetail(change.from, to, instanceId),
            instanceId,
            spec: { command: "update_mod", args: { versionId: instanceId, fileName: change.fileName, modVersionId: change.version.version_id } },
          },
          { type: "switch", instanceId, name: change.name, version: to, versionId: change.version.version_id, offerLock: change.offerLock },
          change.name,
        );
      },
      async installResource(spec) {
        const enqueued: string[] = [];
        // 某个实例的安装计划失败不挡其余实例：先把排得上的排上并照常通知，最后再报出没排上的。半路中断的话，
        // 前面已排上的没有通知，后面的不再排，再点安装时前面的又报「已在下载队列里」
        const failures: { instanceId: string; error: unknown }[] = [];
        for (const target of spec.targets) {
          if (spec.resourceType === "mod") {
            const plan = await modsIpc.planInstall(target.instanceId, spec.platform, spec.projectId, target.fileVersionId, target.optional).catch((error: unknown) => {
              failures.push({ instanceId: target.instanceId, error });
              return null;
            });
            if (plan === null) continue;
            const items = plan.items.filter((item) => !item.already_satisfied);
            if (items.length === 0) {
              store.pushToast("info", TASK_TOAST.alreadyInstalled(spec.name, target.instanceId).title);
              continue;
            }
            const task = store.enqueue(
              {
                kind: "mod",
                title: TASK_TEXT.installTitle(spec.name),
                detail: TASK_TEXT.installDetail(target.instanceId, items.length - 1),
                instanceId: target.instanceId,
                spec: {
                  command: "install_mods",
                  args: {
                    versionId: target.instanceId,
                    platform: spec.platform,
                    projectId: spec.projectId,
                    items: items.map((item, i) => ({
                      platform: item.version.platform,
                      projectId: item.version.project_id,
                      modVersionId: item.version.version_id,
                      title: i === 0 ? spec.name : item.title === null ? item.version.name : item.title,
                      fileSize: item.version.file_size,
                      // 计划写明要换掉旧文件的前置照点名安装处理，其余的不动实例里已有的同一个 Mod
                      asDependency: item.required_by !== null && item.replaces === undefined,
                    })),
                  },
                },
              },
              { type: "mods", instanceId: target.instanceId, name: spec.name, dependencies: items.length - 1 },
              spec.name,
            );
            if (task !== null) enqueued.push(target.instanceId);
            continue;
          }
          // 数据包的详情与完成通知写游戏里显示的存档名，不写文件夹名；读不到实例内容时与安装计划失败一样，不挡其余目标
          const worldName =
            target.world === null
              ? null
              : await store.worldDisplayName(target.instanceId, target.world).catch((error: unknown) => {
                  failures.push({ instanceId: target.instanceId, error });
                  return undefined;
                });
          if (worldName === undefined) continue;
          const task = store.enqueue(
            {
              kind: RESOURCE_KIND[spec.resourceType],
              title: TASK_TEXT.installTitle(spec.name),
              detail: worldName === null ? TASK_TEXT.installDetail(target.instanceId, 0) : TASK_TEXT.installWorldDetail(target.instanceId, worldName),
              instanceId: target.instanceId,
              spec: {
                command: "install_resource",
                args: {
                  versionId: target.instanceId,
                  resourceType: spec.resourceType,
                  world: target.world,
                  platform: spec.platform,
                  projectId: spec.projectId,
                  fileVersionId: target.fileVersionId,
                },
              },
            },
            { type: "resource", instanceId: target.instanceId, resourceType: spec.resourceType, name: spec.name, worldName },
            spec.name,
          );
          if (task !== null) enqueued.push(target.instanceId);
        }
        if (enqueued.length > 0) {
          // 数据包一个存档一个任务，几个任务可能都在同一个实例里
          const copy = spec.resourceType === "data_pack" && enqueued.length > 1 ? TASK_TOAST.enqueuedWorlds(spec.name, enqueued.length) : TASK_TOAST.enqueued(spec.name, enqueued);
          store.pushToast("info", copy.title, copy.body);
        }
        // 只有一个没排上时原样抛出它的错误，错误码与联网判定照旧；几个时合成一句，逐个写明实例与原因
        if (failures.length === 1) throw failures[0].error;
        if (failures.length > 1) {
          throw new Error(STATE_ERROR_COPY.enqueueFailed(failures.map((f) => ({ instance: f.instanceId, reason: describeError(f.error) }))));
        }
      },
      async saveResourceFile(spec) {
        const task = store.enqueue(
          {
            kind: RESOURCE_KIND[spec.resourceType],
            title: TASK_TEXT.saveTitle(spec.name),
            detail: TASK_TEXT.saveDetail(spec.folder),
            instanceId: null,
            spec: { command: SAVE_RESOURCE_COMMAND, args: { folder: spec.folder, platform: spec.platform, projectId: spec.projectId, fileVersionId: spec.fileVersionId } },
          },
          { type: "saved" },
          spec.name,
        );
        if (task === null) return;
        const copy = TASK_TOAST.saveEnqueued(spec.name, spec.folder);
        store.pushToast("info", copy.title, copy.body);
      },
      async rollback(instanceId, eventId) {
        store.assertModsEditable(instanceId);
        const found = (await rollbackChecks(instanceId)).find((c) => c.event_id === eventId);
        if (found === undefined) throw new Error(`变更历史里没有事件 ${eventId}`);
        const check = wordedRollbackCheck(found);
        if (!check.can_rollback) {
          store.pushToast("warning", TOAST_COPY.cannotRollback, check.reason === null ? undefined : check.reason);
          return;
        }
        const event = (await listHistory(instanceId)).find((e) => e.id === eventId);
        await rollbackIpc(instanceId, eventId);
        store.modsChanged(instanceId);
        if (event !== undefined && event.kind === "update") {
          const name = event.title === null ? event.file_name : event.title;
          const { from, to } = updateVersions(event);
          const copy = TOAST_COPY.rolledBack(name, from, to);
          store.pushToast("success", copy.title, copy.body);
        }
      },
      async installJava(major, opts = {}) {
        store.enqueue(
          {
            kind: "java",
            title: TASK_TEXT.javaTitle(major),
            detail: TASK_TEXT.javaDetailPending,
            instanceId: null,
            spec: { command: "install_java", args: { requiredMajor: major } },
          },
          {
            type: "java",
            major,
            launchAfter: opts.launchAfter === undefined ? null : opts.launchAfter,
            pinFor: opts.pinFor === undefined ? null : opts.pinFor,
          },
          `Java ${major}`,
        );
      },
      async updateJava(major, opts = {}) {
        const auto = opts.auto === true;
        const spec = { command: UPDATE_JAVA_COMMAND, args: { requiredMajor: major } };
        // 后台到点时这一版可能已被玩家手动排上：那是同一件事，不算重复提交
        if (auto && findDuplicate(store.raw.tasks, spec) !== undefined) return;
        store.enqueue(
          { kind: "java", title: TASK_TEXT.javaUpdateTitle(major), detail: TASK_TEXT.javaUpdateDetailPending, instanceId: null, spec },
          { type: "java_update", major, auto },
          `Java ${major}`,
        );
      },

      // ---- 存档备份
      async backupWorld(instanceId, world, name) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningBackup(instanceId));
        const task = store.enqueueWorld(instanceId, world, name, "backup", { command: "backup_world", args: { id: instanceId, world } });
        if (task === null) return;
        const copy = TASK_TOAST.backupStarted(name);
        store.pushToast("info", copy.title, copy.body);
      },
      async restoreWorldBackup(instanceId, world, name, file) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningRestore(instanceId));
        store.enqueueWorld(instanceId, world, name, "restore", { command: "restore_world_backup", args: { id: instanceId, world, file } });
      },
      async recoverWorld(instanceId, source, world, name, file) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningRestore(instanceId));
        store.enqueueWorld(instanceId, world, name, "restore", { command: "restore_world_backup", args: { id: instanceId, world, file, source } });
      },
      async exportWorld(instanceId, world, name, dest) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningExport(instanceId));
        store.enqueueWorld(instanceId, world, name, "export", { command: "export_world", args: { id: instanceId, world, dest } });
      },
      async findImportableWorlds(source) {
        return worldsIpc.findImportableWorlds(source);
      },
      async identifyLocalFile(path) {
        return localFilesIpc.identifyLocalFile(path);
      },
      async importWorlds(instanceId, source, worlds) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningImportWorlds(instanceId));
        const names = worlds.map((w) => w.name);
        const title = TASK_TEXT.importWorldsTitle(names);
        store.enqueue(
          {
            kind: "world_import",
            title,
            detail: TASK_TEXT.backupDetail(instanceId),
            instanceId,
            spec: { command: IMPORT_WORLDS_COMMAND, args: { id: instanceId, source, worlds: worlds.map((w) => w.path) } },
          },
          { type: "worlds", instanceId, target: instanceId, names, op: "import" },
          title,
        );
      },
      async copyWorlds(instanceId, worlds, target) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningCopyWorlds(instanceId));
        if (store.sessionActiveFor(target)) throw new Error(STATE_ERROR_COPY.gameRunningCopyWorlds(target));
        const names = worlds.map((w) => w.name);
        const title = TASK_TEXT.copyWorldsTitle(names);
        store.enqueue(
          {
            kind: "world_copy",
            title,
            detail: TASK_TEXT.copyWorldsDetail(instanceId, target),
            instanceId,
            spec: { command: COPY_WORLDS_COMMAND, args: { id: instanceId, worlds: worlds.map((w) => w.dir), target } },
          },
          { type: "worlds", instanceId, target, names, op: "copy" },
          title,
        );
      },
      async switchIsolation(instanceId, isolation, worlds, carrySettings) {
        if (store.sessionActiveFor(instanceId)) throw new Error(STATE_ERROR_COPY.gameRunningSwitchIsolation(instanceId));
        const names = worlds.map((w) => w.name);
        const title = TASK_TEXT.switchIsolationTitle;
        store.enqueue(
          {
            kind: "world_copy",
            title,
            detail: TASK_TEXT.backupDetail(instanceId),
            instanceId,
            spec: { command: SWITCH_ISOLATION_COMMAND, args: { id: instanceId, isolation, worlds: worlds.map((w) => w.dir), carrySettings } },
          },
          { type: "worlds", instanceId, target: instanceId, names, op: "isolate" },
          title,
        );
      },
      async renameWorld(instanceId, world, name) {
        await worldsIpc.renameWorld(instanceId, world, name);
        invalidateResources(`content:${instanceId}`);
      },
      async trashWorld(instanceId, world, name) {
        await worldsIpc.trashWorld(instanceId, world);
        invalidateResources(`content:${instanceId}`);
        store.pushToast("info", TOAST_COPY.worldTrashed(name).title);
      },
      async deleteWorldBackup(instanceId, world, file) {
        await instancesIpc.deleteWorldBackup(instanceId, world, file);
        invalidateResources(WORLD_BACKUPS_RESOURCE);
        store.pushToast("info", TOAST_COPY.backupDeleted.title, TOAST_COPY.backupDeleted.body);
      },
      async listWorldBackups(instanceId, world) {
        return instancesIpc.listWorldBackups(instanceId, world);
      },
      async listRecoverableWorlds(instanceId) {
        return instancesIpc.listRecoverableWorlds(instanceId);
      },
      async listDataPacks(instanceId, world) {
        return dataPacksIpc.listDataPacks(instanceId, world);
      },
      async addDataPacks(instanceId, world, paths) {
        const names = await dataPacksIpc.addDataPacks(instanceId, world, paths);
        invalidateResources(`content:${instanceId}`);
        invalidateResources("match");
        return names;
      },
      async trashDataPack(instanceId, world, fileName) {
        await dataPacksIpc.trashDataPack(instanceId, world, fileName);
        invalidateResources(`content:${instanceId}`);
        invalidateResources("match");
      },
      async setDataPackEnabled(instanceId, world, fileName, enabled) {
        await dataPacksIpc.setDataPackEnabled(instanceId, world, fileName, enabled);
        invalidateResources(dataPacksKey(instanceId, world));
      },
      async checkDataPackUpdates(instanceId, world) {
        return dataPacksIpc.checkDataPackUpdates(instanceId, world);
      },

      // ---- 下载任务
      async cancelTask(id) {
        const task = store.findTask(id);
        if (task.status === "queued") {
          store.set((raw) => ({ tasks: trimHistory(store.cancelQueued(raw.tasks, [task], Date.now())) }));
          store.pushToast("info", TASK_TOAST.cancelled(task.title).title);
          store.tasksChanged();
          return;
        }
        if (!isStartedTask(task)) throw new Error(`任务 ${id} 已经结束`);
        // 运行中与暂停着的任务由命令以 cancelled 返回后落态与通知；暂停着的在等继续时照样响应取消
        await store.requestCancel(task);
      },
      async pauseTask(id) {
        const task = store.findTask(id);
        if (!canPause(task)) throw new Error(`任务 ${id} 此刻不能暂停（${task.status}）`);
        // 先落态再告诉后端：按钮立刻换成「继续」，这一次尝试晚到的进度也按暂停记（速度记 0）
        store.set((raw) => ({ tasks: markPaused(raw.tasks, id, task.attempt) }));
        await tasksIpc.pauseTask(attemptTaskId(task));
      },
      async resumeTask(id) {
        const task = store.findTask(id);
        if (task.status !== "paused") throw new Error(`任务 ${id} 没有暂停（${task.status}）`);
        store.set((raw) => ({ tasks: markResumed(raw.tasks, id, task.attempt) }));
        await tasksIpc.resumeTask(attemptTaskId(task));
      },
      async cancelAllTasks() {
        const active = store.raw.tasks.filter(isActiveTask);
        // 取消排着的复制会连带取消副本名下排着的任务，轮到它们时已经结束，跳过
        await Promise.all(active.map((t) => (store.raw.tasks.some((x) => x.id === t.id && isActiveTask(x)) ? actions.cancelTask(t.id) : undefined)));
      },
      retryTask(id) {
        const task = store.findTask(id);
        // 排在下面两个按实例名查当前目录扫描结果的判断前面：目录换过之后它们认出的是另一个目录里的同名实例
        const blocked = retryBlockedReason(task, store.currentGameDir(), store.movingInstances());
        if (blocked !== null) throw new Error(blocked);
        const leftover = store.leftoverOfFailedCreate(task);
        if (leftover !== null) {
          store.retryAsRepair(task, leftover);
          return;
        }
        const installed = store.installedBeforeInterrupt(task);
        if (installed !== null) {
          store.retireTask(task);
          store.pushToast("info", TASK_TOAST.installFinishedBeforeInterrupt(installed).title);
          return;
        }
        const duplicate = findDuplicate(store.raw.tasks, task.spec);
        if (duplicate !== undefined) {
          store.pushToast("info", TASK_TOAST.duplicate(task.title).title);
          return;
        }
        store.set((raw) => ({ tasks: retryTask(raw.tasks, id), ...store.restoredMeta(raw, task) }));
        store.tasksChanged();
      },
      retryFailedTasks() {
        let retried = 0;
        const current = store.currentGameDir();
        const moving = store.movingInstances();
        try {
          for (const task of store.raw.tasks.filter((t) => batchRetryable(t, current, moving))) {
            const leftover = store.leftoverOfFailedCreate(task);
            if (leftover !== null) {
              // 与下面一样，已在队列里的同一件事静默跳过，不逐条提示重复
              if (findDuplicate(store.raw.tasks, { command: "repair_instance", args: { id: leftover } }) === undefined && store.retryAsRepair(task, leftover)) retried += 1;
              continue;
            }
            if (store.installedBeforeInterrupt(task) !== null) {
              store.retireTask(task);
              continue;
            }
            // 逐个排：前一个重试后，同一件事的后一个就算重复
            if (findDuplicate(store.raw.tasks, task.spec) !== undefined) continue;
            store.set((raw) => ({ tasks: retryTask(raw.tasks, task.id), ...store.restoredMeta(raw, task) }));
            retried += 1;
          }
        } finally {
          // 任务日志里的坏记录读参数时会抛错：已经排回队列的照样要调度，否则停在排队，再也没有事件拉起它们
          if (retried > 0) store.tasksChanged();
        }
        return retried;
      },
      clearFinishedTasks() {
        store.set((raw) => ({ tasks: clearFinished(raw.tasks, raw.landing), unseenFailures: [] }));
        store.scheduleJournal();
        store.settleFailureToasts();
      },
      markFailuresSeen() {
        if (store.raw.unseenFailures.length === 0) return;
        store.set({ unseenFailures: [] });
      },
      async flushTaskJournal() {
        if (store.journalTimer !== null) clearTimeout(store.journalTimer);
        store.journalTimer = null;
        await store.saveJournal();
      },

      // ---- 设置
      async updateSettings(patch) {
        await configIpc.updateConfig(settingsPatchToConfig(patch));
        // 实例页与新建确认步经默认设置的查询读这一项（template_info 的 enabled），不读配置
        if ("newInstanceTemplate" in patch) invalidateResources("template");
        // 平台整合包的摘要按这个开关决定本体受限时报不报 distribution_blocked：缓存里的是切换前的结论
        if ("downloadRestrictedCurseforgeFiles" in patch) invalidateResources(MODPACK_SUMMARY_RESOURCE);
        await store.fetchSettings();
      },
      async addJavaPath(path) {
        const java = await javaIpc.addJavaPath(path);
        invalidateResources("java");
        await store.fetchSettings();
        return java;
      },
      async removeJavaPath(path) {
        const result = await javaIpc.removeJavaPath(path);
        invalidateResources("java");
        await store.fetchSettings();
        return result;
      },
      async switchToDedicatedGpu(javaPath) {
        await javaIpc.switchToDedicatedGpu(javaPath);
        await store.fetchSettings();
      },
      async setGameDirectory(path) {
        await configIpc.setGameDirectory(path);
        store.set((raw) => ({ toasts: detachInstanceToasts(raw.toasts) }));
        for (const prefix of GAME_DIR_SCOPED_RESOURCES) invalidateResources(prefix);
        await Promise.all([store.fetchSettings(), store.fetchInstances(), store.fetchPins()]);
      },
      async commitFirstRun(gameDir, extraDirectories) {
        await completeFirstRun(gameDir, extraDirectories);
        store.firstRunCommitted = true;
        await Promise.all([store.fetchSettings(), store.fetchInstances(), store.fetchPins()]);
      },
      finishFirstRun() {
        if (!store.firstRunCommitted) throw new Error("首次启动向导的第一步还没有提交，不能收尾");
        store.set({ firstRun: false });
      },
      async completeFirstRun(gameDir, extraDirectories) {
        await completeFirstRun(gameDir, extraDirectories);
        store.firstRunCommitted = true;
        store.set({ firstRun: false });
        await Promise.all([store.fetchSettings(), store.fetchInstances(), store.fetchPins()]);
      },
      async togglePinServer(server) {
        await store.queueServerPins(async () => {
          const current = await listPinnedServers();
          const pinned = current.some((s) => s.address === server.address);
          // 新固定的服务器还没选过加入用的实例
          await setPinnedServers(pinned ? current.filter((s) => s.address !== server.address) : [...current, { name: server.name, address: server.address, instance: null }]);
        });
      },
      async pinServer(server) {
        await store.queueServerPins(async () => {
          const current = await listPinnedServers();
          // 写法不同的同一台（主机大小写、省略的默认端口）由后端按地址身份去重，保留先固定的那条
          if (current.some((s) => s.address === server.address)) return;
          await setPinnedServers([...current, { name: server.name, address: server.address, instance: null }]);
        });
      },
      async setPinnedServerInstance(address, instance) {
        await store.queueServerPins(() => setPinnedServerInstance(address, instance));
      },
      async reload(slice) {
        await store.loadSlice(slice);
      },
      // 从其他启动器导入
      async importForeignInstance(spec) {
        const nameError = instanceNameError(spec.name, store.instanceIds());
        if (nameError !== null) throw new Error(nameError);
        const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
        // 任务种类沿用 modpack：任务日志按封闭集合校验种类，新种类会让旧版本整份读不了日志
        store.enqueue(
          {
            kind: "modpack",
            title: FOREIGN_TASK_TEXT.title(spec.launcherName, spec.name),
            detail: FOREIGN_TASK_TEXT.detail(spec.mcVersion, LOADER_NAME[spec.loader]),
            instanceId: spec.name,
            // skipSaves 只在为真时写进任务：旧任务没有这个键，后端按假处理
            spec: { command: "import_foreign_instance", args: { source: spec.source, name: spec.name, ...(spec.skipSaves === true ? { skipSaves: true } : {}) } },
          },
          { type: "modpack", name: spec.name, cover: spec.cover, modCount: null, mcVersion: spec.mcVersion, loader: spec.loader, loaderVersion: spec.loaderVersion, autoPin },
          spec.name,
        );
        return spec.name;
      },
      async applyLauncherSettings(ids) {
        const gameDir = store.currentGameDir();
        if (gameDir === null) throw new Error("还没读到当前的游戏目录，不能写入版本设置");
        let applied: string[];
        try {
          ({ applied } = await foreignIpc.applyLauncherSettings(gameDir, ids));
        } catch (error) {
          // 后端逐个写入、遇错即停并保留已落盘的实例：失败时不知道停在哪一个，提交过的实例设置、预览与实例列表一并按盘面重读
          for (const id of ids) invalidateResources(`settings:${id}`);
          invalidateResources(LAUNCHER_SETTINGS_RESOURCE);
          await store.fetchInstances().catch((refreshError: unknown) => store.report(ACTION_ERROR.refreshInstances, refreshError));
          throw error;
        }
        for (const id of applied) invalidateResources(`settings:${id}`);
        invalidateResources(LAUNCHER_SETTINGS_RESOURCE);
        await store.fetchInstances();
        return applied;
      },
    };
    return actions;
  }

  /**
   * 固定服务器的读改写排成一条链串行执行，写成功后让服务器查询失效。链只负责排队：这一次的失败经返回的 Promise
   * 照常抛给调用方，不挡后面排着的写入。
   */
  private async queueServerPins(write: () => Promise<unknown>): Promise<void> {
    const run = this.serverPinChain.then(async () => {
      await write();
      invalidateResources("servers");
    });
    this.serverPinChain = run.then(
      () => undefined,
      () => undefined,
    );
    await run;
  }

  private afterAuthlib(account: Account): void {
    if (account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少服务器名`);
    invalidateResources(`skin:${account.uuid}`);
    const copy = TOAST_COPY.authlibAdded(account.name, account.authServer);
    this.afterAccountAdded("authlib", this.loginIntent("authlib"), copy);
  }

  /**
   * 排一个补全任务；同一件事已在队列里时提示重复并返回 null。starter 为补全好之后接着装的开局 Mod。reinstallLoader 记在命令
   * 参数里，任务重试、重启后恢复都原样带着；不重装时不写这个键，后端按缺省的补全处理。
   *
   * 详情先取 install 标记里记下的安装内容：后端补全见到 install 标记就照它记下的内容重装，而空闲时的实例摘要是扫到的
   * （可能是装到一半留下的原版，见 applyTaskEffect），照它写会说成原版。标记里的加载器认不出时后端照它装不回去，不取它。
   * 没有这样的标记时，扫到版本就写扫到的，扫不到再看标记里记下的，都没有时写读不出来。OptiFine 与版本同源：照标记写时取标记里
   * 记下的，照扫到的写时取扫到的。
   */
  private enqueueRepair(id: string, launchAfter: boolean, starter: StarterPick[], reinstallLoader: boolean): Task | null {
    const inst = this.instance(id);
    const marked = markedInstall(inst);
    const spec = inst.incomplete === null ? null : inst.incomplete.spec;
    const mcVersion = inst.mcVersion !== null ? inst.mcVersion : spec === null ? null : spec.mcVersion;
    const detail =
      marked !== null
        ? TASK_TEXT.repairDetail(marked.mcVersion, marked.loader, marked.loaderVersion, spec === null ? null : spec.optifine)
        : mcVersion === null
          ? TASK_TEXT.repairDetailUnknown
          : inst.mcVersion !== null
            ? TASK_TEXT.repairDetail(mcVersion, inst.loader, inst.loaderVersion, scannedOptifine(inst))
            : TASK_TEXT.repairDetail(
                mcVersion,
                loaderOfArg(spec === null ? null : spec.loader),
                spec === null ? null : spec.loaderVersion,
                spec === null ? null : spec.optifine,
              );
    return this.enqueue(
      {
        kind: "repair",
        title: reinstallLoader ? TASK_TEXT.reinstallLoaderTitle(id) : TASK_TEXT.repairTitle(id),
        detail,
        instanceId: id,
        spec: { command: "repair_instance", args: { id, ...starterArgs(starter), ...(reinstallLoader ? { reinstallLoader } : {}) } },
      },
      { type: "repair", launchAfter, starter },
      id,
    );
  }

  /**
   * 失败的新建在盘上留下了带安装标记的目录时，它的实例 id；否则 null。这时照原样重跑 install_version 必然
   * 以名称重复失败（后端把这个目录算作已有实例），重试要改成按标记里记下的内容补全。
   */
  private leftoverOfFailedCreate(task: Task): string | null {
    if (task.spec.command !== "install_version") return null;
    const name = strArg(task.spec.args, "targetName", task.spec.command).toLowerCase();
    const leftover = this.raw.scanned.find((i) => i.id.toLowerCase() === name && i.incomplete !== null && i.incomplete.kind === "install");
    return leftover === undefined ? null : leftover.id;
  }

  /**
   * 「关闭时中断」的新建其实已经装完时的实例 id；否则 null。结局写进任务日志有防抖，装完到写下之间进程没了就是这样：
   * 盘上的实例已经没有安装标记，重跑 install_version 只会撞名，那一行也永远留在失败里。
   */
  private installedBeforeInterrupt(task: Task): string | null {
    if (task.spec.command !== "install_version" || task.error === null || task.error.code !== TASK_INTERRUPTED_CODE) return null;
    const name = strArg(task.spec.args, "targetName", task.spec.command).toLowerCase();
    const installed = this.raw.scanned.find((i) => i.id.toLowerCase() === name && i.incomplete === null);
    return installed === undefined ? null : installed.id;
  }

  private retireTask(task: Task): void {
    this.set((raw) => ({ tasks: raw.tasks.filter((t) => t.id !== task.id) }));
    this.scheduleJournal();
    this.settleFailureToasts();
  }

  /**
   * 失败新建的重试改排补全：补全任务接替这一行，失败的那一行撤下，不再留着一个点了也没用的重试。新建时勾的开局 Mod
   * 跟着交给补全任务，否则重试成功后玩家勾的 Mod 一个都没装上，也没有任何提示。
   */
  private retryAsRepair(task: Task, instanceId: string): boolean {
    const meta = this.metaOf(task);
    const starter = meta !== null && meta.type === "create" ? meta.starter : [];
    if (this.enqueueRepair(instanceId, false, starter, false) === null) return false;
    this.set((raw) => ({ tasks: raw.tasks.filter((t) => t.id !== task.id) }));
    this.tasksChanged();
    return true;
  }

  /** 排一个备份、导出或恢复任务；导出与备份同是打包，都记作 world_backup。同一件事已在队列里时提示重复并返回 null。 */
  private enqueueWorld(instanceId: string, world: string, name: string, op: "backup" | "restore" | "export", spec: Task["spec"]): Task | null {
    const title = op === "backup" ? TASK_TEXT.backupTitle(name) : op === "export" ? TASK_TEXT.exportWorldTitle(name) : TASK_TEXT.restoreTitle(name);
    return this.enqueue(
      { kind: op === "restore" ? "world_restore" : "world_backup", title, detail: TASK_TEXT.backupDetail(instanceId), instanceId, spec },
      { type: "world", instanceId, world, name, op },
      title,
    );
  }

  private enqueueUpdate(instanceId: string, candidate: modsIpc.UpdateCandidate): void {
    const name = candidate.title === null ? candidate.file_name : candidate.title;
    const from = candidate.current_version_number === null ? candidate.current_version_id : candidate.current_version_number;
    this.enqueue(
      {
        kind: "mod",
        title: TASK_TEXT.updateTitle(name),
        detail: TASK_TEXT.updateDetail(from, candidate.latest.version_number, instanceId),
        instanceId,
        spec: { command: "update_mod", args: { versionId: instanceId, fileName: candidate.file_name, modVersionId: candidate.latest.version_id } },
      },
      { type: "update", instanceId, name },
      name,
    );
  }

  /**
   * 资源包、光影的更新与发现页安装同一条命令：完成后照安装落地，换下了旧文件时通知写「已更新」。换不下旧文件的（keeps_current，
   * 资源标签上的「另装」）只在旁边另放一份新版本，任务行按安装写，与完成通知的「已安装」一致，不说成更新、不写旧版本。
   */
  private enqueuePackUpdate(instanceId: string, origin: packsIpc.PackOriginDto, latest: modsIpc.ModVersionInfo): void {
    const name = origin.title === null ? origin.file_name : origin.title;
    this.enqueue(
      {
        kind: RESOURCE_KIND[origin.kind],
        title: origin.keeps_current ? TASK_TEXT.installTitle(name) : TASK_TEXT.updateTitle(name),
        detail: origin.keeps_current
          ? TASK_TEXT.installVersionDetail(latest.version_number, instanceId)
          : TASK_TEXT.updateDetail(origin.current.version_number, latest.version_number, instanceId),
        instanceId,
        spec: {
          command: "install_resource",
          args: { versionId: instanceId, resourceType: origin.kind, world: null, platform: origin.platform, projectId: origin.project_id, fileVersionId: latest.version_id },
        },
      },
      { type: "resource", instanceId, resourceType: origin.kind, name, worldName: null },
      name,
    );
  }
}

/** 同号确认的文案，供外壳弹确认时用。 */
export function launchPromptCopy(prompt: LaunchPrompt): { title: string; body: string; confirmLabel: string; tone: "primary" } {
  return { ...CONFIRM_COPY.sameAccount(prompt.instanceId, prompt.sharedWith, prompt.accountName), tone: "primary" };
}
