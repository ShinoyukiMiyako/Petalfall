// 前端领域模型的基础类型：界面与状态层只认这里的形状，DTO（snake_case）在状态层转换后再进来。
// 取值集合写成 as const 数组再派生类型，运行期校验（未知取值即抛错）与类型共用同一份来源。

import type { MoveBlockerDto } from "../ipc/instances";
import type { BlockedFileDto } from "../ipc/modpack";

// ---------------------------------------------------------------- 外观

/** 外观偏好里的明暗：日樱、夜樱，或跟随系统的浅色 / 深色。 */
export const APPEARANCE_MODES = ["day", "night", "system"] as const;
export type AppearanceMode = (typeof APPEARANCE_MODES)[number];

/** 实际画出来的明暗，即 <html> 上 data-sk-mode 的取值：跟随系统时按系统此刻的明暗取其一。 */
export type ResolvedMode = Exclude<AppearanceMode, "system">;

export const ACCENT_NAMES = ["sakura", "amethyst", "moss"] as const;
export type AccentName = (typeof ACCENT_NAMES)[number];

/** 实例卡面的默认背景：渐变花瓣，或封面方块的材质平铺。 */
export const COVER_STYLES = ["art", "texture"] as const;
export type CoverStyle = (typeof COVER_STYLES)[number];

/** 实例自己的卡面背景：follow 跟随外观里的默认，image 为玩家图片。 */
export const COVER_BACKGROUNDS = ["follow", "art", "texture", "image"] as const;
export type CoverBackground = (typeof COVER_BACKGROUNDS)[number];

/** 界面缩放档位：页面缩放的百分数，由小到大。 */
export const UI_SCALES = ["100", "110", "125", "150"] as const;
export type UiScale = (typeof UI_SCALES)[number];

export interface Appearance {
  mode: AppearanceMode;
  accent: AccentName;
  /** 主页飘落花瓣；减少动画生效时无论这里怎么设都静止。 */
  petals: boolean;
  /** 外观设置里的樱花林全景背景。 */
  panorama: boolean;
  /** 应用内的「减少动画」开关；与系统偏好取或得到生效值。 */
  reduceMotion: boolean;
  /** 实例卡面的默认背景：实例设为跟随时用它。 */
  coverBackground: CoverStyle;
  /** 性能模式：减少动画生效，<html data-sk-lite> 让阴影透明、卡片底不透明。 */
  performanceMode: boolean;
  /** 界面缩放档位。缩放由后端设到 WebView 上，前端只显示与写回。 */
  uiScale: UiScale;
  /** 启动日志自动换行；开关在日志控制台的头部，对所有实例生效。 */
  logWrap: boolean;
}

// ---------------------------------------------------------------- 资源与账户

export const LOADER_KINDS = ["vanilla", "fabric", "quilt", "forge", "neoforge"] as const;
export type LoaderKind = (typeof LOADER_KINDS)[number];

export type AccountKind = "microsoft" | "offline" | "authlib";
export type ResourceKind = "mod" | "modpack" | "resourcepack" | "shader" | "datapack" | "world";
export const PLATFORMS = ["modrinth", "curseforge"] as const;
export type Platform = (typeof PLATFORMS)[number];

// ---------------------------------------------------------------- 启动会话

export type SessionPhase = "preparing" | "downloading" | "launching" | "running" | "stopped" | "failed" | "crashed";
export type StopReason = "cancelled" | "exited" | "killed";

export const FAILURE_CODES = [
  "java_missing",
  "java_pinned_missing",
  "java_too_old",
  "account_relogin",
  "account_refresh_network",
  "account_service_down",
  "account_app_not_approved",
  "account_client_id_missing",
  "files_offline",
  "files_failed",
  "disk_full",
  "version_broken",
  "loader_library_missing",
  "path_unsupported",
  "spawn_failed",
  "natives_in_use",
  "pre_launch_failed",
] as const;
export type FailureCode = (typeof FAILURE_CODES)[number];

/** 启动被准入规则挡住的原因（与后端 busy 的 reason 对应）：另一局正在加载，或另一局占着同一个工作目录。by 是挡路那一局的实例 id。 */
export type LaunchAdmission = { kind: "loading"; by: string } | { kind: "working_dir"; by: string };

export interface LogLine {
  /** 前端收到这一行的时刻（毫秒时间戳）。 */
  at: number;
  level: "info" | "warn" | "error";
  /** game：游戏进程输出；launcher：启动阶段与告警。 */
  source: "game" | "launcher";
  text: string;
}

export interface SessionDownload {
  done: number;
  total: number | null;
  bytes: number;
  totalBytes: number | null;
  speedBps: number;
}

export interface Session {
  instanceId: string;
  phase: SessionPhase;
  /** 启动全程的总进度 0-1，单调不减；running 之后恒为 1。 */
  progress: number;
  /** 当前阶段下标，对应九阶段表。 */
  stageIndex: number;
  startedAt: number;
  runningSince: number | null;
  phaseSince: number;
  /** 内存环形缓冲；完整日志在后端文件里。 */
  logs: LogLine[];
  download: SessionDownload | null;
  stopReason: StopReason | null;
  failure: { code: FailureCode; params: Record<string, string | number> } | null;
}

// ---------------------------------------------------------------- 下载任务

/**
 * world_backup：备份与导出存档（都是打包）；world_restore：用备份恢复存档。两者都不算安装；后端在任务期间把实例记为
 * backing_up，只与 Mod 改动、被当作基底兼容，启动、改名、删除都要等它结束。
 * instance_move：把实例移到其他游戏目录，后端记为 moving，与一切互斥。
 * instance_clone：复制实例，后端记为 cloning；instance_upgrade：升级游戏版本，后端记为 upgrading。这两种写进任务日志时
 * 折成旧种类（见 adapt.ts 的 JOURNAL_KIND），读回时按命令认回。
 * world_import：从压缩包或文件夹导入存档；world_copy：复制存档到本实例或别的实例，以及切换版本隔离时把存档复制到新位置。
 * 后端同样记为 backing_up，写进任务日志时分别折成 world_restore、world_backup。
 * world：安装地图，下载后导入成存档；写进任务日志时折成 world_restore。
 */
export const TASK_KINDS = ["game", "loader", "mod", "modpack", "java", "resourcepack", "shader", "datapack", "world", "repair", "world_backup", "world_restore", "modpack_export", "instance_move", "instance_clone", "instance_upgrade", "world_import", "world_copy"] as const;
export type TaskKind = (typeof TASK_KINDS)[number];

/** 任务日志里的任务状态。 */
export const TASK_STATUSES = ["queued", "running", "done", "failed", "cancelled"] as const;
export type JournalTaskStatus = (typeof TASK_STATUSES)[number];
/**
 * 任务状态。paused 是进行中的下载被玩家暂停：命令还在跑、占着并行名额与实例锁，只是不再下载。暂停只在本次运行内有效，
 * 写进任务日志时记为 running（见 adapt.ts 的 taskToRecord），重启后与别的进行中任务一样按「关闭时中断」处理。
 */
export type TaskStatus = JournalTaskStatus | "paused";

/**
 * 重试与重启后恢复所需的完整入参：重新调用 command，参数为 args 加上这一次调用专用的 taskId。
 * 每次尝试都要换新的 taskId：后端会记住「取消时不在运行」的 id，同 id 再登记会直接是已取消状态。
 */
export interface TaskSpec {
  command: string;
  args: Record<string, unknown>;
}

/**
 * 分步任务的各步，取值与后端 InstallPhase::key 一一对应。不带前缀的是新建、补全实例的步骤，导入整合包也会走到；
 * 别的任务借用同一套步骤事件，各自的步骤按前缀分：modpack_ 是导入整合包，modpack_sync_ 是整合包的就地更新，move_ 是移动实例，
 * export_ 是导出整合包，restore_ 是恢复存档备份，foreign_ 是从其他启动器导入实例，clone_ 是复制实例，upgrade_ 只出现在升级游戏版本的
 * 步骤表里（升级还会走到不带前缀的安装步骤）。
 */
export const INSTALL_PHASES = [
  "metadata",
  "downloads",
  "loader_queue",
  "loader_processors",
  "optifine_download",
  "optifine_patch",
  "verify",
  "template",
  "modpack_download",
  "modpack_read",
  "modpack_overrides",
  "move_dependencies",
  "move_copy",
  "move_verify",
  "move_commit",
  "export_hash",
  "export_identify",
  "export_pack",
  "export_verify",
  "restore_verify",
  "restore_extract",
  "restore_commit",
  "modpack_sync_plan",
  "modpack_sync_fetch",
  "modpack_sync_apply",
  "modpack_sync_restore",
  "modpack_sync_resume",
  "modpack_sync_adopt",
  "foreign_read",
  "foreign_copy",
  "clone_copy",
  "clone_commit",
  "upgrade_carry",
  "upgrade_backup",
  "upgrade_mods",
] as const;
export type InstallPhase = (typeof INSTALL_PHASES)[number];

export interface TaskPhase {
  /**
   * 这次尝试的整份步骤表，以最近一条步骤事件带来的为准。已走过的步骤全程不变，还没走到的部分后端可以改写：导入整合包开工时
   * 还没读到包（平台整合包要先下载），加载器、有没有远程文件与覆盖文件都不知道，只能先预排一份，读完包再换成确切的。
   */
  plan: readonly InstallPhase[];
  /** 当前一步在 plan 里的下标。 */
  index: number;
  /** 这一步认下的那批下载；还没认下为 null。上一步晚到的收尾快照不会被认下。id 是后端给的批次号，快照不带号时为 null。 */
  batch: { id: number | null; total: number; totalBytes: number | null } | null;
  /** 这一步认下的那批下载完成了多少（0-1），同一批内只进不退（失败的文件退回时有效字节会变少）；还没认下批次时为 0。 */
  fraction: number;
}

/**
 * 任务失败记录：错误码与后端原文；以 distribution_blocked 失败时另带需要手动下载的文件清单，较早的日志里没有它；
 * 以 instance_move_blocked 失败时另带拦着它的那一项，失败原因按它的种类写。
 */
export interface TaskError {
  code: string;
  message: string;
  blocked_files?: readonly BlockedFileDto[];
  move_blocker?: MoveBlockerDto;
}

export interface Task {
  id: string;
  kind: TaskKind;
  title: string;
  detail: string;
  instanceId: string | null;
  status: TaskStatus;
  /** 0-1。分步任务是这一次尝试的整体进度，只进不退；其余任务是当前这一批的进度。 */
  progress: number;
  /** 当前这一批下载已下的字节；一次安装连跑好几批，每批从 0 重新计。 */
  bytes: number;
  totalBytes: number | null;
  /** 这一次尝试累计的有效字节，跨批次累加。跳过的完整文件也算在内，不代表下载了这么多；本地任务完成后的「总量」用它。 */
  doneBytes: number;
  /** 这一次尝试网络上实际读到的字节，跨批次累加，含重传：下载类任务完成后报的量。较早写入的任务记录没有这一项，为 null。 */
  transferredBytes: number | null;
  /** 当前这一批迄今读到的网络字节，只用来算下一条快照又传了多少，不落盘；组合任务的这个数按项记在进度游标里。 */
  batchTransferred: number;
  /** 当前这一批的文件数：有文件没声明大小时 totalBytes 是 null，前后两批只能靠它区分，不落盘；组合任务不用它，恒为 0。 */
  batchFiles: number;
  /**
   * 当前这一批的批次号（core-event 的 batch），有它就只按它分批，不落盘。快照不带号（mock）或还没收到快照时为 null，
   * 按总字节与文件数区分；组合任务的批次按项记在进度游标里，恒为 null。
   */
  batchId: number | null;
  /** 新建、补全实例这类分步任务当前在哪一步；别的任务或还没报第一步时为 null。不落盘：读回的任务都已结束。 */
  phase: TaskPhase | null;
  speedBps: number;
  /** 这一次尝试开始运行的时刻；排队中、还没开始过为 null。「用时」是 finishedAt 减去它再扣掉 pausedMs，不含排队等待与暂停。 */
  startedAt: number | null;
  /** 这一次尝试已结束的各段暂停共计多少毫秒，正在暂停的这一段不在内（见 pausedAt）。较早写入的任务记录没有这一项，那时还不能暂停，为 0。 */
  pausedMs: number;
  /** 正在暂停的这一段从何时开始；没在暂停为 null。不落盘：暂停只在本次运行内有效。 */
  pausedAt: number | null;
  /** 第几次尝试，从 1 计。 */
  attempt: number;
  error: TaskError | null;
  createdAt: number;
  finishedAt: number | null;
  spec: TaskSpec;
  /**
   * 入队那一刻的游戏目录。任务参数只认实例名，同名实例在别的游戏目录里是另一个实例：重试前要与当前目录比对，
   * 命令也带上它供后端核对。加这一项之前写的任务日志里没有它，为 null（不知道发起于哪个目录），不拿开机时的目录去补。
   */
  gameDir: string | null;
}

// ---------------------------------------------------------------- 实例忙碌

/**
 * 后端实例锁表里一个实例可能被占着做的事（instance_busy 的 detail.activity，实例列表的 activity 同一套取值）。
 * inherited：别的实例正以它为基底（那个实例启动到游戏退出、补全、导入整合包期间），它的启动、删除、改名、补全被拒。
 * backing_up：备份、恢复或导出存档（含游戏退出后的自动备份），只与 Mod 改动、被当作基底兼容。
 * moving：正在移到其他游戏目录，与一切互斥。
 * cloning：正在整份复制实例目录，只与另一份复制、被当作基底并行。upgrading：正在升级游戏版本或回滚升级，与一切互斥。
 */
export const BUSY_ACTIVITIES = ["installing", "repairing", "renaming", "deleting", "launching", "running", "modifying", "inherited", "backing_up", "moving", "cloning", "upgrading"] as const;
export type BusyActivity = (typeof BUSY_ACTIVITIES)[number];

/**
 * 基底做着这些事时容不下基底占用：自己在启动、运行，或目录正被挪走、重写。改动、备份、复制与别的实例的基底占用都和它兼容
 * （复制只读基底的目录，不会作为基底忙报出）。
 */
export const BASE_BLOCKING_ACTIVITIES = ["installing", "repairing", "renaming", "deleting", "launching", "running", "moving", "upgrading"] as const;
export type BaseBlockingActivity = (typeof BASE_BLOCKING_ACTIVITIES)[number];

/** instance_busy 拒绝的原因：被占着的实例与它在做的事；inherited 时 usedBy 是正以它为基底的实例，其余为 null。 */
export interface InstanceBusy {
  id: string;
  activity: BusyActivity;
  usedBy: string | null;
}
