import { IpcError } from "../../errors";
import {
  SERVER_NOT_PINNED_CODE,
  type ChannelHeadDto,
  type ChannelRelation,
  type KnownServerDto,
  type MemoryAdviceDto,
  type MemoryNeedFactor,
  type NewsFeedDto,
  type NewsItemDto,
  type PinnedServerDto,
  type RefusedUpdateDto,
  type ServerStatusDto,
  type StartupNoticeDto,
  type SwitchJudgmentDto,
  type SwitchPreparationDto,
  type SwitchState,
  type UpdateChannel,
  type UpdateDto,
  type UpdateIntent,
  type UpdaterInfoDto,
  type UpdaterUnsupportedReason,
} from "../../system";
import { CORE_EVENT, type CoreEvent } from "../../tasks";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers, MockPersist } from "../types";
import {
  addExtraDirectory,
  applyFirstRunDirectory,
  createDirectory,
  firstRunBaselineOnce,
  isFirstRunCompleted,
  markFirstRunCompleted,
  parseNamedDirectory,
  recordUsageNoticeAcceptance,
  requireString,
  requireStruct,
  tauriArgError,
  usageNoticeAcceptance,
  validateGameDir,
} from "./config";
import { requireMockInstanceId } from "./instances";
import { beginMockTask, endMockTask, isMockTaskCancelled, untilMockTaskResumed } from "./tasks";

// ---- 模拟下载 ----

const DOWNLOAD_STEPS = 5;
const DOWNLOAD_STEP_MS = 120;

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function emitCore(event: CoreEvent): void {
  emitMockEvent(CORE_EVENT, event);
}

/**
 * 模拟一批带进度的下载：每步推一次 core-event 的 download 快照（finished 到最后一步才满），期间检查取消；
 * 被取消时以 IpcError("cancelled") 拒绝。调用方负责 beginMockTask / endMockTask。
 */
export async function simulateMockDownload(taskId: string, files: number, totalBytes: number): Promise<void> {
  const speed = Math.round(totalBytes / ((DOWNLOAD_STEPS * DOWNLOAD_STEP_MS) / 1000));
  for (let step = 1; step <= DOWNLOAD_STEPS; step++) {
    await sleep(DOWNLOAD_STEP_MS);
    await untilMockTaskResumed(taskId);
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
    emitCore({
      task_id: taskId,
      kind: "download",
      total: files,
      finished: step === DOWNLOAD_STEPS ? files : Math.floor((files * step) / DOWNLOAD_STEPS),
      bytes: Math.round((totalBytes * step) / DOWNLOAD_STEPS),
      total_bytes: totalBytes,
      transferred: Math.round((totalBytes * step) / DOWNLOAD_STEPS),
      speed,
    });
  }
}

// ---- 内存 ----

const TOTAL_MB = 16384;
const AVAILABLE_MB = 9216;
type BaseLoader = Extract<MemoryNeedFactor, { kind: "base" }>["loader"];
const BASE_MB: Record<BaseLoader, number> = { vanilla: 2560, optifine: 3072, modded: 2765 };
/** 假后端不扫 mods/，装了加载器的实例一律按这么多个启用的 Mod 算；折算与后端同一斜率（每 50 个 1024 MB）。 */
const MOCK_MOD_COUNT = 80;
const MOCK_MODS_MB = Math.floor((MOCK_MOD_COUNT * 1024) / 50);
const NEED_ALIGN_MB = 512;

function memoryAdvice(args: MockArgs): MemoryAdviceDto {
  const id = args.versionId;
  if (id !== undefined && typeof id !== "string") throw tauriArgError("memory_advice", "versionId", "expected a string");
  // 实例是否存在归实例领域的 mock 管，这里只按 id 里的加载器名估算。
  const loader: BaseLoader = typeof id !== "string" ? "vanilla" : /fabric|quilt|neoforge|forge/i.test(id) ? "modded" : /optifine/i.test(id) ? "optifine" : "vanilla";
  const base = { kind: "base", loader, mb: BASE_MB[loader] } as const;
  const mods = { kind: "mods", count: MOCK_MOD_COUNT, mb: MOCK_MODS_MB } as const;
  const factors = loader === "modded" ? [base, mods] : [base];
  const need = Math.ceil(factors.reduce((sum, f) => sum + f.mb, 0) / NEED_ALIGN_MB) * NEED_ALIGN_MB;
  const limit = Math.floor(TOTAL_MB / NEED_ALIGN_MB) * NEED_ALIGN_MB;
  return {
    total_mb: TOTAL_MB,
    available_mb: AVAILABLE_MB,
    version_id: typeof id === "string" ? id : null,
    need_mb: need,
    limit: { mb: limit, reason: "physical" },
    recommended_mb: Math.min(need, limit),
    factors,
  };
}

// ---- 启动提示 ----

let startupNotices: StartupNoticeDto[] = [];

/** 模拟一次带提示的启动（测试与界面调试用）；reset 后恢复为没有提示。 */
export function setMockStartupNotices(notices: StartupNoticeDto[]): void {
  startupNotices = notices.map((n) => (n.kind === "config_fields_reset" ? { ...n, fields: n.fields.map((f) => ({ ...f })) } : { ...n }));
}

// ---- 连通性 ----

let networkReachable = true;

/** 模拟连不上下载源（测试与界面调试用）；reset 后恢复为连得上。 */
export function setMockNetworkReachable(reachable: boolean): void {
  networkReachable = reachable;
}

// ---- 首次启动 ----

function completeFirstRun(args: MockArgs): void {
  const gameDir = validateGameDir(requireString(args, "gameDir", "complete_first_run"));
  const raw = args.extraDirectories;
  if (!Array.isArray(raw)) throw tauriArgError("complete_first_run", "extraDirectories", "expected a sequence");
  const extras = raw.map((item) => parseNamedDirectory(item, "complete_first_run"));
  const baseline = firstRunBaselineOnce();
  createDirectory(gameDir);
  applyFirstRunDirectory(baseline, gameDir);
  for (const extra of extras) addExtraDirectory(extra.name, extra.path);
  markFirstRunCompleted();
}

// ---- 使用须知 ----

const U32_MAX = 4_294_967_295;

/** 与后端一致：参数是 u32，缺了或不是 u32 是 Tauri 的参数错误；0 报 invalid_argument，什么都不记。 */
function acceptUsageNotice(args: MockArgs): void {
  const version = args.version;
  if (typeof version !== "number" || !Number.isInteger(version) || version < 0 || version > U32_MAX) {
    throw tauriArgError("accept_usage_notice", "version", "invalid type, expected u32");
  }
  if (version === 0) throw new IpcError("invalid_argument", "使用须知的版本号从 1 起，收到 0");
  recordUsageNoticeAcceptance(version);
}

// ---- 服务器 ----

const DEFAULT_PORT = 25565;

/** 与后端 parse_server_address 一致，返回去重用的键 host小写:port；不合法报 invalid_argument（detail.address）。 */
export function serverKey(raw: string): string {
  const address = raw.trim();
  const invalid = (reason: string) => new IpcError("invalid_argument", `服务器地址「${raw}」不合法：${reason}`, { address: raw, reason });
  if (address === "") throw invalid("地址为空");
  let host: string;
  let port: string | null = null;
  if (address.startsWith("[")) {
    const close = address.indexOf("]");
    if (close < 0) throw invalid("缺少「]」");
    host = address.slice(1, close);
    const tail = address.slice(close + 1);
    if (tail !== "") {
      if (!tail.startsWith(":")) throw invalid("「]」后只能接端口");
      port = tail.slice(1);
    }
  } else {
    const colons = address.split(":").length - 1;
    if (colons === 1) [host, port] = address.split(":") as [string, string];
    else host = address;
  }
  if (host === "" || /\s/.test(host)) throw invalid("主机名为空或含空白");
  let portNumber = DEFAULT_PORT;
  if (port !== null) {
    portNumber = /^\d+$/.test(port) ? Number(port) : Number.NaN;
    if (!(portNumber >= 1 && portNumber <= 65535)) throw invalid("端口须是 1 到 65535 的整数");
  }
  return `${host.toLowerCase()}:${portNumber}`;
}

// 晨星记住了用实例 mock 种子里的「樱花生存」加入，小镇没记住：浏览器里两条路径都点得到。
const SEED_PINNED: PinnedServerDto[] = [
  { name: "晨星生存服", address: "play.morningstar.example", instance: "樱花生存" },
  { name: "小镇建筑服", address: "build.town.example:25570", instance: null },
];

// 游戏多人列表（servers.dat）里的服务器。
const KNOWN: { name: string; address: string }[] = [
  { name: "晨星生存服", address: "play.morningstar.example" },
  { name: "小镇建筑服", address: "build.town.example:25570" },
  { name: "本地测试", address: "localhost" },
];

type StatusTemplate = Omit<ServerStatusDto, "address" | "checked_at">;

// 按服务器键给出的状态；不在表里的一律连不上。
const STATUS: Record<string, StatusTemplate> = {
  "play.morningstar.example:25565": {
    reachable: true,
    latency_ms: 38,
    online: 127,
    max: 500,
    version_name: "Paper 1.21.4",
    motd: "晨星生存服 | 第六周目开荒中",
    favicon: null,
    last_seen_at: null,
    last_online: 127,
    error: null,
  },
  "build.town.example:25570": {
    reachable: false,
    latency_ms: null,
    online: null,
    max: null,
    version_name: null,
    motd: null,
    favicon: null,
    last_seen_at: Date.UTC(2026, 9, 28, 12, 0, 0),
    last_online: 9,
    error: "连接超时（3000 ms）",
  },
};

const UNREACHABLE: StatusTemplate = {
  reachable: false,
  latency_ms: null,
  online: null,
  max: null,
  version_name: null,
  motd: null,
  favicon: null,
  last_seen_at: null,
  last_online: null,
  error: "连接被拒绝",
};

let pinned: PinnedServerDto[] = SEED_PINNED.map((s) => ({ ...s }));

function setPinnedServers(args: MockArgs): PinnedServerDto[] {
  const raw = args.servers;
  if (!Array.isArray(raw)) throw tauriArgError("set_pinned_servers", "servers", "expected a sequence");
  const parsed = raw.map((item): PinnedServerDto => {
    const record = requireStruct(item, ["name", "address", "instance"], "set_pinned_servers", "servers");
    if (typeof record.name !== "string" || typeof record.address !== "string") {
      throw tauriArgError("set_pinned_servers", "servers", "name 与 address 须为字符串");
    }
    // 与后端的 #[serde(default)] Option<String> 一致：缺键与 null 都是没记住
    const instance = record.instance === undefined ? null : record.instance;
    if (instance !== null && typeof instance !== "string") throw tauriArgError("set_pinned_servers", "servers", "instance 须为字符串或 null");
    if (instance !== null) requireSafeInstanceId(instance);
    return { name: record.name, address: record.address, instance };
  });
  const seen = new Set<string>();
  const cleaned: PinnedServerDto[] = [];
  for (const server of parsed) {
    const key = serverKey(server.address);
    // 同地址去重时保留第一次出现那条，连同它记住的实例
    if (seen.has(key)) continue;
    seen.add(key);
    const address = server.address.trim();
    const name = server.name.trim();
    cleaned.push({ name: name === "" ? address : name, address, instance: server.instance });
  }
  pinned = cleaned;
  return pinned;
}

/** 与后端 is_safe_instance_id 同一口径：只校验能否安全拼进路径，不校验实例是否存在。 */
function requireSafeInstanceId(id: string): void {
  if (id === "" || id.startsWith(".") || /[\\/:\0]/.test(id)) {
    throw new IpcError("invalid_argument", `实例 id 不合法：${JSON.stringify(id)}`, { field: "id", reason: "unsafe_id", id });
  }
}

/** 与后端同序：先查实例（不存在报 version_not_installed），再按去重键找固定项（找不到报 server_not_pinned）。 */
function setPinnedServerInstance(args: MockArgs): PinnedServerDto[] {
  const address = requireString(args, "address", "set_pinned_server_instance");
  const raw = args.instance;
  const instance = raw === undefined || raw === null ? null : raw;
  if (instance !== null && typeof instance !== "string") throw tauriArgError("set_pinned_server_instance", "instance", "expected a string or null");
  if (instance !== null) requireMockInstanceId(instance);
  const key = serverKey(address);
  const index = pinned.findIndex((p) => serverKey(p.address) === key);
  if (index < 0) throw new IpcError(SERVER_NOT_PINNED_CODE, `服务器「${address}」未固定`, { address });
  pinned = pinned.map((p, i) => (i === index ? { ...p, instance } : p));
  return pinned;
}

/** 实例改名后，记住它的固定服务器跟到新名字；按字符串精确相等，与侧栏固定同一口径。返回是否有改动。 */
export function renameMockPinnedInstance(from: string, to: string): boolean {
  const changed = pinned.some((p) => p.instance === from);
  if (changed) pinned = pinned.map((p) => (p.instance === from ? { ...p, instance: to } : p));
  return changed;
}

/** 实例删除后，记住它的固定服务器改回没记住。返回是否有改动。 */
export function forgetMockPinnedInstance(id: string): boolean {
  const changed = pinned.some((p) => p.instance === id);
  if (changed) pinned = pinned.map((p) => (p.instance === id ? { ...p, instance: null } : p));
  return changed;
}

function listKnownServers(): KnownServerDto[] {
  const pinnedKeys = new Set(pinned.map((p) => serverKey(p.address)));
  return KNOWN.map((s) => ({ ...s, pinned: pinnedKeys.has(serverKey(s.address)) }));
}

function pingServers(args: MockArgs): ServerStatusDto[] {
  const raw = args.addresses;
  if (raw !== undefined && !(Array.isArray(raw) && raw.every((a) => typeof a === "string"))) {
    throw tauriArgError("ping_servers", "addresses", "expected a sequence of strings");
  }
  const addresses = raw === undefined ? pinned.map((p) => p.address) : (raw as string[]);
  // 与后端一致：先全部校验，有一个不合法整体报错、一台也不查。
  const keys = addresses.map(serverKey);
  const now = Date.now();
  return addresses.map((address, i) => {
    const template = STATUS[keys[i]];
    const status = template === undefined ? UNREACHABLE : template;
    return { ...status, address, checked_at: now, last_seen_at: status.reachable ? now : status.last_seen_at };
  });
}

// ---- 资讯 ----

const NEWS: NewsItemDto[] = [
  {
    id: "java-26-4-snapshot-6",
    title: "Minecraft 26.4 Snapshot 6",
    summary: "新的快照带来了实验性的生物群系调整与若干漏洞修复。",
    date: Date.UTC(2026, 9, 27, 13, 40, 29),
    tag: "snapshot",
    thumbnail_url: "https://launchercontent.mojang.com/v2/images/26.4snapshot6540x540.jpg",
    game_version: "26.4-snapshot-6",
  },
  {
    id: "launcher-300",
    title: "v0.2.0",
    summary: "主页资讯加入启动器自己的发布。",
    date: Date.UTC(2026, 9, 20, 8, 0, 0),
    tag: "launcher",
    thumbnail_url: null,
    game_version: null,
  },
  {
    id: "java-26-3",
    title: "Minecraft Java Edition 26.3",
    summary: "正式版更新：新的方块、生物与性能改进。",
    date: Date.UTC(2026, 9, 14, 12, 0, 0),
    tag: "release",
    thumbnail_url: null,
    game_version: "26.3",
  },
  {
    id: "news-live-recap",
    title: "Minecraft Live 回顾",
    summary: "直播里公布的内容一览。",
    date: Date.UTC(2026, 9, 3),
    tag: "event",
    thumbnail_url: null,
    game_version: null,
  },
];

function listNews(args: MockArgs): NewsFeedDto {
  if (typeof args.retry !== "boolean") throw tauriArgError("list_news", "retry", "missing required key retry");
  return { items: NEWS, fetched_at: Date.now(), offline: false, launcher_error: null };
}

// ---- 自更新 ----

const CURRENT_VERSION = "0.1.0";
const UPDATE_SIZE = 12_582_912;
/** 假清单里的候选下载源，顺序同后端的「国内在前」。 */
const UPDATE_SOURCES = ["cn", "hk", "global", "github"] as const;

let failingUpdateSources = 0;

/** 模拟前 count 个下载源下到一部分就断开、换下一个源从头下（测试与界面调试用），至少留一个源能下完；reset 后恢复为第一个源就下完。 */
export function setMockUpdateSourceFailures(count: number): void {
  if (!Number.isInteger(count) || count < 0 || count >= UPDATE_SOURCES.length) throw new Error(`假后端只有 ${UPDATE_SOURCES.length} 个下载源，要留一个能下完：${count}`);
  failingUpdateSources = count;
}

/** 与后端一样，每个源开始下载前推一条换源事件，第一个也推。 */
function emitUpdateSource(taskId: string, index: number): void {
  emitCore({ task_id: taskId, kind: "source", index, count: UPDATE_SOURCES.length, name: UPDATE_SOURCES[index] });
}

/** 一个下到五分之一就断开的源：只报一条进度，之后由调用方换源。 */
async function simulateBrokenSource(taskId: string): Promise<void> {
  const bytes = Math.round(UPDATE_SIZE / DOWNLOAD_STEPS);
  await sleep(DOWNLOAD_STEP_MS);
  if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
  emitCore({ task_id: taskId, kind: "download", total: 1, finished: 0, bytes, total_bytes: UPDATE_SIZE, transferred: bytes, speed: Math.round(bytes / (DOWNLOAD_STEP_MS / 1000)) });
  await sleep(DOWNLOAD_STEP_MS);
  if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
}

/** 通道按快到慢排：偏好要看的是它自己和比它慢的通道。 */
const CHANNELS: readonly UpdateChannel[] = ["dev", "beta", "stable"];

const VERSION = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;
const NUMERIC_IDENTIFIER = /^\d+$/;

interface ParsedVersion {
  core: readonly [number, number, number];
  pre: readonly string[];
}

/** 假后端只认 X.Y.Z 与 X.Y.Z-标识（不带构建元数据）；别的写法是用例写错了，直接报错。 */
function parseVersion(version: string): ParsedVersion {
  const match = VERSION.exec(version);
  if (match === null) throw new Error(`假后端认不出版本号「${version}」：只认 X.Y.Z 与 X.Y.Z-标识`);
  return { core: [Number(match[1]), Number(match[2]), Number(match[3])], pre: match[4] === undefined ? [] : match[4].split(".") };
}

/** semver 的预发布标识：纯数字的低于含字母的；纯数字按数值比（不带前导零，位数多的大，序号再大也不丢精度）；含字母的按 ASCII 比。 */
function compareIdentifiers(a: string, b: string): number {
  const numericA = NUMERIC_IDENTIFIER.test(a);
  const numericB = NUMERIC_IDENTIFIER.test(b);
  if (numericA !== numericB) return numericA ? -1 : 1;
  if (numericA && a.length !== b.length) return a.length - b.length;
  return a < b ? -1 : a > b ? 1 : 0;
}

function compareCores(a: ParsedVersion, b: ParsedVersion): number {
  for (let i = 0; i < 3; i++) {
    if (a.core[i] !== b.core[i]) return a.core[i] - b.core[i];
  }
  return 0;
}

/** 按 semver 比先后，与后端同一套：核心号相同时带预发布段的更早，预发布段逐段比，前面都相同时段少的更早。 */
function compareVersions(a: string, b: string): number {
  const x = parseVersion(a);
  const y = parseVersion(b);
  const core = compareCores(x, y);
  if (core !== 0) return core;
  if (x.pre.length === 0 || y.pre.length === 0) return y.pre.length - x.pre.length;
  for (let i = 0; i < Math.min(x.pre.length, y.pre.length); i++) {
    const order = compareIdentifiers(x.pre[i], y.pre[i]);
    if (order !== 0) return order;
  }
  return x.pre.length - y.pre.length;
}

/** 包的通道：预发布标识第一段是 dev、beta 的为预览版、测试版，不带预发布段的为正式版，别的认不出。 */
function channelOf(version: string): UpdateChannel | null {
  const { pre } = parseVersion(version);
  if (pre.length === 0) return "stable";
  const tag = pre[0];
  return tag === "dev" || tag === "beta" ? tag : null;
}

function isUpdateChannel(value: string): value is UpdateChannel {
  return (CHANNELS as readonly string[]).includes(value);
}

/**
 * 一个通道的清单此刻给出什么（测试与界面调试用）。published：给出验过签的清单头；not_published：所有端点都回 404，
 * 这个通道还没有发布；stale：每个端点给出的版本 version 都旧于这台电脑记下的这个通道见过的最高版本 seen。
 */
export type MockUpdateManifest =
  | { state: "published"; version: string; notes: string | null; date: number | null }
  | { state: "not_published" }
  | { state: "stale"; version: string; seen: string };

// 默认的包是正式版 0.1.0，偏好没存过时只看正式版那份清单；另两份只在选了更快的通道时才看得到。
function seedManifests(): Record<UpdateChannel, MockUpdateManifest> {
  return {
    dev: { state: "published", version: "0.3.0-dev.4", notes: "设置里可以选更新通道。", date: Date.UTC(2026, 9, 31, 8, 0, 0) },
    beta: { state: "published", version: "0.3.0-beta.1", notes: "主页资讯加入启动器自己的发布。", date: Date.UTC(2026, 9, 30, 8, 0, 0) },
    stable: { state: "published", version: "0.2.0", notes: "新增首次启动向导与主页服务器卡片。", date: Date.UTC(2026, 9, 29, 8, 0, 0) },
  };
}

let manifests = seedManifests();

/** 设定一个通道的清单（测试与界面调试用）。清单头的版本要属于这个通道，stale 的要真的旧于 seen；reset 后恢复种子。 */
export function setMockUpdateManifest(channel: UpdateChannel, manifest: MockUpdateManifest): void {
  if (manifest.state !== "not_published" && channelOf(manifest.version) !== channel) {
    throw new Error(`${channel} 的清单头版本「${manifest.version}」不属于这个通道`);
  }
  if (manifest.state === "stale" && compareVersions(manifest.version, manifest.seen) >= 0) {
    throw new Error(`旧于本机记录的清单头要比见过的版本旧：${manifest.version} 不旧于 ${manifest.seen}`);
  }
  manifests = { ...manifests, [channel]: { ...manifest } };
}

function manifestEndpoint(channel: UpdateChannel): string {
  return `https://updates.example/${channel}/latest.json`;
}

let forcedUnsupported: UpdaterUnsupportedReason | null = null;

/** 模拟不支持自更新（测试与界面调试用），null 为按版本号判：版本号认不出通道时本来就是 unknown_channel。reset 后恢复为 null。 */
export function setMockUpdaterUnsupported(reason: UpdaterUnsupportedReason | null): void {
  forcedUnsupported = reason;
}

let dataTooNew: ReadonlySet<string> = new Set();

/**
 * 模拟这几个版本的包认得的数据格式比这台电脑上的数据旧（测试与界面调试用）：和后端一样下完、验完签才发现，
 * 普通更新与立即切换的下载都报 update_data_too_new，那一版按下载的用意记进 refused。reset 后清空。
 */
export function setMockUpdateDataTooNew(versions: readonly string[]): void {
  for (const version of versions) parseVersion(version);
  dataTooNew = new Set(versions);
}

let switchUnsupported: ReadonlySet<string> = new Set();

/**
 * 模拟这几个版本的包载荷头没有切换能力位（测试与界面调试用）：和后端一样下完、验完签才发现，立即切换的下载报
 * update_switch_target_unsupported，那一版记进 refused（intent 为 switch）。先于读不了本机数据判，普通更新不看它。
 * reset 后清空。
 */
export function setMockSwitchTargetUnsupported(versions: readonly string[]): void {
  for (const version of versions) parseVersion(version);
  switchUnsupported = new Set(versions);
}

/** 出厂底线：键是比本包慢的通道，值是构建时那个通道验过签的最高版本；null 或不写为那时还没有发布，不设下限。 */
export type MockReleaseFloors = Partial<Record<UpdateChannel, string | null>>;

let releaseFloors: MockReleaseFloors | null = {};

/**
 * 这个包的出厂底线（测试与界面调试用）：立即切换的目标低于它所属通道的底线时判为 below_floor。null 为构建时没写入
 * 底线（本机与 fork 构建），立即切换一律判为 below_floor。底线版本要属于键所指的通道。reset 后为都不设下限。
 */
export function setMockReleaseFloors(floors: MockReleaseFloors | null): void {
  if (floors !== null) {
    for (const [channel, floor] of Object.entries(floors)) {
      if (typeof floor === "string" && channelOf(floor) !== channel) throw new Error(`出厂底线里 ${channel} 的「${floor}」不属于这个通道`);
    }
  }
  releaseFloors = floors === null ? null : { ...floors };
}

let seenVersions: Partial<Record<UpdateChannel, string>> = {};

/**
 * 这台电脑记下的一个通道见过的最高版本（测试与界面调试用），null 为没有记录。只进立即切换的判定：目标低于它时判为
 * below_floor。假后端检查时不拿它比清单头、也不往上记，清单头旧于本机记录用 stale 清单模拟。它在后端存在配置里，
 * 装上新版本后仍在；reset 后清空。
 */
export function setMockSeenUpdateVersion(channel: UpdateChannel, version: string | null): void {
  if (version !== null && channelOf(version) !== channel) throw new Error(`${channel} 见过的版本「${version}」不属于这个通道`);
  const next = { ...seenVersions };
  if (version === null) delete next[channel];
  else next[channel] = version;
  seenVersions = next;
}

interface DownloadedPackage {
  version: string;
  channel: UpdateChannel;
  intent: UpdateIntent;
}

interface UpdaterMockState {
  current: string;
  /** 配置里存的 update_channel；null 是没存过，按包的通道生效。 */
  stored: UpdateChannel | null;
  available: UpdateDto | null;
  heads: ChannelHeadDto[];
  refused: RefusedUpdateDto[];
  downloaded: DownloadedPackage | null;
  installOnExit: boolean;
  /** 有更新包正在下载。 */
  busy: boolean;
}

function seedUpdater(): UpdaterMockState {
  return { current: CURRENT_VERSION, stored: null, available: null, heads: [], refused: [], downloaded: null, installOnExit: false, busy: false };
}

let updater: UpdaterMockState = seedUpdater();

/** 正在运行的这一版（测试与界面调试用），包的通道由它推出；在检查之前设。reset 后回到 0.1.0。 */
export function setMockUpdaterVersion(version: string): void {
  parseVersion(version);
  updater.current = version;
}

/** 配置里已经存着的更新通道偏好（测试与界面调试用），null 为没存过；不经命令，相当于启动前就写在配置里。reset 后为 null。 */
export function setMockUpdatePreference(channel: UpdateChannel | null): void {
  updater.stored = channel;
}

function notReady(): IpcError {
  return new IpcError("update_not_ready", "更新包尚未下载完成");
}

function busy(): IpcError {
  return new IpcError("update_busy", "已有更新包正在下载或安装，请等待完成");
}

type Support = { supported: true; channel: UpdateChannel } | { supported: false; reason: UpdaterUnsupportedReason };

function support(): Support {
  if (forcedUnsupported !== null) return { supported: false, reason: forcedUnsupported };
  const channel = channelOf(updater.current);
  return channel === null ? { supported: false, reason: "unknown_channel" } : { supported: true, channel };
}

/** 与后端一样，更新命令开头先确认支持自更新；返回包的通道。 */
function requireSupported(): UpdateChannel {
  const current = support();
  if (!current.supported) throw new IpcError("updater_unsupported", `当前环境不支持自更新（${current.reason}）`, { reason: current.reason });
  return current.channel;
}

function effectivePreference(packageChannel: UpdateChannel): UpdateChannel {
  return updater.stored === null ? packageChannel : updater.stored;
}

function relationOf(preference: UpdateChannel, packageChannel: UpdateChannel): ChannelRelation {
  if (preference === packageChannel) return "same";
  return CHANNELS.indexOf(preference) > CHANNELS.indexOf(packageChannel) ? "waiting" : "following";
}

function updaterInfo(): UpdaterInfoDto {
  const current = support();
  const packageChannel = channelOf(updater.current);
  const preference = packageChannel === null ? null : effectivePreference(packageChannel);
  const relation = packageChannel === null || preference === null ? null : relationOf(preference, packageChannel);
  const downloaded = updater.downloaded;
  return {
    current_version: updater.current,
    supported: current.supported,
    unsupported_reason: current.supported ? null : current.reason,
    package_channel: packageChannel,
    preference,
    relation,
    available: updater.available,
    channel_heads: updater.heads,
    refused: updater.refused,
    downloaded_version: downloaded === null ? null : downloaded.version,
    downloaded_channel: downloaded === null ? null : downloaded.channel,
    downloaded_intent: downloaded === null ? null : downloaded.intent,
    install_on_exit: updater.installOnExit,
    switch: preference !== null && relation === "waiting" ? judgeSwitch(preference) : null,
  };
}

/**
 * 等待中立即切换到偏好通道 target 的判定，与后端同一套，只读本次会话的结果，按先后命中即停：没取过 target 的清单为
 * unknown；取清单失败或旧于本机记录为 check_failed；404 为 not_published；清单头 h 不比当前旧、或已有自动更新候选为
 * caught_up；出厂底线缺失、h 低于 target 的底线或见过的版本为 below_floor；本次会话因读不了本机数据、没有切换能力
 * 拒过 h 为 data_too_new、target_unsupported；其余为 ready。
 */
function judgeSwitch(target: UpdateChannel): SwitchJudgmentDto {
  const head = updater.heads.find((h) => h.channel === target);
  const judged = (state: SwitchState): SwitchJudgmentDto => ({
    target_channel: target,
    state,
    version: head === undefined ? null : head.version,
    date: head === undefined ? null : head.date,
  });
  if (head === undefined) return judged("unknown");
  if (head.state === "failed" || head.state === "stale") return judged("check_failed");
  if (head.state === "not_published") return judged("not_published");
  const h = head.version;
  if (h === null) throw new Error(`${target} 已发布却没有清单头版本`);
  if (compareVersions(h, updater.current) >= 0 || updater.available !== null) return judged("caught_up");
  if (belowFloor(h, target)) return judged("below_floor");
  const refusedFor = (reason: RefusedUpdateDto["reason"]) => updater.refused.some((r) => r.channel === target && r.reason === reason && compareVersions(r.version, h) === 0);
  if (refusedFor("data_too_new")) return judged("data_too_new");
  if (refusedFor("target_unsupported")) return judged("target_unsupported");
  return judged("ready");
}

function belowFloor(h: string, target: UpdateChannel): boolean {
  if (releaseFloors === null) return true;
  const under = (bound: string | null | undefined) => typeof bound === "string" && compareVersions(h, bound) < 0;
  return under(releaseFloors[target]) || under(seenVersions[target]);
}

/** 下载切换包前重判不是 ready 时报的错，码、说法与 detail 同后端；ready 时为 null。 */
function switchDownloadError(judgment: SwitchJudgmentDto): IpcError | null {
  const { target_channel: channel, version } = judgment;
  switch (judgment.state) {
    case "ready":
      return null;
    case "not_published":
      return new IpcError("update_not_available", `${channel} 通道的清单不存在，暂无可切换的版本`);
    case "caught_up":
      return new IpcError("update_not_available", `${channel} 通道的 ${version} 已不比当前版本旧，或已检查到可用更新，无需切换`);
    case "below_floor":
      return new IpcError("update_below_floor", `${channel} 通道清单中的 ${version} 低于此构建的出厂底线或此电脑已记录的版本，更新源尚未同步`);
    case "data_too_new":
      return new IpcError("update_data_too_new", `${version} 无法读取此电脑上的数据，本次会话不再切换到此版本`, { version, channel });
    case "target_unsupported":
      return new IpcError("update_switch_target_unsupported", `${version} 不支持直接切换通道，本次会话不再切换到此版本`, { version, channel });
    case "unknown":
    case "check_failed":
      // 下载开头刚取过清单：偏好通道的清单旧于本机记录时检查已经报错，走不到这里
      throw new Error(`刚取过 ${channel} 的清单，判定不该是 ${judgment.state}`);
  }
}

/** 偏好比包的通道慢才谈得上立即切换，否则报 update_not_available；返回目标通道。 */
function switchTarget(packageChannel: UpdateChannel): UpdateChannel {
  const preference = effectivePreference(packageChannel);
  if (relationOf(preference, packageChannel) !== "waiting") {
    throw new IpcError("update_not_available", `当前偏好的更新通道 ${preference} 不比此版本所属的 ${packageChannel} 慢，无需切换`);
  }
  return preference;
}

/** 判定为 ready 时要切换到的版本：版本、说明与日期取自目标通道此刻的清单。 */
function switchCandidate(judgment: SwitchJudgmentDto): UpdateDto {
  const channel = judgment.target_channel;
  const manifest = manifests[channel];
  // 判定与取清单在同一次调用里，ready 的版本必是此刻清单头的版本
  if (manifest.state !== "published" || manifest.version !== judgment.version) throw new Error(`${channel} 的判定与此刻的清单对不上`);
  return { version: manifest.version, current_version: updater.current, notes: manifest.notes, date: manifest.date, channel, switch: true };
}

function headOf(channel: UpdateChannel): ChannelHeadDto {
  const manifest = manifests[channel];
  switch (manifest.state) {
    case "published":
      return { channel, state: "published", version: manifest.version, date: manifest.date };
    case "stale":
      return { channel, state: "stale", version: manifest.version, date: null };
    case "not_published":
      return { channel, state: "not_published", version: null, date: null };
  }
}

/**
 * 自动更新挑候选的规则，与后端同一套：要比当前新；关系不是等待、又跟到比包更慢的通道时，核心号要前进（测试版跟随同号
 * 正式版例外：两者是同一份源码）；本次会话没拒过。
 */
function isCandidate(version: string, channel: UpdateChannel, packageChannel: UpdateChannel, relation: ChannelRelation): boolean {
  if (compareVersions(version, updater.current) <= 0) return false;
  const slower = CHANNELS.indexOf(channel) > CHANNELS.indexOf(packageChannel);
  const sameSource = packageChannel === "beta" && channel === "stable";
  if (relation !== "waiting" && slower && !sameSource && compareCores(parseVersion(version), parseVersion(updater.current)) <= 0) return false;
  return !updater.refused.some((r) => r.version === version && r.channel === channel);
}

/** 与后端一致：已下载的包按用意决定去留，丢弃时一并撤销「退出时安装」。 */
function settle(found: UpdateDto | null): void {
  if (updater.downloaded !== null && !keepsDownloaded(updater.downloaded, found)) {
    updater.downloaded = null;
    updater.installOnExit = false;
  }
  updater.available = found;
}

/**
 * 挑出候选时，普通更新包只有与候选同一版才保留，切换包丢掉（已有比当前新的版本可装）；已是最新时普通更新包丢掉，
 * 切换包保留，除非它所属的通道这次取到的清单头已严格高于它（目标变了，要重新切换）。
 */
function keepsDownloaded(downloaded: DownloadedPackage, found: UpdateDto | null): boolean {
  if (found !== null) return downloaded.intent === "update" && downloaded.version === found.version;
  if (downloaded.intent === "update") return false;
  return !updater.heads.some(
    (head) => head.channel === downloaded.channel && head.state === "published" && head.version !== null && compareVersions(head.version, downloaded.version) > 0,
  );
}

/**
 * 看偏好通道和比它慢的通道，各自的结果记进 channel_heads。偏好通道的清单旧于本机记录时整次失败，不拿更慢的通道顶上。
 * 挑中别的通道的候选、偏好又没存过时，同一次检查把当时包的通道写成偏好：装上那个通道的包之后仍按原来那条线收更新。
 */
function checkUpdate(): UpdateDto | null {
  const packageChannel = requireSupported();
  const preference = effectivePreference(packageChannel);
  const relation = relationOf(preference, packageChannel);
  const followed = CHANNELS.slice(CHANNELS.indexOf(preference));
  updater.heads = followed.map(headOf);
  const own = manifests[preference];
  if (own.state === "stale") {
    throw new IpcError("update_source_stale", `${preference} 通道的更新源返回的版本均旧于此电脑已记录的 ${own.seen}，更新源尚未同步`, {
      channel: preference,
      offered: [{ endpoint: manifestEndpoint(preference), version: own.version }],
      seen: own.seen,
    });
  }
  const candidates = followed
    .flatMap((channel) => {
      const manifest = manifests[channel];
      return manifest.state === "published" && isCandidate(manifest.version, channel, packageChannel, relation) ? [{ channel, manifest }] : [];
    })
    .sort((a, b) => compareVersions(b.manifest.version, a.manifest.version));
  if (candidates.length === 0) {
    // 偏好通道还没有发布、别的通道也没有候选：不算失败，本次会话已知的结果不动
    if (own.state === "not_published") return updater.available;
    settle(null);
    return null;
  }
  const picked = candidates[0];
  if (picked.channel !== packageChannel && updater.stored === null) updater.stored = packageChannel;
  const found: UpdateDto = {
    version: picked.manifest.version,
    current_version: updater.current,
    notes: picked.manifest.notes,
    date: picked.manifest.date,
    channel: picked.channel,
    switch: false,
  };
  settle(found);
  return found;
}

/** 按设定逐个试下载源、推进度，下完推一条校验签名的阶段：普通更新与切换包同一套。 */
async function simulateUpdatePackage(taskId: string): Promise<void> {
  for (let index = 0; index < failingUpdateSources; index++) {
    emitUpdateSource(taskId, index);
    await simulateBrokenSource(taskId);
  }
  emitUpdateSource(taskId, failingUpdateSources);
  await simulateMockDownload(taskId, 1, UPDATE_SIZE);
  emitCore({ task_id: taskId, kind: "stage", message: "更新包下载完成，正在校验签名" });
}

function dataTooNewError(update: UpdateDto): IpcError {
  return new IpcError("update_data_too_new", `${update.version} 可识别的数据格式旧于此电脑上的数据，安装后将无法读取现有数据，已丢弃`, { version: update.version, channel: update.channel });
}

async function downloadUpdate(args: MockArgs): Promise<UpdateDto> {
  const taskId = requireString(args, "taskId", "download_update");
  requireSupported();
  beginMockTask(taskId);
  try {
    if (updater.busy) throw busy();
    const update = updater.available;
    if (update === null) throw new IpcError("update_not_available", "尚未检查到可用更新");
    updater.busy = true;
    try {
      await simulateUpdatePackage(taskId);
      if (dataTooNew.has(update.version)) {
        updater.refused = [...updater.refused, { version: update.version, channel: update.channel, reason: "data_too_new", intent: "update" }];
        throw dataTooNewError(update);
      }
      updater.downloaded = { version: update.version, channel: update.channel, intent: "update" };
      return update;
    } finally {
      updater.busy = false;
    }
  } finally {
    endMockTask(taskId);
  }
}

/**
 * 与后端同序：先认支不支持自更新，再看有没有下载在进行，再看偏好是否比包的通道慢；之后与 check_update 同样取一次
 * 清单并落下结果（检查本身的失败原样报），按落下的结果判定。判定结果不当错误报。
 */
function prepareChannelSwitch(): SwitchPreparationDto {
  const packageChannel = requireSupported();
  if (updater.busy) throw busy();
  const target = switchTarget(packageChannel);
  checkUpdate();
  const judgment = judgeSwitch(target);
  return { judgment, candidate: judgment.state === "ready" ? switchCandidate(judgment) : null };
}

/**
 * 与后端同序：重查、重判，不是 ready 时按判定报错，清单头已不是 expectedVersion 报 update_not_available；之后下载，
 * 下完先看切换能力位、再看数据格式，被拒的记进 refused（intent 为 switch）。下载期间检查出了自动更新候选时不收。
 */
async function downloadChannelSwitch(args: MockArgs): Promise<UpdateDto> {
  const taskId = requireString(args, "taskId", "download_channel_switch");
  const expectedVersion = requireString(args, "expectedVersion", "download_channel_switch");
  const packageChannel = requireSupported();
  beginMockTask(taskId);
  try {
    if (updater.busy) throw busy();
    const target = switchTarget(packageChannel);
    checkUpdate();
    const judgment = judgeSwitch(target);
    const refusal = switchDownloadError(judgment);
    if (refusal !== null) throw refusal;
    if (judgment.version !== expectedVersion) {
      throw new IpcError("update_not_available", `${target} 通道的版本已变为 ${judgment.version}，不再是要切换到的 ${expectedVersion}`);
    }
    const update = switchCandidate(judgment);
    updater.busy = true;
    try {
      await simulateUpdatePackage(taskId);
      if (switchUnsupported.has(update.version)) {
        updater.refused = [...updater.refused, { version: update.version, channel: update.channel, reason: "target_unsupported", intent: "switch" }];
        throw new IpcError("update_switch_target_unsupported", `${update.version} 的安装包不支持直接切换通道，已丢弃`, { version: update.version, channel: update.channel });
      }
      if (dataTooNew.has(update.version)) {
        updater.refused = [...updater.refused, { version: update.version, channel: update.channel, reason: "data_too_new", intent: "switch" }];
        throw dataTooNewError(update);
      }
      const latest = updater.available;
      if (latest !== null) {
        throw new IpcError("update_not_available", `下载期间检查到更高版本 ${latest.version}，本次下载的 ${update.version} 已作废，请重新下载`);
      }
      updater.downloaded = { version: update.version, channel: update.channel, intent: "switch" };
      updater.installOnExit = false;
      return update;
    } finally {
      updater.busy = false;
    }
  } finally {
    endMockTask(taskId);
  }
}

/** 丢掉已下载的切换包，返回之后的更新信息；没有切换包时什么都不做，普通更新包不动。 */
function cancelChannelSwitch(): UpdaterInfoDto {
  requireSupported();
  if (updater.busy) throw busy();
  if (updater.downloaded !== null && updater.downloaded.intent === "switch") {
    updater.downloaded = null;
    updater.installOnExit = false;
  }
  return updaterInfo();
}

/**
 * 真后端装完即退出或重启；mock 直接切到新版本，相当于重启后的状态：本次会话的结果都没了，配置里的偏好还在。
 * 切换包装上之后包的通道就是偏好，关系回到 same。
 */
function installUpdate(): void {
  requireSupported();
  const downloaded = updater.downloaded;
  if (downloaded === null) throw notReady();
  updater = { ...seedUpdater(), current: downloaded.version, stored: updater.stored };
}

function setInstallOnExit(args: MockArgs): void {
  const enabled = args.enabled;
  if (typeof enabled !== "boolean") throw tauriArgError("set_install_on_exit", "enabled", "missing required key enabled");
  requireSupported();
  if (enabled && updater.downloaded === null) throw notReady();
  if (enabled && updater.downloaded !== null && updater.downloaded.intent === "switch") throw new IpcError("update_not_ready", "切换通道的安装包只能立即安装");
  updater.installOnExit = enabled;
}

/**
 * 与后端同序：先认通道名，再看支不支持自更新，再看有没有更新包在下载。生效的偏好变了才作废本次会话按旧偏好得出的结果。
 * 后端这时还会清掉 refused 里 preference_unsaved 的条目；假后端不模拟写不进偏好，refused 里只有 data_too_new 与
 * target_unsupported，它们不随改通道清掉。已下载的包不论用意都作废。
 */
function setUpdateChannel(args: MockArgs): UpdaterInfoDto {
  const channel = requireString(args, "channel", "set_update_channel");
  if (!isUpdateChannel(channel)) throw new IpcError("invalid_argument", `更新通道「${channel}」不是 dev、beta、stable 之一`);
  const packageChannel = requireSupported();
  if (updater.busy) throw busy();
  const before = effectivePreference(packageChannel);
  updater.stored = channel;
  if (channel !== before) {
    updater.available = null;
    updater.downloaded = null;
    updater.installOnExit = false;
    updater.heads = [];
  }
  return updaterInfo();
}

export const handlers: MockHandlers = {
  memory_advice: (args) => memoryAdvice(args),
  is_first_run: () => !isFirstRunCompleted(),
  complete_first_run: (args) => completeFirstRun(args),
  usage_notice_acceptance: () => usageNoticeAcceptance(),
  accept_usage_notice: (args) => acceptUsageNotice(args),
  startup_notices: () => startupNotices,
  probe_network: () => networkReachable,
  list_pinned_servers: () => pinned,
  set_pinned_servers: (args) => setPinnedServers(args),
  set_pinned_server_instance: (args) => setPinnedServerInstance(args),
  list_known_servers: () => listKnownServers(),
  ping_servers: (args) => pingServers(args),
  list_news: (args) => listNews(args),
  updater_info: () => updaterInfo(),
  // 假后端不拉起安装程序，也就没有没起来的那一次
  update_installer_missed: () => null,
  check_update: () => checkUpdate(),
  download_update: (args) => downloadUpdate(args),
  install_update: () => installUpdate(),
  set_install_on_exit: (args) => setInstallOnExit(args),
  set_update_channel: (args) => setUpdateChannel(args),
  prepare_channel_switch: () => prepareChannelSwitch(),
  download_channel_switch: (args) => downloadChannelSwitch(args),
  cancel_channel_switch: () => cancelChannelSwitch(),
};

export function reset(): void {
  startupNotices = [];
  networkReachable = true;
  pinned = SEED_PINNED.map((s) => ({ ...s }));
  updater = seedUpdater();
  failingUpdateSources = 0;
  manifests = seedManifests();
  forcedUnsupported = null;
  dataTooNew = new Set();
  switchUnsupported = new Set();
  releaseFloors = {};
  seenVersions = {};
}

// 固定的服务器在后端是配置的一部分；启动提示与更新状态每次启动重新得出，不存。
// 更新通道的偏好在后端也存在配置里，这里却不存：它是相对包的版本说的，而假后端的版本每次刷新都回到种子。
// 版本 2：固定项多了记住的实例。
export const persist: MockPersist = {
  version: 2,
  snapshot: () => pinned,
  restore: (data) => {
    pinned = data as PinnedServerDto[];
  },
};
