import type {
  AfterLaunch,
  ConfigDto,
  DefaultResolutionDto,
  DownloadSourcePolicy,
  GameDirectoryDto,
  GameDirectoryProblem,
  GlobalEnvVarDto,
  IsolationPolicy,
  MemorySettings,
  NamedDirectoryDto,
  UiLanguage,
  WorldBackupSettings,
} from "../../config";
import { checkProxyHost, normalizeProxyHost, PROXY_MODES, PROXY_PORT_RANGE, UI_LANGUAGES } from "../../config";
import { IpcError } from "../../errors";
import type { UsageNoticeAcceptanceDto } from "../../system";
import { GAME_DIR_CHANGED_ERROR_CODE } from "../../tasks";
import type { MockArgs, MockHandlers, MockPersist } from "../types";

export const MOCK_DATA_DIR = "D:\\Games\\Launcher";
const DEFAULT_GAME_DIR = `${MOCK_DATA_DIR}\\.minecraft`;
// 真后端给默认目录显示界面语言下的产品名；ipc/ 引用不到品牌常量，mock 用中性名字。
const DEFAULT_DIR_NAME: Readonly<Record<UiLanguage, string>> = { "zh-CN": "默认目录", "en-US": "Default directory", "zh-TW": "預設目錄" };

// mock 的「磁盘」：这些目录视为存在。真后端限时探测磁盘，这里用集合代替。
const SEED_DISK = [DEFAULT_GAME_DIR, "C:\\Users\\player\\AppData\\Roaming\\.minecraft", "D:\\HMCL\\.minecraft"];
// 带 versions 文件夹（已有游戏文件）的目录。
const SEED_WITH_VERSIONS = ["C:\\Users\\player\\AppData\\Roaming\\.minecraft", "D:\\HMCL\\.minecraft"];
// 这些目录 versions 下的版本名。真后端逐个目录数盘，这里写死；移动实例按它判重名、认可复用的基底，移进来的实例记在后面。
// 当前目录的实例由实例 mock 管，不在这里。
const SEED_VERSIONS: readonly (readonly [path: string, names: readonly string[]])[] = [
  ["C:\\Users\\player\\AppData\\Roaming\\.minecraft", ["1.21.1", "1.20.1", "1.8.9"]],
  [
    "D:\\HMCL\\.minecraft",
    ["樱花生存", "1.21.1", "1.20.1", "1.19.2", "1.18.2", "1.16.5", "1.12.2", "1.7.10", "fabric-loader-0.16.5-1.21.1", "1.20.1-forge-47.3.0", "空岛生存", "建筑服"],
  ],
];

function seedVersions(): Map<string, string[]> {
  return new Map(SEED_VERSIONS.map(([path, names]) => [norm(path), [...names]]));
}
// 「发现其它启动器目录」会探到的候选；只报告盘上存在且尚未记录的。官方启动器的名字按界面语言给。
const OFFICIAL_DIRECTORY_NAME: Readonly<Record<UiLanguage, string>> = { "zh-CN": "官方启动器", "en-US": "Minecraft Launcher", "zh-TW": "Minecraft 啟動器" };
const discoverable = (language: UiLanguage): NamedDirectoryDto[] => [
  { name: OFFICIAL_DIRECTORY_NAME[language], path: "C:\\Users\\player\\AppData\\Roaming\\.minecraft" },
  { name: "HMCL", path: "D:\\HMCL\\.minecraft" },
  { name: "PCL2", path: "E:\\Plain Craft Launcher 2\\.minecraft" },
];

const DOWNLOAD_SOURCES: readonly DownloadSourcePolicy[] = ["auto", "official_first", "mirror_first"];
const ISOLATION_POLICIES: readonly IsolationPolicy[] = [
  "disabled",
  "mod_loaders_only",
  "non_release_only",
  "mod_loaders_and_non_release",
  "all",
];
const AFTER_LAUNCH: readonly AfterLaunch[] = ["keep", "minimize", "close"];
const DEFAULT_JAVA_AUTO = "auto";
/** 存档备份两项的取值范围，与后端命令层的校验一致。 */
const KEEP_PER_WORLD_RANGE = { min: 1, max: 50 } as const;
const MAX_TOTAL_GB_RANGE = { min: 1, max: 1000 } as const;
/** 下载速度上限的范围（字节/秒），与后端命令层的校验一致。 */
const SPEED_LIMIT_RANGE = { min: 104_858, max: 1000 * 1024 * 1024 } as const;

function seedConfig(): ConfigDto {
  return {
    game_dir: DEFAULT_GAME_DIR,
    default_game_dir: DEFAULT_GAME_DIR,
    data_dir: MOCK_DATA_DIR,
    download_source: "auto",
    version_list_source: "auto",
    download_concurrency: 64,
    limit_download_speed: false,
    download_speed_limit: 4 * 1024 * 1024,
    memory: { max_mb: 4096, min_mb: null, auto: true },
    isolation_policy: "mod_loaders_and_non_release",
    has_client_id: true,
    microsoft_login_available: true,
    auto_download_java: true,
    download_restricted_curseforge_files: false,
    watch_downloads_for_curseforge_files: false,
    default_java: DEFAULT_JAVA_AUTO,
    default_resolution: null,
    default_fullscreen: false,
    global_jvm_args: [],
    global_env_vars: [],
    shared_screenshots: false,
    after_launch: "minimize",
    check_updates: true,
    cache_directory: null,
    selected_version: null,
    skipped_update_version: null,
    notified_update_version: null,
    language: "zh-CN",
    extra_java_paths: [],
    prefer_dedicated_gpu: false,
    skip_accessibility_onboarding: true,
    follow_system_game_language: true,
    new_instance_template: true,
    world_backup: { auto: true, keep_per_world: 5, max_total_gb: 20 },
    proxy_mode: "system",
    proxy_host: "",
    proxy_port: null,
  };
}

let config: ConfigDto = seedConfig();
let extras: NamedDirectoryDto[] = [];
let disk = new Set(SEED_DISK.map(norm));
let withVersions = new Set(SEED_WITH_VERSIONS.map(norm));
let versions = seedVersions();
let firstRunCompleted = false;
/** 与后端配置的 usage_notice 一致：确认过的须知版本与时刻，没确认过为 null。 */
let usageNotice: UsageNoticeAcceptanceDto | null = null;

/**
 * 与后端 FirstRunBaseline 一致：首次启动向导第一步之前的目录记录。第一步可以提交不止一次（回到第一步改了再离开），
 * 每次都从它出发，上一次设下的当前目录、收下的文件夹不叠加进来。只在内存里，不随模拟数据持久化（后端同样只在进程内）。
 */
interface FirstRunBaseline {
  gameDir: string;
  extras: NamedDirectoryDto[];
  /** 向导之前的当前目录那时在盘上是否存在；第一次提交可能就在那里建了目录，事后看盘分不清。 */
  currentExists: boolean;
}

let firstRunBaseline: FirstRunBaseline | null = null;

/** 与后端 same_path 一致：大小写不敏感，抹平 / 与 \ 的混用和末尾分隔符。 */
function norm(path: string): string {
  return path.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
}

export function samePath(a: string, b: string): boolean {
  return norm(a) === norm(b);
}

/** path 就是 dir 或在它下面，同一套大小写与分隔符口径。 */
export function isMockPathWithin(path: string, dir: string): boolean {
  const [p, d] = [norm(path), norm(dir)];
  return p === d || p.startsWith(`${d}\\`);
}

/** 与后端 validate_game_dir 一致：去空白后不能为空、不能含 !、必须是绝对路径。返回规整后的路径。 */
export function validateGameDir(raw: string): string {
  const path = raw.trim();
  let problem: GameDirectoryProblem | null = null;
  if (path === "") problem = "empty";
  else if (path.includes("!")) problem = "contains_bang";
  else if (!/^([A-Za-z]:[\\/]|\\\\)/.test(path)) problem = "not_absolute";
  if (problem) throw invalidGameDir(path, problem);
  return path;
}

const PROBLEM_TEXT: Record<GameDirectoryProblem, string> = {
  empty: "路径为空",
  not_absolute: "不是绝对路径",
  contains_bang: "路径中包含「!」，Java 将无法读取该目录中的游戏文件",
  unavailable: "当前无法访问此位置",
};

function invalidGameDir(path: string, problem: GameDirectoryProblem): IpcError {
  return new IpcError("invalid_game_directory", `游戏目录 ${path} 不可用：${PROBLEM_TEXT[problem]}`, { path, problem });
}

/** 与后端 directory_name 一致：默认目录记下的若是某种语言的默认名，仍按此刻的界面语言显示。 */
function directoryName(path: string): string {
  const named = extras.find((d) => samePath(d.path, path));
  const unnamed = named === undefined || Object.values(DEFAULT_DIR_NAME).includes(named.name);
  if (unnamed && samePath(path, DEFAULT_GAME_DIR)) return DEFAULT_DIR_NAME[config.language];
  if (named) return named.name;
  const parts = path.split(/[\\/]/).filter(Boolean);
  const label = parts[parts.length - 1] === ".minecraft" ? parts[parts.length - 2] : parts[parts.length - 1];
  // 盘根这类没有任何一级名字的路径，显示路径本身。
  return label === undefined ? path : label;
}

/** 当前游戏目录。 */
/** 模拟配置里的界面语言：别的处理函数要按语言造数据时取它。 */
export function mockUiLanguage(): UiLanguage {
  return config.language;
}

export function mockGameDir(): string {
  return config.game_dir;
}

/**
 * 与后端 ensure_game_dir 同口径：按实例名动手的任务命令带来的 gameDir（入队那一刻的游戏目录）不是当前目录时报
 * game_dir_changed，什么都不动。调用方与后端同序，放在占住实例、登记任务之前。缺这个参数是 Tauri 自己的参数错误。
 */
export function ensureMockGameDir(args: MockArgs, command: string): void {
  const expected = args.gameDir;
  if (typeof expected !== "string") throw tauriArgError(command, "gameDir", "missing required key gameDir");
  const current = config.game_dir;
  if (samePath(expected, current)) return;
  throw new IpcError(GAME_DIR_CHANGED_ERROR_CODE, `当前游戏目录与发起任务时的目录不一致（发起时为 ${expected}，当前为 ${current}）`, { expected, current });
}

/** 游戏目录的显示名，与目录列表同一规则；还没记录的文件夹也按它推。 */
export function mockGameDirectoryName(path: string): string {
  return directoryName(path);
}

/** 当前目录或已记录的额外目录。 */
export function isKnownMockGameDirectory(path: string): boolean {
  return samePath(path, config.game_dir) || extras.some((d) => samePath(d.path, path));
}

/**
 * 移动实例的目标，与后端同一口径：路径规则同游戏目录；已记录的目录此刻访问不到报 unavailable，
 * 没记录的可以还不存在（移动时建出来）。返回规整后的路径。
 */
export function validateMockMoveTarget(raw: string): string {
  const path = validateGameDir(raw);
  if (isKnownMockGameDirectory(path) && !disk.has(norm(path))) throw invalidGameDir(path, "unavailable");
  return path;
}

/** 别的游戏目录 versions 下的版本名；当前目录的实例由实例 mock 管，这里只有种子与移进来的。 */
export function mockDirectoryVersions(path: string): readonly string[] {
  const names = versions.get(norm(path));
  return names === undefined ? [] : names;
}

/** 实例移进 path 后：目录建出来（含 versions），版本名记上，目录列表的版本数随之变。 */
export function recordMockMovedVersions(path: string, names: readonly string[]): void {
  const key = norm(path);
  disk.add(key);
  withVersions.add(key);
  const listed = versions.get(key);
  const known = listed === undefined ? [] : listed;
  versions.set(key, [...known, ...names.filter((n) => !known.some((k) => k.toLowerCase() === n.toLowerCase()))]);
}

export function addExtraDirectory(name: string, path: string): void {
  if (samePath(path, config.game_dir)) return;
  const existing = extras.find((d) => samePath(d.path, path));
  if (existing) existing.name = name;
  else extras.push({ name, path });
}

/** 实例改名或删除时当前选中跟着走（to 为 null 即删除后不再选中），与后端改实例引用的规则一致。 */
export function followMockSelection(from: string, to: string | null): void {
  if (config.selected_version === from) config.selected_version = to;
}

/** 与后端 switch_game_directory 一致：原目录在盘上存在才收进额外目录。 */
export function switchGameDirectory(next: string): void {
  replaceCurrentDirectory(next, disk.has(norm(config.game_dir)));
}

function replaceCurrentDirectory(next: string, previousExists: boolean): void {
  const previous = config.game_dir;
  if (samePath(previous, next)) return;
  extras = extras.filter((d) => !samePath(d.path, next));
  if (previousExists && !extras.some((d) => samePath(d.path, previous))) {
    extras.push({ name: directoryName(previous), path: previous });
  }
  config.game_dir = next;
}

/** 首次启动第一步的基线：第一次提交时（建目录之前）记下，之后的提交都用这一份。 */
export function firstRunBaselineOnce(): FirstRunBaseline {
  if (firstRunBaseline === null) {
    firstRunBaseline = { gameDir: config.game_dir, extras: extras.map((d) => ({ ...d })), currentExists: disk.has(norm(config.game_dir)) };
  }
  return firstRunBaseline;
}

/** 与后端 complete_first_run 一致：回到基线，再把选定的目录设为当前；收下勾选的文件夹由调用方接着做。 */
export function applyFirstRunDirectory(baseline: FirstRunBaseline, gameDir: string): void {
  config.game_dir = baseline.gameDir;
  extras = baseline.extras.map((d) => ({ ...d }));
  replaceCurrentDirectory(gameDir, baseline.currentExists);
}

/** 首次启动提交用：建目录（加入假磁盘）。 */
export function createDirectory(path: string): void {
  disk.add(norm(path));
}

export function isFirstRunCompleted(): boolean {
  return firstRunCompleted;
}

export function markFirstRunCompleted(): void {
  firstRunCompleted = true;
}

export function usageNoticeAcceptance(): UsageNoticeAcceptanceDto | null {
  return usageNotice === null ? null : { ...usageNotice };
}

/** 与后端 accept_usage_notice 一致：替换之前的记录，时刻取此刻。版本号的校验由调用方做。 */
export function recordUsageNoticeAcceptance(version: number): void {
  usageNotice = { version, accepted_at: Date.now() };
}

/** 解析带名目录：路径按游戏目录规则，名字去空白后不能为空。 */
export function parseNamedDirectory(raw: unknown, command: string): NamedDirectoryDto {
  const dto = requireStruct(raw, ["name", "path"], command, "extraDirectories");
  if (typeof dto.name !== "string" || typeof dto.path !== "string") throw tauriArgError(command, "extraDirectories", "name 与 path 须为字符串");
  const path = validateGameDir(dto.path);
  const name = dto.name.trim();
  if (name === "") throw new IpcError("invalid_argument", `目录 ${path} 的名称不能为空`);
  return { name, path };
}

/** Tauri 自己的参数反序列化错误：到前端是纯字符串，归一后 code 为 unknown。 */
export function tauriArgError(command: string, arg: string, reason: string): IpcError {
  return new IpcError("unknown", `invalid args \`${arg}\` for command \`${command}\`: ${reason}`);
}

/** 按 deny_unknown_fields 的结构体检查：必须是对象，不许有多余字段，缺字段同样是参数错误。 */
export function requireStruct(raw: unknown, fields: readonly string[], command: string, arg: string): Record<string, unknown> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw tauriArgError(command, arg, "expected a struct");
  const record = raw as Record<string, unknown>;
  const extra = Object.keys(record).find((key) => !fields.includes(key));
  if (extra) throw tauriArgError(command, arg, `unknown field \`${extra}\``);
  return record;
}

export function requireString(args: MockArgs, key: string, command: string): string {
  const value = args[key];
  if (typeof value !== "string") throw tauriArgError(command, key, `missing required key ${key}`);
  return value;
}

function parseMemory(raw: unknown): MemorySettings {
  const record = requireStruct(raw, ["max_mb", "min_mb", "auto"], "update_config", "memory");
  if (typeof record.max_mb !== "number") throw tauriArgError("update_config", "memory", "missing field `max_mb`");
  if (typeof record.auto !== "boolean") throw tauriArgError("update_config", "memory", "missing field `auto`");
  // serde 对缺省的 Option 字段按 None 处理，与显式 null 等价。
  const min = record.min_mb === undefined ? null : record.min_mb;
  if (min !== null && typeof min !== "number") throw tauriArgError("update_config", "memory", "invalid type for `min_mb`");
  if (record.max_mb < 1024) throw new IpcError("invalid_argument", `最大内存不能低于 1024 MB，收到 ${record.max_mb}`);
  if (min !== null && (min < 1 || min > record.max_mb)) {
    throw new IpcError("invalid_argument", `最小内存须在 1 到最大内存 ${record.max_mb} MB 之间，收到 ${min}`);
  }
  return { max_mb: record.max_mb, min_mb: min, auto: record.auto };
}

/** 与后端 WorldBackupInput 一致：deny_unknown_fields，三项都必须给；类型不对是 Tauri 参数错误，越界是 invalid_argument。 */
function parseWorldBackup(raw: unknown): WorldBackupSettings {
  const record = requireStruct(raw, ["auto", "keep_per_world", "max_total_gb"], "update_config", "worldBackup");
  if (typeof record.auto !== "boolean") throw tauriArgError("update_config", "worldBackup", "missing field `auto`");
  const count = (key: "keep_per_world" | "max_total_gb"): number => {
    const value = record[key];
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0) throw tauriArgError("update_config", "worldBackup", `missing field \`${key}\``);
    return value;
  };
  const keep = count("keep_per_world");
  const total = count("max_total_gb");
  if (keep < KEEP_PER_WORLD_RANGE.min || keep > KEEP_PER_WORLD_RANGE.max) {
    throw new IpcError("invalid_argument", `每个存档保留的自动备份份数须在 ${KEEP_PER_WORLD_RANGE.min} 到 ${KEEP_PER_WORLD_RANGE.max} 之间，收到 ${keep}`, {
      field: "world_backup.keep_per_world",
      value: keep,
    });
  }
  if (total < MAX_TOTAL_GB_RANGE.min || total > MAX_TOTAL_GB_RANGE.max) {
    throw new IpcError("invalid_argument", `备份总量上限（GB）须在 ${MAX_TOTAL_GB_RANGE.min} 到 ${MAX_TOTAL_GB_RANGE.max} 之间，收到 ${total}`, {
      field: "world_backup.max_total_gb",
      value: total,
    });
  }
  return { auto: record.auto, keep_per_world: keep, max_total_gb: total };
}

/** 存档备份的当前设置；实例 mock 备份完按它清理旧的自动备份。 */
export function mockWorldBackupSettings(): WorldBackupSettings {
  return config.world_backup;
}

/** 新实例是否沿用默认设置；实例 mock 的 template_info 与套用默认设置都按它。 */
export function mockNewInstanceTemplate(): boolean {
  return config.new_instance_template;
}

/** 受限的 CurseForge 文件是否改从拼出的 CDN 地址下载；整合包 mock 的受限夹具按它决定报不报 distribution_blocked。 */
export function mockDownloadRestrictedCurseforgeFiles(): boolean {
  return config.download_restricted_curseforge_files;
}

/** 手动下载清单打开期间是否自动认领下载文件夹里的文件；整合包 mock 的 claim_blocked_files_from_downloads 按它决定报不报 invalid_argument。 */
export function mockWatchDownloadsForCurseforgeFiles(): boolean {
  return config.watch_downloads_for_curseforge_files;
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[], what: string): T {
  if (!allowed.includes(value as T)) throw new IpcError("invalid_argument", `未知${what} ${String(value)}`);
  return value as T;
}

/** 盘上存在的 java 可执行文件，由 Java mock 维护；默认 Java 只能指向它们之一（真后端要求文件存在）。 */
let knownJava = new Set<string>();

export function setMockJavaPaths(paths: readonly string[]): void {
  knownJava = new Set(paths.map(norm));
}

/** 与后端 add_extra_java_path 一致：按不区分大小写的路径去重，已有时不动。 */
export function addMockExtraJavaPath(path: string): void {
  if (config.extra_java_paths.some((p) => samePath(p, path))) return;
  config = { ...config, extra_java_paths: [...config.extra_java_paths, path] };
}

/** 与后端 remove_extra_java_path 一致：默认 Java 正是被移除的那个时改回自动选择。 */
export function removeMockExtraJavaPath(path: string): { removed: boolean; default_reset: boolean } {
  const kept = config.extra_java_paths.filter((p) => !samePath(p, path));
  const removed = kept.length !== config.extra_java_paths.length;
  const defaultReset = removed && config.default_java !== DEFAULT_JAVA_AUTO && samePath(config.default_java, path);
  config = { ...config, extra_java_paths: kept, default_java: defaultReset ? DEFAULT_JAVA_AUTO : config.default_java };
  return { removed, default_reset: defaultReset };
}

// 先把所有字段校验完再一次性写入，与后端「有一个不合法就整体拒绝」一致。
function updateConfig(args: MockArgs): void {
  const next: ConfigDto = { ...config, memory: { ...config.memory }, world_backup: { ...config.world_backup } };
  if (args.downloadSource !== undefined) next.download_source = oneOf(args.downloadSource, DOWNLOAD_SOURCES, "下载源策略");
  if (args.versionListSource !== undefined) next.version_list_source = oneOf(args.versionListSource, DOWNLOAD_SOURCES, "下载源策略");
  if (args.downloadConcurrency !== undefined) {
    const value = args.downloadConcurrency;
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
      throw tauriArgError("update_config", "downloadConcurrency", "expected usize");
    }
    if (value < 1 || value > 256) throw new IpcError("invalid_argument", `同时下载的文件数须在 1 到 256 之间，收到 ${value}`);
    next.download_concurrency = value;
  }
  if (args.limitDownloadSpeed !== undefined) next.limit_download_speed = requireBoolean(args, "limitDownloadSpeed");
  if (args.downloadSpeedLimit !== undefined) {
    const value = args.downloadSpeedLimit;
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
      throw tauriArgError("update_config", "downloadSpeedLimit", "expected u64");
    }
    if (value < SPEED_LIMIT_RANGE.min || value > SPEED_LIMIT_RANGE.max) {
      throw new IpcError("invalid_argument", `下载速度上限须在 ${SPEED_LIMIT_RANGE.min} 到 ${SPEED_LIMIT_RANGE.max} 字节/秒之间，收到 ${value}`);
    }
    next.download_speed_limit = value;
  }
  if (args.memory !== undefined) next.memory = parseMemory(args.memory);
  if (args.isolationPolicy !== undefined) next.isolation_policy = oneOf(args.isolationPolicy, ISOLATION_POLICIES, "隔离档位");
  if (args.autoDownloadJava !== undefined) next.auto_download_java = requireBoolean(args, "autoDownloadJava");
  if (args.downloadRestrictedCurseforgeFiles !== undefined) {
    next.download_restricted_curseforge_files = requireBoolean(args, "downloadRestrictedCurseforgeFiles");
  }
  if (args.watchDownloadsForCurseforgeFiles !== undefined) {
    next.watch_downloads_for_curseforge_files = requireBoolean(args, "watchDownloadsForCurseforgeFiles");
  }
  if (args.cacheDirectory !== undefined) next.cache_directory = requireString(args, "cacheDirectory", "update_config");
  const clearClientId = args.clearClientId !== undefined && requireBoolean(args, "clearClientId");
  if (args.clientId !== undefined && clearClientId) throw new IpcError("invalid_argument", "clientId 与 clearClientId 不能同时提供");
  if (args.clientId !== undefined) {
    if (requireString(args, "clientId", "update_config").trim() === "") throw new IpcError("invalid_argument", "client_id 不能为空");
    next.has_client_id = true;
    next.microsoft_login_available = true;
  }
  // 假后端当作带着内嵌 client_id 的构建：清掉以后微软登录照常可用
  if (clearClientId) next.has_client_id = false;
  if (args.selectedVersion !== undefined) next.selected_version = requireString(args, "selectedVersion", "update_config");
  if (args.afterLaunch !== undefined) next.after_launch = oneOf(args.afterLaunch, AFTER_LAUNCH, "的启动后行为");
  if (args.checkUpdates !== undefined) next.check_updates = requireBoolean(args, "checkUpdates");
  if (args.defaultJava !== undefined) next.default_java = parseDefaultJava(requireString(args, "defaultJava", "update_config"));
  const clearDefaultRes = args.clearDefaultResolution !== undefined && requireBoolean(args, "clearDefaultResolution");
  if (args.defaultResolution !== undefined && clearDefaultRes) {
    throw new IpcError("invalid_argument", "defaultResolution 与 clearDefaultResolution 不能同时提供");
  }
  if (args.defaultResolution !== undefined) next.default_resolution = parseDefaultResolution(args.defaultResolution);
  if (clearDefaultRes) next.default_resolution = null;
  if (args.defaultFullscreen !== undefined) next.default_fullscreen = requireBoolean(args, "defaultFullscreen");
  if (args.globalJvmArgs !== undefined) next.global_jvm_args = parseGlobalJvmArgs(args.globalJvmArgs);
  if (args.globalEnvVars !== undefined) next.global_env_vars = parseGlobalEnvVars(args.globalEnvVars);
  if (args.sharedScreenshots !== undefined) next.shared_screenshots = requireBoolean(args, "sharedScreenshots");
  if (args.skippedUpdateVersion !== undefined) {
    next.skipped_update_version = requireString(args, "skippedUpdateVersion", "update_config");
  }
  if (args.notifiedUpdateVersion !== undefined) {
    next.notified_update_version = requireString(args, "notifiedUpdateVersion", "update_config");
  }
  if (args.language !== undefined) next.language = oneOf(args.language, UI_LANGUAGES, "的界面语言");
  if (args.preferDedicatedGpu !== undefined) next.prefer_dedicated_gpu = requireBoolean(args, "preferDedicatedGpu");
  if (args.skipAccessibilityOnboarding !== undefined) next.skip_accessibility_onboarding = requireBoolean(args, "skipAccessibilityOnboarding");
  if (args.followSystemGameLanguage !== undefined) next.follow_system_game_language = requireBoolean(args, "followSystemGameLanguage");
  if (args.newInstanceTemplate !== undefined) next.new_instance_template = requireBoolean(args, "newInstanceTemplate");
  if (args.worldBackup !== undefined) next.world_backup = parseWorldBackup(args.worldBackup);
  if (args.proxyMode !== undefined) next.proxy_mode = oneOf(args.proxyMode, PROXY_MODES, "代理档位");
  if (args.proxyHost !== undefined) next.proxy_host = parseProxyHost(requireString(args, "proxyHost", "update_config"));
  if (args.proxyPort !== undefined) next.proxy_port = parseProxyPort(args.proxyPort);
  // 与后端一致：补丁带了代理的任何一项时按应用后的结果查，手动代理缺主机或端口就整次拒绝，不留下用户以为开着、其实连不上的代理
  const touchesProxy = args.proxyMode !== undefined || args.proxyHost !== undefined || args.proxyPort !== undefined;
  if (touchesProxy && (next.proxy_mode === "http" || next.proxy_mode === "socks5") && (next.proxy_host === "" || next.proxy_port === null)) {
    throw new IpcError("invalid_argument", "指定代理时请同时填写主机与端口", { reason: "proxy_incomplete" });
  }
  config = next;
}

/** 与后端 parse_proxy_host 一致：去掉首尾空白与方括号后存，空串合法（表示没填）；拦下的写法不分哪一条，报同一句。 */
function parseProxyHost(raw: string): string {
  if (checkProxyHost(raw) !== null) {
    const host = raw.trim();
    throw new IpcError("invalid_argument", `代理主机 ${host} 不合法：请只填写主机名或 IP，端口单独填写`, { field: "proxyHost", reason: "bad_proxy_host", host });
  }
  return normalizeProxyHost(raw);
}

/** 与后端一致：入参按 u32 收，放不进 u32 是 Tauri 自己的参数错误；放得进但不在端口范围里是 invalid_argument。 */
function parseProxyPort(value: unknown): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > 0xffff_ffff) throw tauriArgError("update_config", "proxyPort", "expected u32");
  if (value < PROXY_PORT_RANGE.min || value > PROXY_PORT_RANGE.max) {
    throw new IpcError("invalid_argument", `代理端口须在 ${PROXY_PORT_RANGE.min} 到 ${PROXY_PORT_RANGE.max} 之间，收到 ${value}`, {
      field: "proxyPort",
      reason: "bad_proxy_port",
      port: value,
    });
  }
  return value;
}

/** 崩溃页改用独立显卡写成功之后打开独显偏好，与 update_config 改的是同一个字段。 */
export function enableMockDedicatedGpu(): void {
  config = { ...config, prefer_dedicated_gpu: true };
}

function requireBoolean(args: MockArgs, key: string): boolean {
  const value = args[key];
  if (typeof value !== "boolean") throw tauriArgError("update_config", key, "expected a boolean");
  return value;
}

function parseDefaultJava(value: string): string {
  if (value === DEFAULT_JAVA_AUTO) return value;
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(value)) {
    throw new IpcError("invalid_argument", `默认 Java 须是 "${DEFAULT_JAVA_AUTO}" 或 java 可执行文件的绝对路径，收到 ${value}`);
  }
  if (!knownJava.has(norm(value))) throw new IpcError("invalid_argument", `默认 Java 指向的文件不存在：${value}`, { field: "defaultJava", reason: "java_missing", path: value });
  return value;
}

function parseDefaultResolution(raw: unknown): DefaultResolutionDto {
  const record = requireStruct(raw, ["width", "height"], "update_config", "defaultResolution");
  const width = record.width;
  const height = record.height;
  if (typeof width !== "number" || !Number.isInteger(width) || typeof height !== "number" || !Number.isInteger(height)) {
    throw tauriArgError("update_config", "defaultResolution", "width 与 height 须为整数");
  }
  if (width < 320 || width > 7680 || height < 240 || height > 4320) {
    const reason = `宽应在 320-7680、高应在 240-4320 之间，收到 ${width}×${height}`;
    throw new IpcError("invalid_argument", reason, { field: "default_resolution", reason });
  }
  return { width, height };
}

function parseGlobalJvmArgs(raw: unknown): string[] {
  if (!Array.isArray(raw) || raw.some((item) => typeof item !== "string")) {
    throw tauriArgError("update_config", "globalJvmArgs", "expected a string array");
  }
  const out: string[] = [];
  for (const item of raw as string[]) {
    const trimmed = item.trim();
    if (trimmed === "") continue;
    if (trimmed.includes("\0") || trimmed.includes("\r") || trimmed.includes("\n")) {
      throw new IpcError("invalid_argument", "全局 JVM 参数不能包含换行或空字符", { field: "global_jvm_args" });
    }
    out.push(trimmed);
  }
  return out;
}

const RESERVED_ENV = new Set(["path", "java_tool_options", "_java_options", "jdk_java_options"]);

function parseGlobalEnvVars(raw: unknown): GlobalEnvVarDto[] {
  if (!Array.isArray(raw)) throw tauriArgError("update_config", "globalEnvVars", "expected an array");
  const seen = new Set<string>();
  const out: GlobalEnvVarDto[] = [];
  for (const entry of raw) {
    const record = requireStruct(entry, ["name", "value"], "update_config", "globalEnvVars");
    if (typeof record.name !== "string" || typeof record.value !== "string") {
      throw tauriArgError("update_config", "globalEnvVars", "name 与 value 须为字符串");
    }
    const name = record.name.trim();
    if (name === "" || name.includes("=") || name.includes("\0") || record.value.includes("\0")) {
      throw new IpcError("invalid_argument", `环境变量名称不合法：${name}`, { field: "global_env_vars" });
    }
    const lower = name.toLowerCase();
    if (RESERVED_ENV.has(lower)) {
      throw new IpcError("invalid_argument", `环境变量 ${name} 由启动器保留`, { field: "global_env_vars" });
    }
    if (seen.has(lower)) {
      throw new IpcError("invalid_argument", `环境变量 ${name} 重复`, { field: "global_env_vars" });
    }
    seen.add(lower);
    out.push({ name, value: record.value });
  }
  return out;
}

/** 与后端的目录记录一致：不可达说不上有几个版本，为 null；可达但没有 versions 文件夹是 0。 */
function versionCount(path: string): number | null {
  if (!disk.has(norm(path))) return null;
  return mockDirectoryVersions(path).length;
}

function listGameDirectories(): GameDirectoryDto[] {
  const current = config.game_dir;
  const listed: GameDirectoryDto[] = [
    { name: directoryName(current), path: current, is_current: true, available: disk.has(norm(current)), version_count: versionCount(current) },
  ];
  for (const extra of extras) {
    if (samePath(extra.path, current)) continue;
    listed.push({ name: directoryName(extra.path), path: extra.path, is_current: false, available: disk.has(norm(extra.path)), version_count: versionCount(extra.path) });
  }
  return listed;
}

function discoverGameDirectories(): NamedDirectoryDto[] {
  const known = [config.game_dir, ...extras.map((d) => d.path)];
  return discoverable(config.language).filter((c) => disk.has(norm(c.path)) && !known.some((k) => samePath(k, c.path)));
}

export const handlers: MockHandlers = {
  get_config: () => config,
  get_ui_language: () => config.language,
  update_config: (args) => updateConfig(args),
  list_game_directories: () => listGameDirectories(),
  discover_game_directories: () => discoverGameDirectories(),
  add_game_directory: (args) => {
    const dir = parseNamedDirectory(
      { name: requireString(args, "name", "add_game_directory"), path: requireString(args, "path", "add_game_directory") },
      "add_game_directory",
    );
    addExtraDirectory(dir.name, dir.path);
  },
  remove_game_directory: (args) => {
    const path = requireString(args, "path", "remove_game_directory").trim();
    const before = extras.length;
    extras = extras.filter((d) => !samePath(d.path, path));
    return extras.length !== before;
  },
  set_game_directory: (args) => {
    const target = validateGameDir(requireString(args, "path", "set_game_directory"));
    if (!disk.has(norm(target))) throw invalidGameDir(target, "unavailable");
    switchGameDirectory(target);
  },
  inspect_game_directory: (args) => {
    const path = validateGameDir(requireString(args, "path", "inspect_game_directory"));
    return { exists: disk.has(norm(path)), has_versions: withVersions.has(norm(path)) };
  },
};

export function reset(): void {
  config = seedConfig();
  extras = [];
  disk = new Set(SEED_DISK.map(norm));
  withVersions = new Set(SEED_WITH_VERSIONS.map(norm));
  versions = seedVersions();
  firstRunCompleted = false;
  firstRunBaseline = null;
  usageNotice = null;
}

interface ConfigSnapshot {
  config: ConfigDto;
  extras: NamedDirectoryDto[];
  disk: string[];
  withVersions: string[];
  versions: [path: string, names: string[]][];
  firstRunCompleted: boolean;
  usageNotice: UsageNoticeAcceptanceDto | null;
}

/** 后来才加进配置、早先存下的快照里没有的字段。 */
type LaterConfigFields =
  | "default_resolution"
  | "default_fullscreen"
  | "global_jvm_args"
  | "global_env_vars"
  | "shared_screenshots"
  | "extra_java_paths"
  | "prefer_dedicated_gpu"
  | "skip_accessibility_onboarding"
  | "new_instance_template"
  | "download_restricted_curseforge_files"
  | "watch_downloads_for_curseforge_files"
  | "follow_system_game_language"
  | "proxy_mode"
  | "proxy_host"
  | "proxy_port";
type StoredConfigSnapshot = Omit<ConfigSnapshot, "config" | "usageNotice"> & {
  config: Omit<ConfigDto, LaterConfigFields> & Partial<Pick<ConfigDto, LaterConfigFields>>;
  usageNotice?: UsageNoticeAcceptanceDto | null;
};

// 快照形状一变就升版本：旧快照里的配置缺字段，读回来会在 DTO 适配处出错，不如启用时就明确报版本不符。
// 版本 4：另存各目录的版本名（移动实例会往里加）。
export const persist: MockPersist = {
  version: 4,
  snapshot: (): ConfigSnapshot => ({ config, extras, disk: [...disk], withVersions: [...withVersions], versions: [...versions], firstRunCompleted, usageNotice }),
  restore: (data) => {
    const saved = data as StoredConfigSnapshot;
    // 与后端配置的 serde(default) 一致：手动 Java、独显偏好、跳过无障碍引导、沿用默认设置、自动下载受限文件、自动识别下载
    // 文件夹、游戏语言跟随系统语言与代理是后加的字段，之前存下的快照没有它们，按默认值读入
    config = {
      default_resolution: null,
      default_fullscreen: false,
      global_jvm_args: [],
      global_env_vars: [],
      shared_screenshots: false,
      extra_java_paths: [],
      prefer_dedicated_gpu: false,
      skip_accessibility_onboarding: true,
      new_instance_template: true,
      download_restricted_curseforge_files: false,
      watch_downloads_for_curseforge_files: false,
      follow_system_game_language: true,
      proxy_mode: "system",
      proxy_host: "",
      proxy_port: null,
      ...saved.config,
    };
    extras = saved.extras;
    disk = new Set(saved.disk);
    withVersions = new Set(saved.withVersions);
    versions = new Map(saved.versions);
    firstRunCompleted = saved.firstRunCompleted;
    // 与后端一样，早先存下、还没有这一项的快照按没确认过读入
    usageNotice = saved.usageNotice === undefined ? null : saved.usageNotice;
  },
};
