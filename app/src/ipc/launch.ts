// 启动与结束游戏、启动阶段与退出事件、启动日志的实时推送，以及游玩统计。
// 内存、Java、JVM 参数与分辨率由后端按实例设置与全局设置解析，启动只给实例、账户与取消句柄。

import type { AccountType } from "./accounts";
import { invoke, listen, type UnlistenFn } from "./bridge";
import { IpcError } from "./errors";

/** 启动阶段推进与阶段 4 的下载进度。 */
export const LAUNCH_PHASE_EVENT = "petalfall://launch-phase";
/** 游戏进程退出；游玩时长、上次游玩与崩溃报告在推送前已由后端写好。 */
export const GAME_EXIT_EVENT = "petalfall://game-exit";
/** 启动器日志与游戏输出，成批推送。 */
export const GAME_LOG_EVENT = "petalfall://game-log";
/** 游戏退出后的自动备份做完。开着自动备份时每局都推（这局没进过存档时两个列表都空），关着时不推。 */
export const WORLD_BACKUP_EVENT = "petalfall://world-backup";

/** 被会话表的准入规则挡住、或开机接回上次的游戏还没做完时 launchGame 的错误码，detail 为 BusyDetail。 */
export const BUSY_ERROR_CODE = "busy";

/**
 * loading：另一局正在加载；working_dir：另一局占着同一个工作目录（同一游戏目录里两个不隔离的实例）；limit：到了同时运行的
 * 局数上限（只在退回单开时出现）；reattaching：开机接回上次的游戏还没做完。
 */
export type BusyReason = "loading" | "working_dir" | "limit" | "reattaching";

export interface BusyDetail {
  reason: BusyReason;
  /** 挡住它的那一局的实例 id；reattaching 时为 null。 */
  version_id: string | null;
  phase: "loading" | "running" | null;
}

/** 账户二选一：账户库里的账户，或临时离线角色名；另一项显式传 null。 */
export type LaunchAccountArgs = { accountUuid: string; offlineName: null } | { accountUuid: null; offlineName: string };

/**
 * 直达游戏（Quick Play）：启动后直接进入一个单人世界，或直接加入一台服务器。
 * world_dir_name 是 saves/ 下的世界文件夹名（不是 level.dat 里的世界名）；address 是服务器地址原文，
 * 不写端口时交给游戏按它自己的规则解析。
 */
export type QuickPlayArg = { kind: "singleplayer"; world_dir_name: string } | { kind: "multiplayer"; address: string };

export type LaunchArgs = {
  /**
   * 取消句柄（cancelTask），同时是这一局的会话 id：启动不进下载队列，阶段、日志、退出与备份事件以它标明属于哪一局，
   * stopGame 也凭它结束这一局。
   */
  taskId: string;
  versionId: string;
  /**
   * 这一局以离线方式进单人：不刷新登录、不注入有效令牌。只在这个账户上一次启动因验证不可用而失败时放行，
   * 判据是后端自己记下的那次失败码，不信前端；放行一次即消耗那条记录。普通启动传 false。
   */
  offlineFallback: boolean;
  /** 这一次不执行实例的启动前命令：它失败（pre_launch_failed）后玩家选「这次跳过」时为 true，其余传 false。 */
  skipPreLaunch: boolean;
  /** 普通启动显式传 null：入口不能因为漏传而悄悄变成普通启动。 */
  quickPlay: QuickPlayArg | null;
} & LaunchAccountArgs;

/** 实例的版本不支持这种直达方式，detail 为 QuickPlayUnsupportedDetail。 */
export const QUICK_PLAY_UNSUPPORTED_CODE = "quick_play_unsupported";

export interface QuickPlayUnsupportedDetail {
  version_id: string;
  mode: "singleplayer" | "multiplayer";
}

/** 直达的世界文件夹不在实例的 saves 下（或名字不能当文件夹名），detail：{ version_id, world }。 */
export const WORLD_NOT_FOUND_CODE = "world_not_found";
/** 启动时发现版本 JSON 不在了（在启动器之外被删掉）。 */
export const VERSION_NOT_INSTALLED_CODE = "version_not_installed";

/**
 * 启动前没能补全、先放过的资源文件让这一局变成什么样。glyphs：缺字形文件，中文显示为方块；language：缺当前语言的语言文件或
 * 语言列表，界面变成英文；sound：缺声音总表，没有声音。
 */
export type AssetEffect = "glyphs" | "language" | "sound";

/** 启动成功：游戏进程已经起来。 */
export interface LaunchedDto {
  pid: number | null;
  /** 这一局以离线方式进单人（未经账户验证）。 */
  offline: boolean;
  /** 没有波及整局的缺失时不带这个键；只少几段声音不算。 */
  asset_effects?: AssetEffect[];
  /** 开着共用截图文件夹但没用上，截图仍保存在实例自己的文件夹里；用上了或没开时不带这个键。 */
  screenshots_not_shared?: true;
}

/** 降级启动被拒绝时 invalid_argument 的 detail.field。 */
export const OFFLINE_FALLBACK_FIELD = "offlineFallback";

const OFFLINE_FALLBACK_REFUSALS = ["offline_account", "relogin_required", "no_recent_failure"] as const;

/**
 * offline_account：离线账户本来就不经验证；relogin_required：账户已被判定需要重新登录，或上次失败就是登录失效；
 * no_recent_failure：后端没有这个账户最近一次验证失败的记录（启动器重开过，或那条记录已用掉）。
 */
export type OfflineFallbackRefusal = (typeof OFFLINE_FALLBACK_REFUSALS)[number];

export interface OfflineFallbackRefusedDetail {
  field: typeof OFFLINE_FALLBACK_FIELD;
  reason: OfflineFallbackRefusal;
  /** 被拒绝的账户名。 */
  account: string;
}

function isOfflineFallbackRefusal(value: unknown): value is OfflineFallbackRefusal {
  return typeof value === "string" && (OFFLINE_FALLBACK_REFUSALS as readonly string[]).includes(value);
}

/**
 * 降级启动被拒绝时取出细节；不是这类拒绝为 null。field 对上了而 reason 或 account 不合契约时直接抛出：
 * 前后端随同一个安装包发布，这说明发布有缺陷，不能当成别的错误放过去。
 */
export function offlineFallbackRefusal(error: unknown): OfflineFallbackRefusedDetail | null {
  if (!(error instanceof IpcError) || error.code !== "invalid_argument") return null;
  const detail = error.detail;
  if (typeof detail !== "object" || detail === null) return null;
  const fields = detail as Record<string, unknown>;
  if (fields.field !== OFFLINE_FALLBACK_FIELD) return null;
  if (!isOfflineFallbackRefusal(fields.reason) || typeof fields.account !== "string") {
    throw new Error(`降级启动的拒绝细节不合契约：${JSON.stringify(detail)}`);
  }
  return { field: OFFLINE_FALLBACK_FIELD, reason: fields.reason, account: fields.account };
}

/** 加载阶段的分段；stage_index 0-3 为 preparing，4 为 downloading，5-7 为 launching，8 为 running。 */
export type LaunchPhaseName = "preparing" | "downloading" | "launching" | "running";

/** 阶段 4 的下载进度快照，字段与 core-event 的下载进度一致，只少传输量：启动过程不报它。 */
export interface LaunchDownloadDto {
  total: number;
  finished: number;
  /** 有效字节：已就绪的字节，不含重传，失败的文件退回 0；平台声明的大小与实际不符时仍可能越过 total_bytes，画进度时封顶到 1。 */
  bytes: number;
  /** 声明大小之和；有任一文件大小未知时为 null。 */
  total_bytes: number | null;
  /** 瞬时速度，字节每秒。 */
  speed: number;
}

/** stage_index 对应九阶段表，同一次启动内单调不减；只有阶段 4 的进度快照带 download。 */
export interface LaunchPhaseEvent {
  task_id: string;
  phase: LaunchPhaseName;
  stage_index: number;
  download?: LaunchDownloadDto;
}

export type LogSourceName = "game" | "launcher";
export type LogLevelName = "info" | "warn" | "error";

/** 一行日志。游戏行的级别由后端按 log4j 级别标记推断，与读回会话日志时的规则一致。 */
export interface LogLineDto {
  /** Unix 毫秒。 */
  at: number;
  source: LogSourceName;
  level: LogLevelName;
  text: string;
}

export interface GameLogEvent {
  /** 这一局的会话 id：本次启动的 taskId，接回的为后端给的 reattach-<pid>-<created>。 */
  session_id: string;
  version_id: string;
  /** 按发生顺序排列。 */
  lines: LogLineDto[];
}

export interface GameExitEvent {
  session_id: string;
  version_id: string;
  exit_code: number | null;
  /** 退出码非 0、拿不到退出码或日志有崩溃标记，且不是玩家结束的。 */
  crashed: boolean;
  /** 玩家结束了游戏。 */
  killed: boolean;
  duration_ms: number;
}

export interface WorldBackupFailureDto {
  /** 存档文件夹名；整次自动备份没能开始（例如工作目录解析失败）时为 "*"。 */
  world: string;
  error: { code: string; message: string; detail?: unknown };
}

export interface WorldBackupEvent {
  session_id: string;
  instance_id: string;
  /** 备份成了的存档文件夹名。 */
  backed_up: string[];
  failed: WorldBackupFailureDto[];
}

/** 两端都含的本地日期 YYYY-MM-DD，起点不晚于终点。 */
export interface PlayRangeArgs {
  from: string;
  to: string;
}

export interface InstanceMinutesDto {
  version_id: string;
  minutes: number;
}

export interface PlayDayDto {
  /** 本地日期 YYYY-MM-DD。 */
  date: string;
  minutes: number;
  /** 当天玩过的实例，分钟多的在前。 */
  instances: InstanceMinutesDto[];
}

export interface PlayStatsDto {
  from: string;
  to: string;
  /** 区间内有游玩的日子，按日期升序；没玩的日子不列出。 */
  days: PlayDayDto[];
  /** 区间合计：先合计毫秒再折算，可能大于各日分钟之和。 */
  total_minutes: number;
  /** 区间内各实例合计，分钟多的在前。 */
  instances: InstanceMinutesDto[];
}

/**
 * 启动一个实例。失败时 IpcError 的 code 为启动失败码（java_missing 等，插值参数平铺在 detail 里，
 * 原因链在 detail.causes）、BUSY_ERROR_CODE、cancelled，或门面的通用错误码。带 quickPlay 时还可能是
 * QUICK_PLAY_UNSUPPORTED_CODE、world_not_found（世界文件夹不在了）、world_name_unencodable（世界文件夹名过不了系统代码页，
 * message 直接给玩家看）或 invalid_argument（地址不合法，detail.address）。
 * 降级启动被拒绝时 code 为 invalid_argument，detail 为 OfflineFallbackRefusedDetail（用 offlineFallbackRefusal 取出）。
 */
export const launchGame = (args: LaunchArgs): Promise<LaunchedDto> =>
  invoke<LaunchedDto>("launch_game", {
    taskId: args.taskId,
    versionId: args.versionId,
    accountUuid: args.accountUuid,
    offlineFallback: args.offlineFallback,
    skipPreLaunch: args.skipPreLaunch,
    offlineName: args.offlineName,
    quickPlay: args.quickPlay,
  });

/** 这一局所用的账户：启动时的快照，账户随后被删除也不丢。 */
export interface RunningGameAccountDto {
  uuid: string;
  name: string;
  account_type: AccountType;
}

export interface RunningGameInfoDto {
  /** 这一局的会话 id：这个后端进程自己启动的是当时的 taskId，接回的为 reattach-<pid>-<created>。 */
  session_id: string;
  version_id: string;
  pid: number | null;
  /** 这次启动开始（会话日志开始）的 Unix 毫秒。 */
  started_at: number;
  /** 游戏进程起来的 Unix 毫秒，游玩时长从这里算。 */
  running_since: number;
  /** 这一局以离线方式进单人。 */
  offline: boolean;
  /** 关闭前启动、这次打开后接回的；false 表示这个后端进程自己启动的（渲染进程重载后找回）。 */
  reattached: boolean;
  account: RunningGameAccountDto;
}

/** 上次关闭前在跑的一局游戏的记录读不出来。 */
export interface BrokenRecordDto {
  /** 读不出的记录原来的路径。 */
  path: string;
  /** 改名留存到的路径；改名也失败时为 null。 */
  moved_to: string | null;
  /** 读不出的原因原文。 */
  message: string;
}

export interface RunningGameDto {
  /** 此刻已经跑起来的各局，按开局先后；还在加载的不算。 */
  games: RunningGameInfoDto[];
  /** 开机时读不出的接回记录，只在整个后端进程里第一次调用时给出，之后恒为空。 */
  broken_records: BrokenRecordDto[];
}

/**
 * 此刻已经跑起来的各局：后端先等开机时的接回尝试做完再回答，正常启动的与接回的都算。
 * 前端会话只在内存里，开机与渲染进程重载后都靠它把运行态找回来。
 */
export const runningGame = (): Promise<RunningGameDto> => invoke<RunningGameDto>("running_game");

/** 结束一局；结局经 GAME_EXIT_EVENT 推送。查不到这个会话 id 时为空操作。加载中的启动用 cancelTask 取消。 */
export const stopGame = (sessionId: string): Promise<void> => invoke<void>("stop_game", { sessionId });

/** 当前游戏目录的游玩统计：记录按游戏目录分开，换了游戏目录结果随之不同。 */
export const playStats = (range: PlayRangeArgs): Promise<PlayStatsDto> => invoke<PlayStatsDto>("play_stats", { range: { from: range.from, to: range.to } });

export const onLaunchPhase = (handler: (event: LaunchPhaseEvent) => void): Promise<UnlistenFn> => listen<LaunchPhaseEvent>(LAUNCH_PHASE_EVENT, handler);

export const onGameExit = (handler: (event: GameExitEvent) => void): Promise<UnlistenFn> => listen<GameExitEvent>(GAME_EXIT_EVENT, handler);

export const onWorldBackup = (handler: (event: WorldBackupEvent) => void): Promise<UnlistenFn> => listen<WorldBackupEvent>(WORLD_BACKUP_EVENT, handler);

export const onGameLog = (handler: (event: GameLogEvent) => void): Promise<UnlistenFn> => listen<GameLogEvent>(GAME_LOG_EVENT, handler);
