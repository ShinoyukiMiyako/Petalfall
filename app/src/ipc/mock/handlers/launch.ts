// 启动链路的假后端：九阶段推进、按会话 id 记的会话表（准入规则与后端相同：不设局数上限，同一时刻只放一局加载，两局不能
// 用同一个工作目录）、结束与退出、游玩统计。
// 游戏不会自己退出：浏览器里看界面时用 endMockGame 模拟正常退出或崩溃，用 failNextMockLaunch 模拟启动失败，
// 用 setMockLaunchWarnings 给下一份崩溃报告带上启动提醒。崩溃报告只扫会话日志，不模拟 hs_err 与 crash-reports 文件。

import type { FailureCode } from "../../../domain/types";
import type { FailureReasonDto, LaunchCauseDto } from "../../backend-reasons";
import type { ConfigDto } from "../../config";
import type { CrashClueDto, CrashReportDto, ExitCodeKind, ExitCodeNoteDto, LaunchLogDto, LaunchSessionDto, LaunchWarningCode, SessionOutcome } from "../../diagnostics";
import { IpcError } from "../../errors";
import {
  BUSY_ERROR_CODE,
  GAME_EXIT_EVENT,
  GAME_LOG_EVENT,
  LAUNCH_PHASE_EVENT,
  OFFLINE_FALLBACK_FIELD,
  QUICK_PLAY_UNSUPPORTED_CODE,
  WORLD_BACKUP_EVENT,
  type BusyDetail,
  type GameExitEvent,
  type GameLogEvent,
  type InstanceMinutesDto,
  type LaunchedDto,
  type LaunchPhaseEvent,
  type LaunchPhaseName,
  type LogLevelName,
  type LogLineDto,
  type OfflineFallbackRefusal,
  type OfflineFallbackRefusedDetail,
  type PlayDayDto,
  type PlayStatsDto,
  type QuickPlayArg,
  type QuickPlayUnsupportedDetail,
  type RunningGameDto,
  type WorldBackupEvent,
} from "../../launch";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers } from "../types";
import { mockAccountFacts } from "./accounts";
import { MOCK_DATA_DIR, handlers as configHandlers, mockWorldBackupSettings, requireStruct, samePath, tauriArgError } from "./config";
import {
  acquireMockInstanceWithBases,
  autoBackupMockWorlds,
  ensureMockSavesFreeForLaunch,
  mockInheritanceChain,
  mockInstanceQuickPlay,
  mockInstanceWorlds,
  mockWorkingDir,
  type MockChainHold,
} from "./instances";
import { ensureNoMockModpackPending } from "./modpack-sync";
import { serverKey } from "./system";
import { beginMockTask, endMockTask, isMockTaskCancelled } from "./tasks";

const MOCK_PID = 4242;
const MS_PER_MINUTE = 60_000;
const DAY_MS = 86_400_000;

const STAGES: { phase: LaunchPhaseName; label: string }[] = [
  { phase: "preparing", label: "验证账户" },
  { phase: "preparing", label: "检查 Java" },
  { phase: "preparing", label: "校验游戏文件" },
  { phase: "preparing", label: "补全库文件" },
  { phase: "downloading", label: "下载缺失文件" },
  { phase: "launching", label: "解压本地库" },
  { phase: "launching", label: "生成启动参数" },
  { phase: "launching", label: "启动游戏进程" },
  { phase: "running", label: "游戏运行中" },
];

/** 每个失败码在哪个阶段出现，与后端检查它的阶段一致。 */
const FAILURE_STAGE: Readonly<Record<FailureCode, number>> = {
  java_missing: 1,
  java_pinned_missing: 1,
  java_too_old: 1,
  account_relogin: 0,
  account_refresh_network: 0,
  account_service_down: 0,
  account_app_not_approved: 0,
  account_client_id_missing: 0,
  version_broken: 2,
  path_unsupported: 2,
  loader_library_missing: 3,
  files_offline: 4,
  files_failed: 4,
  disk_full: 4,
  natives_in_use: 5,
  spawn_failed: 7,
  pre_launch_failed: 2,
};

/** 崩溃时追加的游戏输出，最后一行是诊断命中的那一行。 */
const CRASH_TAIL = [
  "[12:00:01] [Render thread/INFO]: Reloading ResourceManager: vanilla",
  "[12:00:02] [Render thread/WARN]: Texture atlas is larger than recommended",
  "java.lang.OutOfMemoryError: Java heap space",
];

/** 本地代码崩掉（访问冲突、紧急中止）时 JVM 来不及打印 Java 异常：尾部只有普通输出，诊断只能落到退出码上。 */
const NATIVE_CRASH_TAIL = CRASH_TAIL.slice(0, 2);

const OOM_MARKER = "OutOfMemoryError";

/** 与后端的退出码对照表一致；nativeCrash 为真的码在日志没有命中时兜底出一条 native_crash 线索。 */
const EXIT_CODES: ReadonlyMap<number, { kind: ExitCodeKind; summary: string; nativeCrash: boolean }> = new Map([
  [-1073741819, { kind: "access_violation", summary: "访问冲突：游戏进程读写了不允许访问的内存，多见于显卡驱动、Java 本体或带本地库的 Mod", nativeCrash: true }],
  [-1073740791, { kind: "stack_buffer_overrun", summary: "进程紧急中止：进程自行触发了紧急中止，Java 遇到致命错误后常以此退出码退出，JVM 错误日志中通常有更多线索", nativeCrash: true }],
  [1, { kind: "generic_failure", summary: "报错退出：退出码 1 只表示进程报错退出，具体原因请查看日志", nativeCrash: false }],
]);

/** 与后端 format!("0x{:08X}", code as u32) 一致。 */
function exitHex(code: number): string {
  return `0x${(code >>> 0).toString(16).toUpperCase().padStart(8, "0")}`;
}

function exitCodeNote(code: number | null): ExitCodeNoteDto | null {
  if (code === null) return null;
  const known = EXIT_CODES.get(code);
  return known === undefined ? null : { code, hex: exitHex(code), kind: known.kind, summary: known.summary };
}

/** 与后端同序：日志规则先，一条都没命中时才看退出码。mock 的规则只有内存耗尽这一条。 */
function mockDiagnoses(log: LaunchLogDto, exitCode: number | null): CrashClueDto[] {
  const hit = log.lines.findIndex((l) => l.text.includes(OOM_MARKER));
  if (hit >= 0) {
    return [
      {
        category: "out_of_memory",
        summary: "内存不足",
        advice: "请调高最大内存（-Xmx），并减少同时加载的 Mod 与高清材质。32 位 Java 无法分配大内存，请改用 64 位 Java。",
        detail: null,
        matched: log.lines[hit].text,
        line: hit + 1,
        context: log.lines.slice(Math.max(0, hit - 2), hit).map((l) => l.text),
        source: "session_log",
      },
    ];
  }
  const known = exitCode === null ? undefined : EXIT_CODES.get(exitCode);
  if (exitCode === null || known === undefined || !known.nativeCrash) return [];
  return [
    {
      category: "native_crash",
      summary: `游戏进程异常退出（退出码 ${exitHex(exitCode)}，${known.summary}）`,
      advice: "日志中未匹配到已知原因。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。",
      detail: exitHex(exitCode),
      matched: "",
      line: 0,
      context: [],
      source: "exit_code",
    },
  ];
}

interface Occupant {
  /** 会话 id：启动时的 taskId。 */
  sessionId: string;
  versionId: string;
  phase: "loading" | "running";
  startedAt: number;
  runningSince: number;
  /** 实例占用：从启动一直持有到游戏退出，期间改名、删除、补全被拒绝，Mod 与设置的改动照常。 */
  hold: MockChainHold;
  /** 启动时的游戏目录：这一局记在它下面，游戏运行期间换了游戏目录也记回这里。 */
  gameDir: string;
  /** 启动时解析出的工作目录：之后的启动按它判工作目录互斥，运行期间改了隔离设置也不变。解析不出时为 null，不参与互斥。 */
  workingDir: string | null;
  /** 这一局进过的存档，退出后的自动备份只备份它们。mock 没有 level.dat 的修改时间，知道的只有直达的那一个。 */
  played: string[];
}

interface PendingFailure {
  code: FailureCode;
  message: string;
  params: Record<string, string | number | LaunchCauseDto>;
}

/** 账户验证类的失败码：以这些码失败的启动记一笔，供之后「以离线方式进单人」判定。 */
const ACCOUNT_FAILURE_CODES: ReadonlySet<string> = new Set(["account_relogin", "account_refresh_network", "account_service_down"]);

/** 降级被拒绝时正文里的原因，与后端的说法一致。 */
const OFFLINE_FALLBACK_REFUSAL_TEXT: Readonly<Record<OfflineFallbackRefusal, string>> = {
  offline_account: "离线账户本身不经过验证",
  relogin_required: "登录已失效，需要重新登录",
  no_recent_failure: "未找到此账户最近一次验证失败的记录，请先重试启动",
};

/** 加载与运行中的各局，按会话 id 记；Map 的插入顺序即登记先后。 */
let sessions = new Map<string, Occupant>();
let pendingFailure: PendingFailure | null = null;
/**
 * 每个账户最近一次账户验证类的失败：账户 uuid -> 失败码。与后端一样只在内存里，不随 persist 落盘，
 * 刷新页面（相当于重开启动器）后为空；普通启动成功时清掉，降级启动取出即消耗。
 */
let accountFailures = new Map<string, string>();
let lastQuickPlay: QuickPlayArg | null = null;
/** 各实例保留着的会话日志，旧的在前、最后一份是 latest.log。 */
let logs = new Map<string, LaunchLogDto[]>();
/** 与后端 logfile.rs 的 KEEP_SESSIONS 一致：连同 latest.log 保留的份数。 */
const KEEP_SESSION_LOGS = 5;
let crashes = new Map<string, CrashReportDto>();
/** 下一份崩溃报告带的启动提醒；用一次就清空。 */
let pendingWarnings: LaunchWarningCode[] = [];

/** 一个游戏目录的游玩记录。 */
interface PlayBook {
  /** 记下时的游戏目录；与后端一样，比对时不分大小写与斜杠方向、忽略末尾分隔符。 */
  gameDir: string;
  /** 本地日期 -> 实例 id -> 毫秒。 */
  days: Map<string, Map<string, number>>;
  /** 实例 id -> 累计毫秒与上次游玩结束时刻；与后端一样，累计不受每日记录的保留窗口影响。 */
  totals: Map<string, { totalMs: number; lastPlayedAt: number }>;
}

/**
 * 与后端一样按游戏目录分开记：实例 id 只在一个游戏目录里唯一，换了游戏目录，同名的是另一个实例，不继承这边的时长。
 * 列表、统计、改名与删除只看当前游戏目录。
 */
let playBooks: PlayBook[] = [];

function mockConfig(): ConfigDto {
  return configHandlers.get_config({}) as ConfigDto;
}

function findBook(gameDir: string): PlayBook | undefined {
  return playBooks.find((book) => samePath(book.gameDir, gameDir));
}

/** 当前游戏目录的记录；没记过时为 undefined：改名、删除、列表与统计不凭空开一本空账，与后端一致。 */
function currentBook(): PlayBook | undefined {
  return findBook(mockConfig().game_dir);
}

function localDate(at: number): string {
  const d = new Date(at);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** 累加：键第一次出现时从 ms 起算。 */
function accumulate(map: Map<string, number>, key: string, ms: number): void {
  const before = map.get(key);
  map.set(key, before === undefined ? ms : before + ms);
}

/** 记一局：这个游戏目录没记过时新开一本。 */
function addPlay(gameDir: string, versionId: string, at: number, ms: number): void {
  let book = findBook(gameDir);
  if (book === undefined) {
    book = { gameDir, days: new Map(), totals: new Map() };
    playBooks.push(book);
  }
  const before = book.totals.get(versionId);
  book.totals.set(versionId, {
    totalMs: before === undefined ? ms : before.totalMs + ms,
    lastPlayedAt: before === undefined ? at : Math.max(before.lastPlayedAt, at),
  });
  const date = localDate(at);
  let day = book.days.get(date);
  if (day === undefined) {
    day = new Map<string, number>();
    book.days.set(date, day);
  }
  accumulate(day, versionId, ms);
}

// 近两周断续的游玩，让日历与洞察在浏览器里打开时不是空的。
function seedPlay(): void {
  playBooks = [];
  // 种子实例记在默认游戏目录下而不是当前目录：复位时配置可能还停在换过的目录上，这样不依赖各领域复位的先后。
  const home = mockConfig().default_game_dir;
  const now = Date.now();
  // 实例 id 与实例 mock 的种子一致，实例列表里的游玩时长与这里的日历对得上。
  const pattern: [number, string, number][] = [
    [1, "1.20.1-Fabric", 95],
    [2, "1.21", 40],
    [2, "1.20.1-Fabric", 30],
    [4, "1.21", 120],
    [7, "1.20.1-Fabric", 55],
    [11, "1.21", 15],
  ];
  for (const [daysAgo, versionId, minutes] of pattern) addPlay(home, versionId, now - daysAgo * DAY_MS, minutes * MS_PER_MINUTE);
}

function emitPhase(taskId: string, stageIndex: number, download?: LaunchPhaseEvent["download"]): void {
  const payload: LaunchPhaseEvent = { task_id: taskId, phase: STAGES[stageIndex].phase, stage_index: stageIndex };
  if (download) payload.download = download;
  emitMockEvent(LAUNCH_PHASE_EVENT, payload);
}

/** 某实例最近一局的会话日志（latest.log）；从没启动过为 undefined。 */
function latestLog(versionId: string): LaunchLogDto | undefined {
  return logs.get(versionId)?.at(-1);
}

/** 会话日志目录里某个文件的路径。 */
function sessionLogPath(versionId: string, fileName: string): string {
  return `D:/mc/versions/${versionId}/logs/${fileName}`;
}

/** 新开一局的会话日志：上一份 latest.log 按它的开始时刻改名归档，与后端一样连同新的这份只留最近 KEEP_SESSION_LOGS 份。 */
function openLog(versionId: string, startedAt: number): void {
  const kept = (logs.get(versionId) ?? []).map((log) => (log.path.endsWith("/latest.log") ? { ...log, path: sessionLogPath(versionId, `${log.started_at}.log`) } : log));
  kept.push({ path: sessionLogPath(versionId, "latest.log"), started_at: startedAt, lines: [], omitted: 0, ended: null });
  logs.set(versionId, kept.slice(-KEEP_SESSION_LOGS));
}

function pushLines(sessionId: string, versionId: string, lines: LogLineDto[]): void {
  const log = latestLog(versionId);
  if (log) log.lines.push(...lines);
  const payload: GameLogEvent = { session_id: sessionId, version_id: versionId, lines };
  emitMockEvent(GAME_LOG_EVENT, payload);
}

function line(source: LogLineDto["source"], level: LogLevelName, text: string): LogLineDto {
  return { at: Date.now(), source, level, text };
}

function endLog(versionId: string, outcome: SessionOutcome): void {
  const log = latestLog(versionId);
  if (log) log.ended = { at: Date.now(), outcome };
}

// 与后端对齐：缺参数或类型不对是 Tauri 自身的参数错误（纯字符串，前端归为 unknown）；
// 参数齐全但组合不合法由命令自己报 invalid_argument。
function argError(command: string, key: string): IpcError {
  return new IpcError("unknown", `invalid args \`${key}\` for command \`${command}\``);
}

function stringArg(command: string, args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw argError(command, key);
  return value;
}

function boolArg(command: string, args: MockArgs, key: string): boolean {
  const value = args[key];
  if (typeof value !== "boolean") throw argError(command, key);
  return value;
}

/** Rust 侧的 Option<String>：缺键与 null 都是 None。 */
function optionalStringArg(command: string, args: MockArgs, key: string): string | null {
  const value = args[key];
  if (value === undefined || value === null) return null;
  if (typeof value !== "string") throw argError(command, key);
  return value;
}

/** Rust 侧的 Option<QuickPlayArg>（按 kind 区分的内部标签枚举）：缺键与 null 都是普通启动。 */
export function quickPlayArg(args: MockArgs, command = "launch_game"): QuickPlayArg | null {
  const raw = args.quickPlay;
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== "object" || Array.isArray(raw)) throw tauriArgError(command, "quickPlay", "expected an internally tagged enum");
  const kind = (raw as Record<string, unknown>).kind;
  if (kind === "singleplayer") {
    const record = requireStruct(raw, ["kind", "world_dir_name"], command, "quickPlay");
    if (typeof record.world_dir_name !== "string") throw tauriArgError(command, "quickPlay", "missing field `world_dir_name`");
    return { kind, world_dir_name: record.world_dir_name };
  }
  if (kind === "multiplayer") {
    const record = requireStruct(raw, ["kind", "address"], command, "quickPlay");
    if (typeof record.address !== "string") throw tauriArgError(command, "quickPlay", "missing field `address`");
    return { kind, address: record.address };
  }
  throw tauriArgError(command, "quickPlay", `unknown variant \`${String(kind)}\`, expected \`singleplayer\` or \`multiplayer\``);
}

/** 与后端「校验游戏文件」阶段的检查同序：版本支持这种直达方式，世界文件夹还在，服务器地址合法。 */
function checkQuickPlay(versionId: string, quickPlay: QuickPlayArg): void {
  const support = mockInstanceQuickPlay(versionId);
  const supported = support !== null && (quickPlay.kind === "singleplayer" ? support.singleplayer : support.multiplayer);
  if (!supported) {
    const detail: QuickPlayUnsupportedDetail = { version_id: versionId, mode: quickPlay.kind };
    const what = quickPlay.kind === "singleplayer" ? "进入存档（1.20 之前的版本没有 Quick Play）" : "加入服务器";
    throw new IpcError(QUICK_PLAY_UNSUPPORTED_CODE, `版本 ${versionId} 不支持直接${what}`, detail);
  }
  if (quickPlay.kind === "singleplayer") {
    const worlds = mockInstanceWorlds(versionId);
    if (worlds === null || !worlds.includes(quickPlay.world_dir_name)) {
      throw new IpcError("world_not_found", `未找到实例 ${versionId} 中的存档 ${quickPlay.world_dir_name}`, { version_id: versionId, world: quickPlay.world_dir_name });
    }
    return;
  }
  serverKey(quickPlay.address);
}

/** 与后端会话表收下一局时同序：会话 id 重复、有别的局在加载，依次判；放行为 null。不设局数上限。 */
function admission(sessionId: string): IpcError | null {
  if (sessions.has(sessionId)) return new IpcError("invalid_argument", `会话 ${sessionId} 已存在`, { field: "taskId" });
  const loading = [...sessions.values()].find((o) => o.phase === "loading");
  if (loading !== undefined) {
    const detail: BusyDetail = { reason: "loading", version_id: loading.versionId, phase: "loading" };
    return new IpcError(BUSY_ERROR_CODE, `${loading.versionId} 正在启动，完成后才能启动其他实例`, detail);
  }
  return null;
}

/** 与后端登记工作目录时一致：表里按登记先后第一局与它用同一个工作目录的挡住它，报 busy；放行为 null。 */
function workingDirRefusal(workingDir: string): IpcError | null {
  const holder = [...sessions.values()].find((o) => o.workingDir !== null && samePath(o.workingDir, workingDir));
  if (holder === undefined) return null;
  const verb = holder.phase === "running" ? "正在运行" : "正在启动";
  const detail: BusyDetail = { reason: "working_dir", version_id: holder.versionId, phase: holder.phase };
  return new IpcError(BUSY_ERROR_CODE, `${holder.versionId} ${verb}，与此实例共用工作目录。请为其中一个实例开启隔离后再同时运行`, detail);
}

function refuseOfflineFallback(name: string, reason: OfflineFallbackRefusal): IpcError {
  const detail: OfflineFallbackRefusedDetail = { field: OFFLINE_FALLBACK_FIELD, reason, account: name };
  return new IpcError("invalid_argument", `${name} 无法以离线方式进单人：${OFFLINE_FALLBACK_REFUSAL_TEXT[reason]}`, detail);
}

/**
 * 判定能否以离线方式进单人，顺序与后端相同，放行时返回账户名。上一次失败的记录在最后一步取出即消耗；
 * 离线账户与已失效的账户在前两步就被拒绝，记录不动。
 */
function admitOfflineFallback(uuid: string | null, offlineName: string | null): string {
  if (offlineName !== null) throw refuseOfflineFallback(offlineName, "offline_account");
  if (uuid === null) throw new Error("mock：账户二选一校验过后 accountUuid 不应为空");
  const account = mockAccountFacts(uuid);
  if (account.offline) throw refuseOfflineFallback(account.name, "offline_account");
  if (account.status === "expired") throw refuseOfflineFallback(account.name, "relogin_required");
  const previous = accountFailures.get(uuid);
  accountFailures.delete(uuid);
  if (previous === undefined) throw refuseOfflineFallback(account.name, "no_recent_failure");
  if (previous === "account_relogin") throw refuseOfflineFallback(account.name, "relogin_required");
  return account.name;
}

async function launchGame(args: MockArgs): Promise<LaunchedDto> {
  const taskId = stringArg("launch_game", args, "taskId");
  const versionId = stringArg("launch_game", args, "versionId");
  const uuid = optionalStringArg("launch_game", args, "accountUuid");
  const name = optionalStringArg("launch_game", args, "offlineName");
  const offlineFallback = boolArg("launch_game", args, "offlineFallback");
  const skipPreLaunch = boolArg("launch_game", args, "skipPreLaunch");
  const quickPlay = quickPlayArg(args);
  if ((uuid === null) === (name === null)) throw new IpcError("invalid_argument", "启动需提供 account_uuid 与 offline_name 二者之一");
  // 与后端一样取启动这一刻的游戏目录（启动用的是那一刻的门面快照）。
  const gameDir = mockConfig().game_dir;
  const refused = admission(taskId);
  if (refused !== null) throw refused;
  // 与后端同序：先进会话表，再连同继承链上的基底占住实例（新建、补全、改名、删除进行中报 instance_busy），再解析工作目录并与
  // 别的局比对，再查别的不隔离实例有没有在备份、存档有没有正被打进整合包，最后登记任务；任一步被拒，实例占用一起放开。
  // 基底一直占到游戏退出，游戏期间要读它的客户端 jar 与 natives，转去自动备份时放开：备份只碰实例自己的存档。
  const hold = acquireMockInstanceWithBases(versionId, "launching", mockInheritanceChain(versionId));
  const workingDir = mockWorkingDir(versionId, gameDir);
  try {
    const shared = workingDir === null ? null : workingDirRefusal(workingDir);
    if (shared !== null) throw shared;
    ensureMockSavesFreeForLaunch(versionId);
    // 上次的整合包更新或回滚停在半途时实例里新旧文件混着，与后端一样先拒绝启动，等整合包卡上继续完成或回到中断前的版本
    ensureNoMockModpackPending(versionId);
    beginMockTask(taskId);
  } catch (error) {
    hold.release();
    throw error;
  }
  // 后端在进表并占住实例之后、开局取账户身份时才判定（并消耗那条失败记录），被拒就全部放开：占用失败的降级不能把记录用掉。
  // 直达目标在其后的「校验游戏文件」阶段才查，所以被准入规则挡住、实例在忙时报的是 busy 与 instance_busy，而不是直达的错误。
  let offlineAs: string | null;
  try {
    offlineAs = offlineFallback ? admitOfflineFallback(uuid, name) : null;
    if (quickPlay !== null) checkQuickPlay(versionId, quickPlay);
  } catch (error) {
    endMockTask(taskId);
    hold.release();
    throw error;
  }
  lastQuickPlay = quickPlay;
  const startedAt = Date.now();
  const played = quickPlay !== null && quickPlay.kind === "singleplayer" ? [quickPlay.world_dir_name] : [];
  sessions.set(taskId, { sessionId: taskId, versionId, phase: "loading", startedAt, runningSince: startedAt, hold, gameDir, workingDir, played });
  openLog(versionId, startedAt);
  const failure = pendingFailure;
  pendingFailure = null;
  try {
    for (let index = 0; index < STAGES.length - 1; index++) {
      // 让出一拍，界面能看到阶段一格一格推进，取消也有机会插进来。
      await Promise.resolve();
      if (isMockTaskCancelled(taskId)) {
        endLog(versionId, "cancelled");
        throw new IpcError("cancelled", "已取消");
      }
      emitPhase(taskId, index);
      pushLines(taskId, versionId, [line("launcher", "info", STAGES[index].label)]);
      if (index === 0 && offlineAs !== null) {
        pushLines(taskId, versionId, [line("launcher", "warn", `以离线方式进单人：${offlineAs} 本次游戏未验证账户，只能游玩单人游戏`)]);
      }
      // 降级启动不刷新登录，账户验证类的失败轮不到它；跳过启动前命令的那一次不会再因它失败；别的阶段的失败照常
      const skipped =
        failure !== null && ((offlineAs !== null && ACCOUNT_FAILURE_CODES.has(failure.code)) || (skipPreLaunch && failure.code === "pre_launch_failed"));
      if (failure && !skipped && FAILURE_STAGE[failure.code] === index) {
        pushLines(taskId, versionId, [line("launcher", "error", `启动失败：${failure.message}`)]);
        endLog(versionId, "failed");
        if (uuid !== null && ACCOUNT_FAILURE_CODES.has(failure.code)) accountFailures.set(uuid, failure.code);
        throw new IpcError(failure.code, failure.message, failure.params);
      }
      if (index === 4) {
        emitPhase(taskId, 4, { total: 0, finished: 0, bytes: 0, total_bytes: 0, speed: 0 });
      }
    }
  } catch (error) {
    sessions.delete(taskId);
    hold.release();
    throw error;
  } finally {
    endMockTask(taskId);
  }
  // 验证通过的一局说明账户已恢复，上一次的失败作废；降级的一局没经验证，记录在判定时已经消耗
  if (uuid !== null && offlineAs === null) accountFailures.delete(uuid);
  hold.setActivity("running");
  sessions.set(taskId, { sessionId: taskId, versionId, phase: "running", startedAt, runningSince: Date.now(), hold, gameDir, workingDir, played });
  emitPhase(taskId, STAGES.length - 1);
  pushLines(taskId, versionId, [line("game", "info", "[12:00:00] [main/INFO]: Loading Minecraft")]);
  return { pid: MOCK_PID, offline: offlineAs !== null };
}

/** 游戏退出的收尾：记游玩、崩溃时留报告，先放开占用再推退出事件，与后端顺序一致。 */
function finishGame(sessionId: string, exitCode: number | null, killed: boolean, durationMs: number): void {
  const occupant = sessions.get(sessionId);
  if (occupant === undefined || occupant.phase !== "running") throw new Error(`mock 里没有运行中的会话 ${sessionId}`);
  const { versionId } = occupant;
  const log = latestLog(versionId);
  if (log === undefined) throw new Error(`mock 丢了 ${versionId} 的会话日志`);
  const crashed = !killed && exitCode !== 0;
  const outcome: SessionOutcome = killed ? "killed" : crashed ? "crashed" : "exited";
  if (crashed) {
    const known = exitCode === null ? undefined : EXIT_CODES.get(exitCode);
    const tail = known !== undefined && known.nativeCrash ? NATIVE_CRASH_TAIL : CRASH_TAIL;
    pushLines(
      sessionId,
      versionId,
      tail.map((text) => line("game", text.includes(OOM_MARKER) ? "error" : text.includes("/WARN]") ? "warn" : "info", text)),
    );
  }
  const code = exitCode === null ? "未知" : String(exitCode);
  pushLines(sessionId, versionId, [line("launcher", crashed ? "error" : "info", `游戏${crashed ? "异常退出" : killed ? "已结束" : "已退出"}（退出码 ${code}）`)]);
  endLog(versionId, outcome);
  const exitedAt = Date.now();
  addPlay(occupant.gameDir, versionId, exitedAt, durationMs);
  if (crashed) {
    const warnings = pendingWarnings;
    pendingWarnings = [];
    crashes.set(versionId, {
      at: exitedAt,
      exit_code: exitCode,
      session_started_at: log.started_at,
      log_path: log.path,
      diagnoses: mockDiagnoses(log, exitCode),
      suspects: [],
      java: { major: 21, path: "C:/Program Files/Java/jdk-21/bin/java.exe", is_64bit: true },
      max_memory_mb: 4096,
      warnings,
      exit_code_note: exitCodeNote(exitCode),
      scanned_files: [{ kind: "session_log", path: log.path }],
    });
  }
  const { hold, played } = occupant;
  const auto = mockWorldBackupSettings().auto;
  // 收尾记账写完后再推退出事件，与后端同序：关着自动备份时实例占用同这一局一起从会话表放开，前端收到退出时已经可以改名、删除；
  // 开着时实例原地转成备份、基底当即放开，这期间实例不能改名、删除或再次启动，基底能启动
  if (auto) hold.intoBackup();
  else hold.release();
  sessions.delete(sessionId);
  const payload: GameExitEvent = { session_id: sessionId, version_id: versionId, exit_code: exitCode, crashed, killed, duration_ms: durationMs };
  emitMockEvent(GAME_EXIT_EVENT, payload);
  if (!auto) return;
  const finish = () => {
    const backedUp = autoBackupMockWorlds(versionId, played);
    hold.release();
    const backup: WorldBackupEvent = { session_id: sessionId, instance_id: versionId, backed_up: backedUp, failed: [] };
    emitMockEvent(WORLD_BACKUP_EVENT, backup);
  };
  const pause = pausedAutoBackup;
  pausedAutoBackup = null;
  if (pause === null) finish();
  else pause(finish);
}

/** 接过下一次自动备份的收尾；null 为退出后当场做完。 */
let pausedAutoBackup: ((finish: () => void) => void) | null = null;

/** 下一次游戏退出后的自动备份停在半路，调返回的函数才做完：看备份期间的占用时用，平时退出后当场做完。 */
export function pauseNextMockAutoBackup(): () => void {
  let finish: (() => void) | null = null;
  pausedAutoBackup = (rest) => {
    finish = rest;
  };
  return () => {
    if (finish === null) throw new Error("mock：自动备份还没开始");
    finish();
  };
}

/**
 * 模拟游戏自己退出（退出码非 0 即崩溃）。durationMs 缺省为从进程起来到现在。不给 instanceId 时要求恰好一局在运行，
 * 给了就结束这个实例运行中的那一局。
 */
export function endMockGame(exitCode: number | null, durationMs?: number, instanceId?: string): void {
  const running = [...sessions.values()].filter((o) => o.phase === "running" && (instanceId === undefined || o.versionId === instanceId));
  const target = running[0];
  if (target === undefined) throw new Error(instanceId === undefined ? "mock 里没有运行中的游戏" : `mock 里「${instanceId}」没有运行中的游戏`);
  if (running.length > 1) throw new Error(`mock 里有 ${running.length} 局在运行，请指明结束哪个实例的`);
  finishGame(target.sessionId, exitCode, false, durationMs === undefined ? Date.now() - target.runningSince : durationMs);
}

/** 下一次改名或删除时游玩记录没跟上的原因；null 为照常。 */
let pendingRecordsFailure: string | null = null;
let playRecordsUnreadable: string | null = null;
const PLAYTIME_PATH = `${MOCK_DATA_DIR}\\playtime.json`;

/**
 * 下一次改名或删除时游玩记录没跟上（模拟 playtime.json 读写失败）：目录、侧栏固定与当前选中照常改好，命令报
 * play_records_failed。后端会把没改成的记录留在待补队列、下一次读写时补上，前端随即重扫列表就会读到，
 * 所以 mock 里记录照样迁移，只是命令报这个码。
 */
export function failNextMockPlayRecords(cause = "拒绝访问。 (os error 5)"): void {
  pendingRecordsFailure = cause;
}

/** 取走待报的游玩记录失败原因，只报一次。 */
export function takeMockPlayRecordsFailure(): string | null {
  const cause = pendingRecordsFailure;
  pendingRecordsFailure = null;
  return cause;
}

/** 下一份崩溃报告的启动提醒（模拟启动时查出的同步盘、角色名过长、JVM 内存写法等）；复位时清空。 */
export function setMockLaunchWarnings(codes: LaunchWarningCode[]): void {
  pendingWarnings = [...codes];
}

/** 下一次启动在对应阶段以该失败码失败。 */
export function failNextMockLaunch(code: string, params: Record<string, string | number | LaunchCauseDto>, message = `模拟的启动失败 ${code}`): void {
  if (!isFailureStageCode(code)) throw new Error(`未知的启动失败码 ${code}`);
  pendingFailure = { code, message, params };
}

function isFailureStageCode(code: string): code is FailureCode {
  return Object.hasOwn(FAILURE_STAGE, code);
}

/** 最近一次通过了参数与直达检查的 launch_game 带的 quickPlay；普通启动为 null。 */
export function lastMockQuickPlay(): QuickPlayArg | null {
  return lastQuickPlay;
}

/** 模拟 playtime.json 读不懂：实例列表照常返回、每个实例带上原因，游玩统计报错；cause 是解析器给的那一段，传 null 恢复。 */
export function setMockPlayRecordsUnreadable(cause: string | null): void {
  playRecordsUnreadable = cause;
}

/** playtime.json 读不懂的原因；读得懂为 null。 */
export function mockPlayRecordsError(): FailureReasonDto | null {
  return playRecordsUnreadable === null ? null : { kind: "play_records", path: PLAYTIME_PATH, error: playRecordsUnreadable };
}

/** 诊断 mock 读取用。 */
/** 当前游戏目录里某实例的累计游玩（分钟向下取整）与上次游玩；没玩过为 null。实例 mock 的列表据此给出游玩时长。 */
export function mockPlaySummary(versionId: string): { playtime_min: number; last_played_at: number } | null {
  const book = currentBook();
  if (book === undefined) return null;
  const total = book.totals.get(versionId);
  if (total === undefined) return null;
  return { playtime_min: Math.floor(total.totalMs / MS_PER_MINUTE), last_played_at: total.lastPlayedAt };
}

export function mockLaunchLog(versionId: string): LaunchLogDto | null {
  const log = latestLog(versionId);
  return log === undefined ? null : log;
}

/** 保留着的各局，新的在前。 */
export function mockLaunchSessions(versionId: string): LaunchSessionDto[] {
  return (logs.get(versionId) ?? []).map((log) => ({ started_at: log.started_at, ended: log.ended, latest: log.path.endsWith("/latest.log") })).reverse();
}

/** 开始于 startedAt 的那一局；已被轮换淘汰为 null。 */
export function mockSessionLog(versionId: string, startedAt: number): LaunchLogDto | null {
  const log = logs.get(versionId)?.find((l) => l.started_at === startedAt);
  return log === undefined ? null : log;
}

/**
 * 直接放进一个实例保留着的几局日志（旧的在前，最后一份是 latest.log），超出保留份数的从旧的丢起；测试与截图用，
 * 不经过启动。路径按后端的轮换规则给出。
 */
export function seedMockLaunchLogs(versionId: string, sessions: readonly Omit<LaunchLogDto, "path">[]): void {
  const kept = sessions.slice(-KEEP_SESSION_LOGS);
  logs.set(
    versionId,
    kept.map((log, i) => ({ ...log, path: sessionLogPath(versionId, i === kept.length - 1 ? "latest.log" : `${log.started_at}.log`) })),
  );
}

export function mockCrashReport(versionId: string): CrashReportDto | null {
  const report = crashes.get(versionId);
  return report === undefined ? null : report;
}

/** 去掉一个游戏目录里某实例的累计与每日记录。只剩这个实例的日子一并删掉，免得统计里多出零分钟的一天。 */
function forgetPlay(book: PlayBook, versionId: string): void {
  book.totals.delete(versionId);
  for (const [date, day] of [...book.days.entries()]) {
    day.delete(versionId);
    if (day.size === 0) book.days.delete(date);
  }
}

/**
 * 实例删除后去掉它的游玩记录、会话日志与崩溃报告，之后新建的同名实例从零开始。后端的游玩记录在数据目录里按游戏目录与
 * 实例 id 记，删除时显式清掉当前游戏目录下的那一份，别的游戏目录里的同名实例不受影响；日志与崩溃报告在实例目录里，随目录
 * 一起没了。
 */
export function forgetMockLaunchRecords(versionId: string): void {
  const book = currentBook();
  if (book !== undefined) forgetPlay(book, versionId);
  logs.delete(versionId);
  crashes.delete(versionId);
}

/** 实例目录改名后，日志与报告里记的路径指向新目录。 */
function relocated(path: string, from: string, to: string): string {
  return path.replace(`/versions/${from}/`, `/versions/${to}/`);
}

function moveKey<V>(map: Map<string, V>, from: string, to: string, adjust: (value: V) => V = (value) => value): void {
  const value = map.get(from);
  if (value === undefined) return;
  map.delete(from);
  map.set(to, adjust(value));
}

/**
 * 实例改名后它的游玩记录、会话日志与崩溃报告跟到新名字下：游玩记录由后端显式迁移（只迁当前游戏目录下的），日志与报告随
 * 实例目录一起改名。新名字下原有的记录先清掉，与后端迁移游玩记录的做法一致。
 */
export function renameMockLaunchRecords(from: string, to: string): void {
  if (from === to) return;
  forgetMockLaunchRecords(to);
  const book = currentBook();
  if (book !== undefined) {
    moveKey(book.totals, from, to);
    for (const day of book.days.values()) moveKey(day, from, to);
  }
  moveKey(logs, from, to, (kept) => kept.map((log) => ({ ...log, path: relocated(log.path, from, to) })));
  moveKey(crashes, from, to, (report) => ({
    ...report,
    log_path: report.log_path === null ? null : relocated(report.log_path, from, to),
    scanned_files: report.scanned_files.map((file) => ({ ...file, path: relocated(file.path, from, to) })),
  }));
}

function rankMinutes(totals: Map<string, number>): InstanceMinutesDto[] {
  return [...totals.entries()]
    .sort(([aId, aMs], [bId, bMs]) => bMs - aMs || (aId < bId ? -1 : aId > bId ? 1 : 0))
    .map(([version_id, ms]) => ({ version_id, minutes: Math.floor(ms / MS_PER_MINUTE) }));
}

function canonicalDate(text: string): string | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(text)) return null;
  const [y, m, d] = text.split("-").map(Number);
  const date = new Date(y, m - 1, d);
  return date.getFullYear() === y && date.getMonth() === m - 1 && date.getDate() === d ? text : null;
}

function playStats(args: MockArgs): PlayStatsDto {
  const raw = args.range;
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw argError("play_stats", "range");
  const range = raw as Record<string, unknown>;
  if (typeof range.from !== "string" || typeof range.to !== "string") throw argError("play_stats", "range");
  const from = canonicalDate(range.from);
  const to = canonicalDate(range.to);
  if (from === null || to === null || from > to) {
    throw new IpcError("invalid_argument", `统计区间 ${range.from} 至 ${range.to} 无效：日期须为 YYYY-MM-DD，且起点不晚于终点`, {
      from: range.from,
      to: range.to,
    });
  }
  if (playRecordsUnreadable !== null) throw new IpcError("instance_failed", `解析 游玩记录 失败: ${PLAYTIME_PATH}`, { causes: [playRecordsUnreadable] });
  const totals = new Map<string, number>();
  const days: PlayDayDto[] = [];
  // 统计只看当前游戏目录；没记过的目录与后端一样读作一本空账。
  const book = currentBook();
  const recorded = book === undefined ? [] : [...book.days.entries()];
  for (const [date, perInstance] of recorded.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
    if (date < from || date > to) continue;
    let dayMs = 0;
    for (const [id, ms] of perInstance) {
      accumulate(totals, id, ms);
      dayMs += ms;
    }
    days.push({ date, minutes: Math.floor(dayMs / MS_PER_MINUTE), instances: rankMinutes(perInstance) });
  }
  const totalMs = [...totals.values()].reduce((a, b) => a + b, 0);
  return { from, to, days, total_minutes: Math.floor(totalMs / MS_PER_MINUTE), instances: rankMinutes(totals) };
}

export const handlers: MockHandlers = {
  launch_game: launchGame,
  // 与后端一样只按会话 id 查运行中的那一局：查不到、或还在加载（用 cancel_task 取消）都是空操作
  stop_game: (args) => {
    const sessionId = stringArg("stop_game", args, "sessionId");
    const occupant = sessions.get(sessionId);
    if (occupant?.phase === "running") finishGame(sessionId, 1, true, Date.now() - occupant.runningSince);
  },
  // 页面刷新即后端重开，内存里的游戏随之没了，也没有上次留下的记录：开机这一问永远是空的。接回的样子由测试改写这条命令来看
  running_game: (): RunningGameDto => ({ games: [], broken_records: [] }),
  play_stats: playStats,
};

export function reset(): void {
  sessions = new Map();
  pausedAutoBackup = null;
  pendingFailure = null;
  accountFailures = new Map();
  lastQuickPlay = null;
  pendingRecordsFailure = null;
  playRecordsUnreadable = null;
  pendingWarnings = [];
  logs = new Map();
  crashes = new Map();
  seedPlay();
}

seedPlay();
