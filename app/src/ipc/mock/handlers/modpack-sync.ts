// 整合包就地更新的假后端：状态、版本表、计划、更新、回到上一版、处理中断的操作、更新记录、清备份与跟随级别，
// 外加给界面测出路用的故障注入。版本表与逐版文件清单来自 modpack-sync-fixtures；第一步的新版本检查在 handlers/modpack 里，
// 算法与它记下的信号在这里。
//
// 盘上的样子分两处：mods/ 顶层的 jar 以 Mod 领域（handlers/mods）的文件表为准，玩家在 Mod 页删掉、停用的这里都看得到；
// 其余落点（配置）浏览器里没有磁盘，被玩家改过、已经不在的记在状态里的两张表上。计划按后端的三档策略表逐个落点合并
// 「整合包新版要的、整合包记录里的、盘上的」，只保留夹具用得到的那几格；内容核对只看落点（mods/ 下与可执行扩展名），
// 不读文件头。整合包的版本号只经 setMockInstanceModpack 改。
//
// 更新与回到上一版都先写下未完成（两端的整份状态），落地成功再清掉：停在半途时启动被拒，继续完成换上后一端，
// 回到中断前的版本换回前一端。状态按实例名存、不分大小写，与后端放在实例目录里一致，改名、删除、移动由实例领域通知过来。
//
// 自托管签名整合包的实例没有平台整合包记录，绑定在 handlers/pack-signed-card：状态、更新与回到上一版照样走这里，
// 版本 id 是 signed-<期号>-<序号>。账本记着的版本与服主最新的那一版在订阅时由 seedMockSignedSync 种下；更新只能到绑定上
// 见过的那一版，不算计划，摘要哈希即启动前检查交出的那份；落地之后结算绑定。

import type { InstallPhase, Platform } from "../../../domain/types";
import { IpcError } from "../../errors";
import type { InstanceDto, InstanceModpackDto } from "../../instances";
import { DISTRIBUTION_BLOCKED, PACK_FILE_UNAVAILABLE, type BlockedFileDto, type ModpackUpdateCheckDto, type ModpackVersionBriefDto, type PackLoader, type PackLoaderKind } from "../../modpack";
import type {
  BackfillDto,
  ConfirmReasonDto,
  DelistSignalDto,
  FollowLevel,
  GateRule,
  HistoryModDto,
  ManagedModDto,
  ModpackBackupUsageDto,
  ModpackHistoryEntryDto,
  ModpackPlanDto,
  ModpackSyncOutcomeDto,
  ModpackSyncStatusDto,
  ModpackVersionDto,
  PackLineDto,
  PackVersionRefDto,
  PauseReason,
  PlanChoicesDto,
  PlanLineDto,
  PlanModDto,
} from "../../modpack-sync";
import type { ReleaseChannel } from "../../mods";
import { PACK_REVOKED } from "../../pack-gate";
import type { SignedStatusDto } from "../../pack-signed";
import { byCodeUnit } from "../catalog";
import { findMockSyncVersion, FO_PROJECT_ID, mockStableHex, mockSyncVersions, type MockSyncFile, type MockSyncVersion } from "../modpack-sync-fixtures";
import type { MockArgs, MockHandlers, MockPersist } from "../types";
import { ensureMockGameDir, tauriArgError } from "./config";
import { argReader, runMockTask } from "./discover";
import {
  acquireMockInstance,
  acquireMockInstanceWithBases,
  handlers as instanceHandlers,
  mockInheritanceChain,
  mockInstanceFacts,
  mockInstanceModpack,
  phase,
  requireMockInstanceId,
  setMockInstanceModpack,
  setMockInstanceVersion,
  withMockInstance,
  type MockChainHold,
} from "./instances";
import { fakeBatch, fakeGroupedBatch, idleStep, loaderTail, paceTick, paceWait, runtimeFiles, walkIdle } from "./modpack";
import { DISABLED_SUFFIX, ledgerKey, mockInstance, replaceMockPackMods } from "./mods";
import { mockSignedPlanDigest, mockSignedStatus, mockSignedVersionId, parseMockSignedVersionId, recordMockSignedNotes, settleMockSignedApply } from "./pack-signed-card";

/** 与后端的大下载阈值一致（1 GiB）。 */
const LARGE_DOWNLOAD_BYTES = 1 << 30;
const HISTORY_MAX = 50;
/** pack 类备份留几份。 */
const PACK_BACKUPS_KEPT = 2;
/** 落地那一步（不看取消）等几拍：浏览器预览里看得见这一步。 */
const APPLY_TICKS = 2;

// 换了游戏版本或加载器的更新以 downloads 顶替 modpack_sync_fetch，同一个故障点
const SYNC_STEPS = ["modpack_sync_plan", "modpack_sync_fetch", "downloads", "modpack_sync_apply", "modpack_sync_restore", "modpack_sync_resume"] as const;
type SyncStep = (typeof SYNC_STEPS)[number];

/** CurseForge 版本的 Fabulously Optimized 工程号（与 catalog.ts 同一条）。 */
export const FO_CF_PROJECT_ID = "396246";

const CF_VERSION_MAP: readonly { from: string; id: string; date: string }[] = [
  { from: "fo-641", id: "5880001", date: "2026-10-25T06:00:00Z" },
  { from: "fo-650", id: "5880002", date: "2026-11-20T06:00:00Z" },
  { from: "fo-651", id: "5880003", date: "2026-11-24T06:00:00Z" },
];

const CF_VERSIONS: readonly MockSyncVersion[] = CF_VERSION_MAP.map(({ from, id, date }) => {
  const base = findMockSyncVersion(FO_PROJECT_ID, from);
  if (base === undefined) throw new Error(`夹具缺少基础版本 ${from}`);
  return {
    ...base,
    brief: { ...base.brief, version_id: id, date_published: date },
    sha512: mockStableHex(`cf-pack:${id}`, 128),
  };
});

const MOCK_UPDATE_BLOCKED_FILES: readonly BlockedFileDto[] = [
  {
    project_id: 900101,
    file_id: 5001001,
    file_name: "cf-restricted-update.jar",
    web_url: "https://www.curseforge.com/minecraft/mc-mods/cf-restricted-update/files/5001001",
    destination: "mods/cf-restricted-update.jar",
    sha1: "b".repeat(40),
    fingerprint: 0,
    size: 4096,
  },
];

function syncVersionsFor(projectId: string): readonly MockSyncVersion[] | undefined {
  if (projectId === FO_CF_PROJECT_ID) return CF_VERSIONS;
  return mockSyncVersions(projectId);
}

function findSyncVersionFor(projectId: string, versionId: string): MockSyncVersion | undefined {
  const versions = syncVersionsFor(projectId);
  return versions === undefined ? undefined : versions.find((v) => v.brief.version_id === versionId);
}

const FILE_UNAVAILABLE_STATES = ["malware", "withdrawn", "unusable", "missing"] as const;
export type MockFileUnavailableState = (typeof FILE_UNAVAILABLE_STATES)[number];

// ---------------------------------------------------------------- 故障注入

export type MockModpackFault =
  /** 那条命令报网络失败（detail.network 为 connect）；plan 也作用于更新开工时的重算，versions 也作用于回到上一版的核对。 */
  | { kind: "unreachable"; command: "check" | "versions" | "plan" }
  /** 在那一步以给定码失败：替换文件之前的步骤什么都不变；替换文件与回到上一版那一步失败留下未完成。 */
  | { kind: "fail_step"; step: SyncStep; code: string; message: string }
  /** 更新停在替换文件那一步，留下未完成，任务以 io 失败。 */
  | { kind: "interrupt" }
  /** 下一次 update_modpack 重算出不同的摘要哈希；用过即清。 */
  | { kind: "plan_changed" }
  /** 没有整合包记录的实例，计划与更新报 modpack_sync_backfill_unavailable。 */
  | { kind: "backfill_unavailable" }
  /** current：检查时当前版本查不到（记撤下信号与暂停）；previous：上一版不在版本列表里。 */
  | { kind: "taken_down"; target: "current" | "previous" }
  /** 作者收起了当前版本：检查的 current_listed 为 false，版本表里没有它。 */
  | { kind: "hidden" }
  /** 检查时把当前版本记进发布后被改的版本。 */
  | { kind: "content_changed" }
  | { kind: "version_unavailable" }
  | { kind: "unverified" }
  | { kind: "disk_space" }
  /** CurseForge 缺少 API 密钥：检查返回 unreachable(key_missing)，版本表与计划报错。 */
  | { kind: "key_missing" }
  /** CurseForge 拒绝 API 密钥：检查返回 unreachable(key_rejected)，版本表与计划报错。 */
  | { kind: "key_rejected" }
  /** 平台将当前版本标成检出恶意：检查返回 platform_malware。 */
  | { kind: "platform_malware" }
  /** 更新下载阶段遇到需要手动下载的文件：报 distribution_blocked 并带文件清单。 */
  | { kind: "distribution_blocked" }
  /** 目标版本引用了平台上已不可用的文件：计划报 pack_file_unavailable。 */
  | { kind: "file_unavailable"; state: MockFileUnavailableState };

let fault: MockModpackFault | null = null;

/**
 * 换上或清掉故障（null）。故障一直生效到换掉或清掉（plan_changed 只作用于下一次更新），只在内存里，不随 reset 以外的事复位。
 * 开发控制台经 __sk.modpackFault 也走这里，所以认不出的写法直接抛错，不静默当成没有故障。
 */
export function setMockModpackFault(next: MockModpackFault | null): void {
  fault = next === null ? null : checkedFault(next);
}

function checkedFault(next: MockModpackFault): MockModpackFault {
  const bad = () => new Error(`无法识别的整合包故障：${JSON.stringify(next)}`);
  switch (next.kind) {
    case "unreachable":
      if (!["check", "versions", "plan"].includes(next.command)) throw bad();
      break;
    case "fail_step":
      if (!(SYNC_STEPS as readonly string[]).includes(next.step) || typeof next.code !== "string" || typeof next.message !== "string") throw bad();
      break;
    case "taken_down":
      if (next.target !== "current" && next.target !== "previous") throw bad();
      break;
    case "interrupt":
    case "plan_changed":
    case "backfill_unavailable":
    case "hidden":
    case "content_changed":
    case "version_unavailable":
    case "unverified":
    case "disk_space":
    case "key_missing":
    case "key_rejected":
    case "platform_malware":
    case "distribution_blocked":
      break;
    case "file_unavailable":
      if (!(FILE_UNAVAILABLE_STATES as readonly string[]).includes(next.state)) throw bad();
      break;
    default:
      throw bad();
  }
  return { ...next };
}

function unreachableFor(command: "check" | "versions" | "plan"): boolean {
  return fault !== null && fault.kind === "unreachable" && fault.command === command;
}

function faultIs(kind: MockModpackFault["kind"]): boolean {
  return fault !== null && fault.kind === kind;
}

/** 当前故障是在这一步失败时抛出给定的错误。 */
function failAt(step: SyncStep): void {
  if (fault !== null && fault.kind === "fail_step" && fault.step === step) throw new IpcError(fault.code, fault.message);
}

function takePlanChanged(): boolean {
  if (!faultIs("plan_changed")) return false;
  fault = null;
  return true;
}

// ---------------------------------------------------------------- 状态

type LedgerOrigin = "import" | "backfill";

interface LedgerEntry {
  /** 落点写法；mods/ 下的是启用态写法。 */
  path: string;
  size: number;
  /** 落樱写下的内容（夹具的内容标识）。 */
  hash: string;
  provenance: MockSyncFile["provenance"];
  project_id: string | null;
  title: string | null;
  /** 补账时玩家选了保持不要：不补回，以后更新也不放回。 */
  kept_away: boolean;
}

interface Ledger {
  origin: LedgerOrigin;
  entries: LedgerEntry[];
}

interface Runtime {
  minecraft: string;
  loader: PackLoader | null;
}

/** 一份能整份换上的整合包状态：pack 类备份与未完成的两端都存它。 */
interface PackSide {
  version: PackVersionRefDto;
  runtime: Runtime;
  ledger: Ledger | null;
  /** 盘上内容与整合包记录不同的落点（小写）。 */
  modified: string[];
  /** 不在 mods/ 下、盘上已经没有的落点（小写）。 */
  missing: string[];
  /** mods/ 下与这份状态相关、此刻在盘上的文件名（含 .disabled）。 */
  mods: string[];
}

interface PackBackup {
  backup_id: string;
  /** 回到这份备份就是回到这个版本。 */
  version: PackVersionRefDto;
  bytes: number;
  created_at: number;
  side: PackSide;
}

/** 玩家改过、更新时换下来的文件；随那次更新的 pack 类备份一起被回滚放回。 */
interface PlayerBackup {
  backup_id: string;
  pack_backup_id: string;
  bytes: number;
  created_at: number;
}

/** 落地时与文件一起换的账：备份与暂停。 */
interface Books {
  backups: PackBackup[];
  player: PlayerBackup[];
  paused: PauseReason | null;
}

interface PendingApply {
  kind: "update" | "rollback";
  from: PackVersionRefDto | null;
  to: PackVersionRefDto;
  created_at: number;
  before: { side: PackSide; books: Books };
  after: { side: PackSide; books: Books };
  /** 做完时写下的那条更新记录；继续完成时种类改为 finish。 */
  entry: ModpackHistoryEntryDto;
  /** 两次核对都对不上、继续完成或回到中断前时不碰并移出记录的文件（假后端只由 seedMockModpackState 造）。 */
  unlinked: string[];
}

/** 服主发过的一版签名整合包：称呼、游戏版本与加载器、落樱照它写下的文件、服主为它写的更新说明。 */
export interface MockSignedRelease {
  version: PackVersionRefDto;
  minecraft: string;
  loader: PackLoader | null;
  files: readonly MockSyncFile[];
  notes: string | null;
}

/** 签名整合包实例才有的两样：账本记着的这一版，绑定上缓存的服主最新的那一版（后端的 seen 清单）。 */
interface SignedBook {
  current: PackVersionRefDto;
  seen: MockSignedRelease;
}

interface SyncState {
  /** 签名整合包实例订阅时种下；平台整合包实例与没经假后端订阅的为 null。 */
  signed: SignedBook | null;
  level: FollowLevel;
  delay_24h: boolean;
  paused: PauseReason | null;
  delisted: DelistSignalDto | null;
  modified_versions: string[];
  ledger: Ledger | null;
  modified: string[];
  missing: string[];
  backups: PackBackup[];
  player: PlayerBackup[];
  /** 新的在前。 */
  history: ModpackHistoryEntryDto[];
  pending: PendingApply | null;
}

let states = new Map<string, SyncState>();
/** 同一毫秒里的几次操作 id 也不重。 */
let sequence = 0;

function keyOf(id: string): string {
  return id.toLowerCase();
}

function freshState(modpack: Pick<InstanceModpackDto, "platform">): SyncState {
  return {
    signed: null,
    // 与后端一样：没有跟随设置的平台实例按提示，本地文件导入的不跟随
    level: modpack.platform === null ? "none" : "prompt",
    delay_24h: false,
    paused: null,
    delisted: null,
    modified_versions: [],
    ledger: null,
    modified: [],
    missing: [],
    backups: [],
    player: [],
    history: [],
    pending: null,
  };
}

/** 只读：没有存过状态的实例按缺省给一份，不记下。 */
function peekState(id: string, modpack: InstanceModpackDto): SyncState {
  const known = states.get(keyOf(id));
  return known === undefined ? freshState(modpack) : known;
}

/** 要改状态时用：没有就建一份记下。 */
function ensureState(id: string, modpack: Pick<InstanceModpackDto, "platform">): SyncState {
  const known = states.get(keyOf(id));
  if (known !== undefined) return known;
  const fresh = freshState(modpack);
  states.set(keyOf(id), fresh);
  return fresh;
}

function nextId(prefix: string): string {
  sequence += 1;
  return `${prefix}-${Date.now()}-${sequence}`;
}

// ---------------------------------------------------------------- 实例与平台

function requireReady(id: string): void {
  requireMockInstanceId(id);
  if (mockInstanceFacts(id) === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
}

function instanceDto(id: string): InstanceDto {
  const found = (instanceHandlers.list_instances({}) as InstanceDto[]).find((i) => i.id === id);
  if (found === undefined) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  return found;
}

const PACK_LOADER_KINDS: readonly PackLoaderKind[] = ["fabric", "quilt", "forge", "neoforge"];

function runtimeOf(id: string): Runtime {
  const dto = instanceDto(id);
  if (dto.mc_version === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  const loader = dto.loaders.find((l) => (PACK_LOADER_KINDS as readonly string[]).includes(l.kind));
  return {
    minecraft: dto.mc_version,
    loader: loader === undefined || loader.version === null ? null : { kind: loader.kind as PackLoaderKind, version: loader.version },
  };
}

function sameRuntime(a: Runtime, b: Runtime): boolean {
  return a.minecraft === b.minecraft && JSON.stringify(a.loader) === JSON.stringify(b.loader);
}

function notPlatform(id: string): IpcError {
  return new IpcError("modpack_sync_not_platform", `实例 ${id} 不是从平台整合包导入的，无法就地更新`, { id });
}

function modpackOf(id: string): InstanceModpackDto {
  const modpack = mockInstanceModpack(id);
  if (modpack === null) throw notPlatform(id);
  return modpack;
}

/** 签名整合包实例的绑定；有平台整合包记录的实例与没订阅签名整合包的为 null。 */
function signedBindingOf(id: string): SignedStatusDto | null {
  return mockInstanceModpack(id) === null ? mockSignedStatus(id) : null;
}

/** 要改状态时用：平台整合包与签名整合包的实例没有就建一份记下，两样都不是报 not_platform。 */
function ensurePackState(id: string): SyncState {
  const modpack = mockInstanceModpack(id);
  if (modpack !== null) return ensureState(id, modpack);
  if (mockSignedStatus(id) === null) throw notPlatform(id);
  return ensureState(id, { platform: null });
}

/** 要落地的操作开工时实例的整合包版本：签名整合包取账本记着的那一版，平台整合包取整合包记录。 */
function appliedVersion(id: string, state: SyncState): PackVersionRefDto {
  return state.signed !== null ? state.signed.current : requireCurrent(modpackOf(id));
}

function releaseRuntime(release: MockSignedRelease): Runtime {
  return { minecraft: release.minecraft, loader: release.loader === null ? null : { ...release.loader } };
}

/** 照服主那一版写下的整合包记录：签名整合包的账本与订阅一样算导入来的。 */
function releaseLedger(release: MockSignedRelease): Ledger {
  return { origin: "import", entries: release.files.map((f) => entryOf(f, false)) };
}

/** 就地更新支持 Modrinth 与 CurseForge：没有平台来源报 not_platform。 */
function requirePlatform(id: string): { modpack: InstanceModpackDto; platform: Platform; projectId: string; versionId: string } {
  const modpack = modpackOf(id);
  if (modpack.platform === null || modpack.project_id === null || modpack.version_id === null) throw notPlatform(id);
  return { modpack, platform: modpack.platform, projectId: modpack.project_id, versionId: modpack.version_id };
}

function keyFaultError(): IpcError | null {
  if (faultIs("key_missing")) return new IpcError("curseforge_key_missing", "缺少 CurseForge API 密钥");
  if (faultIs("key_rejected")) return new IpcError("curseforge_key_rejected", "CurseForge 拒绝了当前 API 密钥");
  return null;
}

function unreachable(): IpcError {
  return new IpcError("mod_platform_failed", "Modrinth 请求失败: 无法连接到服务器", { network: "connect", causes: ["无法连接到 api.modrinth.com"] });
}

/** 夹具里没有的工程：平台那边是 404。 */
function projectVersions(projectId: string): readonly MockSyncVersion[] {
  const versions = syncVersionsFor(projectId);
  if (versions === undefined) throw new IpcError("mod_platform_failed", "平台请求失败: HTTP 404", { status: 404 });
  return versions;
}

function refOf(version: MockSyncVersion): PackVersionRefDto {
  return { version_id: version.brief.version_id, version_number: version.brief.version_number, name: version.brief.name, published_at: version.brief.date_published };
}

/** 实例此刻的整合包版本：版本号取整合包记录，名称与发布时刻取版本表（不在表里的不知道）。 */
function currentRef(modpack: InstanceModpackDto): PackVersionRefDto | null {
  if (modpack.version_id === null) return null;
  const known = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, modpack.version_id);
  return {
    version_id: modpack.version_id,
    version_number: modpack.version,
    name: known === undefined ? null : known.brief.name,
    published_at: known === undefined ? null : known.brief.date_published,
  };
}

function requireCurrent(modpack: InstanceModpackDto): PackVersionRefDto {
  const current = currentRef(modpack);
  if (current === null) throw new Error(`mock 整合包 ${modpack.name} 的记录缺版本 id`);
  return current;
}

/** 回到上一版的目标：最新的那份 pack 类备份。 */
function rollbackTarget(state: SyncState): PackBackup | null {
  const newest = state.backups[0];
  return newest === undefined ? null : newest;
}

/** 平台版本列表里有没有它（叠上故障）。 */
function listed(version: MockSyncVersion, currentId: string | null, state: SyncState): boolean {
  const id = version.brief.version_id;
  if (version.status !== "listed") return false;
  if (id === currentId && (faultIs("hidden") || takenDown("current"))) return false;
  const previous = rollbackTarget(state);
  return !(previous !== null && id === previous.version.version_id && takenDown("previous"));
}

/** 按 id 直查还取得到（作者收起的也取得到，撤下的取不到）。 */
function fetchable(version: MockSyncVersion, currentId: string | null): boolean {
  return !(version.brief.version_id === currentId && takenDown("current"));
}

function takenDown(target: "current" | "previous"): boolean {
  return fault !== null && fault.kind === "taken_down" && fault.target === target;
}

/** 候选在不在实例这条版本线上：作者没贴的那一维不拿来排除，实例没有加载器时贴了加载器的算别的线（与后端一致）。 */
function onLine(runtime: Runtime, brief: ModpackVersionBriefDto): boolean {
  const game = brief.game_versions.length === 0 || brief.game_versions.includes(runtime.minecraft);
  const loader = runtime.loader === null ? brief.loaders.length === 0 : brief.loaders.length === 0 || brief.loaders.includes(runtime.loader.kind);
  return game && loader;
}

const CHANNEL_RANK: Readonly<Record<ReleaseChannel, number>> = { release: 0, beta: 1, alpha: 2 };

// ---------------------------------------------------------------- 新版本检查（handlers/modpack 的 check_modpack_update 调）

/**
 * 与后端同一口径：只看平台状态为 listed、发布类型被当前版本放行、发布时刻晚于当前版本的；同一条线上最新的报 newer，
 * 别的线上最新的报 other_line。当前版本不在列表里时按 id 直查一次，取得到是作者收起（current_listed 为 false），
 * 取不到是撤下：记下架信号与暂停。整个工程没了同样按撤下处理。
 */
export function checkMockModpackUpdate(id: string, projectId: string, currentId: string): ModpackUpdateCheckDto {
  if (unreachableFor("check")) throw unreachable();
  const now = Date.now();
  if (faultIs("key_missing")) return { kind: "unreachable", checked_at_ms: now, reason: "key_missing" };
  if (faultIs("key_rejected")) return { kind: "unreachable", checked_at_ms: now, reason: "key_rejected" };
  if (faultIs("platform_malware")) return { kind: "platform_malware", checked_at_ms: now, version_id: currentId };
  const modpack = modpackOf(id);
  const state = ensureState(id, modpack);
  const versions = syncVersionsFor(projectId);
  if (versions === undefined) {
    markDelisted(state, { kind: "project", version_id: currentId, seen_at: now });
    return { kind: "current_missing", checked_at_ms: now };
  }
  const current = versions.find((v) => v.brief.version_id === currentId && fetchable(v, currentId));
  if (current === undefined) {
    markDelisted(state, { kind: "version", version_id: currentId, seen_at: now });
    return { kind: "current_missing", checked_at_ms: now };
  }
  // 又查得到了：之前记下的撤下信号不再成立；暂停只显示，本步没有恢复入口，留着
  state.delisted = null;
  if (faultIs("content_changed") && !state.modified_versions.includes(currentId)) state.modified_versions.push(currentId);
  const runtime = runtimeOf(id);
  const rank = CHANNEL_RANK[current.brief.release_channel];
  let newer: ModpackVersionBriefDto | null = null;
  let otherLine: ModpackVersionBriefDto | null = null;
  for (const candidate of versions) {
    const brief = candidate.brief;
    if (!listed(candidate, currentId, state) || brief.date_published <= current.brief.date_published || CHANNEL_RANK[brief.release_channel] > rank) continue;
    if (onLine(runtime, brief)) {
      if (newer === null || brief.date_published > newer.date_published) newer = brief;
    } else if (otherLine === null || brief.date_published > otherLine.date_published) {
      otherLine = brief;
    }
  }
  return { kind: "checked", checked_at_ms: now, newer, other_line: otherLine, current_listed: listed(current, currentId, state) };
}

function markDelisted(state: SyncState, signal: DelistSignalDto): void {
  state.delisted = signal;
  state.paused = "delisted";
}

// ---------------------------------------------------------------- 导入时建账（handlers/modpack 的 install_modpack 调）

/**
 * 导入成功的新实例建整合包记录。Modrinth 上夹具里有的版本按那一版的文件清单记；别的来源没有清单，按落进 mods/ 的文件记。
 * 同名实例留下的旧状态一并丢掉：新实例不继承它。
 */
export function recordMockModpackImport(id: string, modpack: InstanceModpackDto): void {
  const state = freshState(modpack);
  const fixture =
    modpack.platform !== null && modpack.project_id !== null && modpack.version_id !== null ? findSyncVersionFor(modpack.project_id, modpack.version_id) : undefined;
  const entries =
    fixture === undefined
      ? mockInstance(id).files.map((f): LedgerEntry => {
          const path = `mods/${ledgerKey(f.file_name)}`;
          return { path, size: f.size, hash: `${path}#import`, provenance: "platform", project_id: null, title: null, kept_away: false };
        })
      : fixture.files.map((f) => entryOf(f, false));
  state.ledger = { origin: "import", entries };
  states.set(keyOf(id), state);
}

function entryOf(file: MockSyncFile, keptAway: boolean): LedgerEntry {
  return { path: file.path, size: file.size, hash: file.hash, provenance: file.provenance, project_id: file.project_id, title: file.title, kept_away: keptAway };
}

// ---------------------------------------------------------------- 落点规则（与后端的 policy 同一张表）

type Policy = "managed" | "soft" | "seed" | "other";

const SEED_FILES = new Set(["options.txt", "optionsof.txt", "optionsshaders.txt", "servers.dat"]);
const EXECUTABLE_EXTS = new Set(["jar", "exe", "dll", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "lnk", "url", "msi", "msp", "scr", "cpl", "reg", "pif"]);

function stripDisabled(path: string): string {
  return path.toLowerCase().endsWith(DISABLED_SUFFIX) ? path.slice(0, -DISABLED_SUFFIX.length) : path;
}

function policyOf(path: string): Policy {
  const lower = path.toLowerCase();
  const slash = lower.indexOf("/");
  if (slash === -1) return SEED_FILES.has(lower) ? "seed" : "other";
  const top = lower.slice(0, slash);
  // tacz/ 只有直接放着的枪包受管：目录里其余的分不清是不是 TaCZ 自己写、会重写的，按其余路径只补不覆盖。
  if (top === "tacz") return !lower.slice(slash + 1).includes("/") && lower.endsWith(".zip") ? "managed" : "other";
  if (top === "mods" || top === "kubejs" || top === "scripts") return "managed";
  if (top === "config" || top === "defaultconfigs" || top === "resourcepacks" || top === "shaderpacks") return "soft";
  return "other";
}

/** 直接在 mods/ 下的 .jar（或 .jar.disabled）：摘要里数 Mod、Mod 页标记都按它。 */
function isModPath(path: string): boolean {
  const lower = stripDisabled(path.toLowerCase());
  return lower.startsWith("mods/") && !lower.slice("mods/".length).includes("/") && lower.endsWith(".jar");
}

function isScriptPath(path: string): boolean {
  const lower = path.toLowerCase();
  return lower.startsWith("kubejs/") || lower.startsWith("scripts/");
}

/** 只看落点的两条：mods/ 下任意深度，可执行扩展名（kubejs/、scripts/ 下的除外）。 */
function pathGate(path: string): GateRule | null {
  const lower = path.toLowerCase();
  if (lower.startsWith("mods/")) return "mods_dir";
  if (isScriptPath(lower)) return null;
  const name = stripDisabled(lower).split("/").pop();
  if (name === undefined) throw new Error("split 至少返回一段");
  const dot = name.lastIndexOf(".");
  return dot > 0 && EXECUTABLE_EXTS.has(name.slice(dot + 1)) ? "executable_ext" : null;
}

function baseName(path: string): string {
  const name = path.split("/").pop();
  if (name === undefined) throw new Error("split 至少返回一段");
  return name;
}

// ---------------------------------------------------------------- 盘上

interface DiskView {
  /** mods/ 顶层 jar 的落点（小写、启用态写法）→ 盘上的文件名。 */
  mods: Map<string, string>;
  modified: Set<string>;
  missing: Set<string>;
}

function diskView(id: string, state: SyncState): DiskView {
  const mods = new Map<string, string>();
  for (const file of mockInstance(id).files) {
    const path = `mods/${ledgerKey(file.file_name)}`;
    if (isModPath(path)) mods.set(path.toLowerCase(), file.file_name);
  }
  return { mods, modified: new Set(state.modified), missing: new Set(state.missing) };
}

/** 落点此刻在不在盘上：Mod 看 Mod 领域的文件表，其余只知道记录里的那些（不在 missing 里即在）。 */
function onDisk(disk: DiskView, key: string, tracked: boolean): boolean {
  return isModPath(key) ? disk.mods.has(key) : tracked && !disk.missing.has(key);
}

function diskName(disk: DiskView, key: string): string | null {
  const name = disk.mods.get(key);
  return name === undefined ? null : name;
}

// ---------------------------------------------------------------- 计划

type Action = "add" | "replace_pack" | "replace_player" | "remove" | "unlink" | "keep" | "skip" | "drop" | "none";

interface PlanItem {
  key: string;
  action: Action;
  /** keep 是玩家改过的配置保留下来。 */
  softKept: boolean;
  desired: MockSyncFile | null;
  entry: LedgerEntry | null;
  gate: GateRule | null;
  /** mods/ 顶层 jar 此刻在盘上的文件名，不在为 null。 */
  onDiskAs: string | null;
}

interface MockPlan {
  dto: ModpackPlanDto;
  items: PlanItem[];
  /** 计划所依据的整合包记录（老实例为补账得出的）。 */
  ledgerBefore: Ledger;
  backfilled: boolean;
  target: MockSyncVersion;
  from: PackVersionRefDto;
  runtime: Runtime;
}

const NO_CHOICES: PlanChoicesDto = { restore_missing: [], keep_missing: [], adopt_pack: [] };

function lowerSet(paths: readonly string[]): Set<string> {
  return new Set(paths.map((p) => p.toLowerCase()));
}

/** 老实例第一次计划时按当前版本补账：盘上与那一版一致的记为没改过，不同的记为改过，盘上没有的列为缺失。 */
function backfill(disk: DiskView, current: MockSyncVersion, choices: PlanChoicesDto): { ledger: Ledger; report: BackfillDto } {
  const keep = lowerSet(choices.keep_missing);
  const report: BackfillDto = { version: refOf(current), unmodified: 0, modified: [], missing: [] };
  const entries = current.files.map((file) => {
    const key = file.path.toLowerCase();
    if (!onDisk(disk, key, true)) report.missing.push(file.path);
    else if (disk.modified.has(key)) report.modified.push(file.path);
    else report.unmodified += 1;
    return entryOf(file, keep.has(key));
  });
  return { ledger: { origin: "backfill", entries }, report };
}

/** 逐个落点合并整合包新版（D）、整合包记录（L）、盘上（K），口径照后端的三档策略表。 */
function planItems(ledger: Ledger, disk: DiskView, target: MockSyncVersion, choices: PlanChoicesDto): PlanItem[] {
  const desired = new Map(target.files.map((f) => [f.path.toLowerCase(), f]));
  const tracked = new Map(ledger.entries.map((e) => [e.path.toLowerCase(), e]));
  const adopt = lowerSet(choices.adopt_pack);
  const keys = [...new Set([...desired.keys(), ...tracked.keys()])].sort(byCodeUnit);
  return keys.map((key): PlanItem => {
    const dFound = desired.get(key);
    const lFound = tracked.get(key);
    const d = dFound === undefined ? null : dFound;
    const l = lFound === undefined ? null : lFound;
    const path = d !== null ? d.path : (l as LedgerEntry).path;
    const policy = policyOf(path);
    const present = onDisk(disk, key, l !== null);
    const changedOnDisk = present && disk.modified.has(key);
    let action: Action = "none";
    let softKept = false;
    if (d !== null && l === null) {
      if (!present) action = "add";
      else if (policy === "managed") action = "replace_player";
      else {
        action = "keep";
        softKept = policy === "soft";
      }
    } else if (d !== null && l !== null) {
      const packChanged = d.hash !== l.hash;
      if (l.kept_away) action = "keep";
      else if (!present) action = "add";
      else if (!changedOnDisk) action = packChanged && (policy === "managed" || policy === "soft") ? "replace_pack" : "none";
      else if (policy === "managed") action = "replace_player";
      else if (policy === "soft" && packChanged) {
        if (adopt.has(key)) action = "replace_player";
        else {
          action = "keep";
          softKept = true;
        }
      }
    } else if (l !== null) {
      if (!present) action = "drop";
      else if (changedOnDisk || policy === "seed" || policy === "other") action = "unlink";
      else action = "remove";
    }
    let gate: GateRule | null = null;
    if (d !== null && d.provenance !== "platform" && (action === "add" || action === "replace_pack" || action === "replace_player")) {
      gate = pathGate(d.path);
      // 其余路径里的可执行文件不放，不问
      if (policy === "other" && gate === "executable_ext") {
        action = "skip";
        gate = null;
      }
    }
    return { key, action, softKept, desired: d, entry: l, gate, onDiskAs: isModPath(key) ? diskName(disk, key) : null };
  });
}

function writes(item: PlanItem): boolean {
  return item.action === "add" || item.action === "replace_pack" || item.action === "replace_player";
}

function planModOf(file: MockSyncFile | LedgerEntry): PlanModDto {
  return { path: file.path, file_name: baseName(file.path), project_id: file.project_id, title: file.title, provenance: file.provenance };
}

function lineOf(runtime: Runtime, target: MockSyncVersion): PlanLineDto {
  const from: PackLineDto = { minecraft: runtime.minecraft, loader: runtime.loader === null ? null : runtime.loader.kind };
  const to: PackLineDto = { minecraft: target.minecraft, loader: target.loader.kind };
  const loaderFrom = runtime.loader === null ? null : runtime.loader.version;
  let change: PlanLineDto["change"] = "same";
  if (from.minecraft !== to.minecraft || from.loader !== to.loader) change = "line";
  else if (loaderFrom !== target.loader.version) change = "loader_version";
  return { from, to, change, loader_from: loaderFrom, loader_to: target.loader.version };
}

function digestOf(target: MockSyncVersion, change: string, choices: PlanChoicesDto, items: readonly PlanItem[], salt: string): string {
  const sorted = (list: readonly string[]) => [...list].sort(byCodeUnit);
  const material = JSON.stringify([
    target.brief.version_id,
    target.sha512,
    change,
    sorted(choices.restore_missing),
    sorted(choices.keep_missing),
    sorted(choices.adopt_pack),
    items.map((i) => [i.key, i.action, i.onDiskAs]),
    salt,
  ]);
  return mockStableHex(material, 64);
}

/** 算一份计划：不做前置检查、不改状态。salt 不为空时摘要哈希随之改变（plan_changed 故障）。 */
function buildPlan(id: string, state: SyncState, modpack: InstanceModpackDto, target: MockSyncVersion, choices: PlanChoicesDto, salt: string): MockPlan {
  const disk = diskView(id, state);
  const from = requireCurrent(modpack);
  const runtime = runtimeOf(id);
  let ledger = state.ledger;
  let report: BackfillDto | null = null;
  if (ledger === null) {
    const current = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, from.version_id);
    if (faultIs("backfill_unavailable") || current === undefined) {
      throw new IpcError("modpack_sync_backfill_unavailable", `平台上已取不到当初导入的版本 ${from.version_id}，无法就地更新；可以重新导入为新实例`, { version_id: from.version_id });
    }
    const made = backfill(disk, current, choices);
    ledger = made.ledger;
    report = made.report;
  }
  const items = planItems(ledger, disk, target, choices);
  const count = (action: Action) => items.filter((i) => i.action === action).length;
  const modItems = items.filter((i) => isModPath(i.key));
  let added = modItems.filter((i) => i.action === "add").map((i) => planModOf(i.desired as MockSyncFile));
  const updated = modItems.filter((i) => i.action === "replace_pack" || i.action === "replace_player").map((i) => planModOf(i.desired as MockSyncFile));
  let removed = modItems.filter((i) => i.action === "remove" || i.action === "unlink").map((i) => planModOf(i.entry as LedgerEntry));
  // 换了文件名的同一个工程算更新，列新文件
  for (const mod of [...added]) {
    if (mod.project_id === null) continue;
    const old = removed.find((r) => r.project_id === mod.project_id);
    if (old === undefined) continue;
    updated.push(mod);
    added = added.filter((a) => a !== mod);
    removed = removed.filter((r) => r !== old);
  }
  removed = removed.filter((r) => modItems.some((i) => i.action === "remove" && i.entry !== null && i.entry.path === r.path));
  const downgrade = from.published_at !== null && target.brief.date_published < from.published_at;
  const older = downgrade ? updated.filter((m) => m.provenance === "platform") : [];
  // 只算平台上的远程文件；整合包自带的随包本体（pack_bytes）一起下
  const downloadBytes = sumSizes(items.filter((i) => writes(i) && (i.desired as MockSyncFile).provenance === "platform").map((i) => i.desired as MockSyncFile));
  const line = lineOf(runtime, target);
  const reasons: ConfirmReasonDto[] = [];
  for (const item of items) {
    if (item.gate !== null && writes(item)) reasons.push({ key: `content:${item.key}`, kind: "content", path: (item.desired as MockSyncFile).path, rule: item.gate });
  }
  const dropped = count("remove") + count("unlink");
  const tracked = ledger.entries.length;
  if (tracked > 0 && dropped * 2 > tracked) reasons.push({ key: "mass_delete", kind: "mass_delete", removed: dropped, tracked });
  if (downloadBytes > LARGE_DOWNLOAD_BYTES) reasons.push({ key: "large_download", kind: "large_download", bytes: downloadBytes });
  if (line.change === "line") reasons.push({ key: "line_change", kind: "line_change", from: line.from, to: line.to });
  if (downgrade) reasons.push({ key: "downgrade", kind: "downgrade", older_mods: older.map((m) => m.file_name) });
  if (state.modified_versions.includes(target.brief.version_id)) {
    reasons.push({ key: "modified_after_publish", kind: "modified_after_publish", version_id: target.brief.version_id });
  }
  const trackedKeys = new Set(ledger.entries.map((e) => e.path.toLowerCase()));
  const dto: ModpackPlanDto = {
    from,
    target: refOf(target),
    pack_sha512: target.sha512,
    pack_bytes: target.packBytes,
    digest: digestOf(target, line.change, choices, items, salt),
    line,
    download_bytes: downloadBytes,
    backfill: report,
    counts: {
      add: count("add"),
      update: count("replace_pack") + count("replace_player"),
      remove: count("remove"),
      unlink: count("unlink"),
      adopt: 0,
      keep: count("keep"),
      unchanged: count("none"),
    },
    added,
    updated,
    removed,
    older,
    bundled_changed: items.filter((i) => writes(i) && (i.desired as MockSyncFile).provenance !== "platform").map((i) => (i.desired as MockSyncFile).path),
    scripts_changed: items.filter((i) => writes(i) && isScriptPath(i.key)).length,
    player_replaced: items.filter((i) => i.action === "replace_player").map((i) => (i.desired as MockSyncFile).path),
    soft_kept: items.filter((i) => i.action === "keep" && i.softKept).map((i) => (i.desired as MockSyncFile).path),
    not_placed: items.filter((i) => i.action === "skip").map((i) => (i.desired as MockSyncFile).path),
    disabled_kept: modItems.filter((i) => (i.action === "replace_pack" || i.action === "none") && i.onDiskAs !== null && i.onDiskAs.endsWith(DISABLED_SUFFIX)).length,
    disabled_maybe_reenabled: [],
    extra_mods: [...disk.mods.keys()].filter((k) => !trackedKeys.has(k)).length,
    recently_delisted: state.delisted !== null,
    reasons,
  };
  return { dto, items, ledgerBefore: ledger, backfilled: report !== null, target, from, runtime };
}

/** 计划与更新开工时共用的前置检查与计算，次序与后端一致。 */
function checkedPlan(id: string, versionId: string, choices: PlanChoicesDto, salt: string): MockPlan {
  requireReady(id);
  const modpack = modpackOf(id);
  const state = peekState(id, modpack);
  if (state.pending !== null) throw pendingError(id, state.pending);
  const { platform, projectId } = requirePlatform(id);
  if (instanceDto(id).isolated === false) {
    throw new IpcError("modpack_sync_isolation_off", `实例 ${id} 未开启版本隔离，就地更新会改到别的实例共用的文件，已停止`, { id });
  }
  const keyError = keyFaultError();
  if (keyError !== null) throw keyError;
  if (unreachableFor("plan")) throw unreachable();
  if (fault !== null && fault.kind === "file_unavailable") {
    throw new IpcError(PACK_FILE_UNAVAILABLE, `${platform} 上的文件 ${projectId}/${versionId} 已不可用（${fault.state}）`, {
      platform,
      project_id: projectId,
      file_id: versionId,
      state: fault.state,
    });
  }
  const target = findSyncVersionFor(projectId, versionId);
  if (faultIs("version_unavailable") || target === undefined || !fetchable(target, modpack.version_id)) {
    throw new IpcError("modpack_sync_version_unavailable", `平台上取不到版本 ${versionId}`, { version_id: versionId });
  }
  if (faultIs("unverified")) throw new IpcError("modpack_sync_unverified", "未能核对整合包自带文件的内容，这次不更新", { what: "整合包自带文件的内容" });
  return buildPlan(id, state, modpack, target, choices, salt);
}

function pendingError(id: string, pending: PendingApply): IpcError {
  return new IpcError("modpack_sync_pending", `实例 ${id} 上次的整合包操作没有完成，请在实例页的整合包卡上继续完成，或回到中断前的版本`, {
    id,
    to_version: pending.to.version_id,
  });
}

/** 启动前调：有未完成的整合包操作时与后端一样拒绝。 */
export function ensureNoMockModpackPending(id: string): void {
  const state = states.get(keyOf(id));
  if (state !== undefined && state.pending !== null) throw pendingError(id, state.pending);
}

// ---------------------------------------------------------------- 落地

function sum(values: readonly number[]): number {
  return values.reduce((total, v) => total + v, 0);
}

function sumSizes(entries: readonly { size: number }[]): number {
  return sum(entries.map((e) => e.size));
}

function booksOf(state: SyncState): Books {
  return { backups: [...state.backups], player: [...state.player], paused: state.paused };
}

function modKeysOf(ledger: Ledger | null): string[] {
  return ledger === null ? [] : ledger.entries.filter((e) => isModPath(e.path)).map((e) => e.path.toLowerCase());
}

/** 盘上这些落点的文件名（不在盘上的略过）。 */
function namesOnDisk(disk: DiskView, keys: Iterable<string>): string[] {
  const names: string[] = [];
  for (const key of new Set(keys)) {
    const name = diskName(disk, key);
    if (name !== null) names.push(name);
  }
  return names.sort(byCodeUnit);
}

function historyModOf(file: PlanModDto | LedgerEntry): HistoryModDto {
  return { path: file.path, project_id: file.project_id, title: file.title, provenance: file.provenance };
}

/** 一次更新的未完成：两端的整份状态、做完时的备份与暂停、要写的更新记录。 */
function updateJournal(id: string, state: SyncState, plan: MockPlan): PendingApply {
  const now = Date.now();
  const updateId = nextId("update");
  const disk = diskView(id, state);
  const modKeys = plan.items.filter((i) => isModPath(i.key)).map((i) => i.key);
  const before: PackSide = {
    version: plan.from,
    runtime: plan.runtime,
    ledger: plan.ledgerBefore,
    modified: [...state.modified],
    missing: [...state.missing],
    mods: namesOnDisk(disk, modKeys),
  };
  const entries: LedgerEntry[] = [];
  const afterMods: string[] = [];
  const touched = new Set<string>();
  for (const item of plan.items) {
    const d = item.desired;
    const l = item.entry;
    if (writes(item)) {
      entries.push(entryOf(d as MockSyncFile, false));
      touched.add(item.key);
    } else if (item.action === "keep") {
      // 保留下来的配置以新版为基线，盘上照旧与记录不同；保持不要的照旧不在盘上
      if (l !== null) entries.push({ ...l, hash: (d as MockSyncFile).hash, size: (d as MockSyncFile).size });
      else if (item.softKept) entries.push(entryOf(d as MockSyncFile, false));
    } else if ((item.action === "none" || item.action === "skip") && l !== null) {
      entries.push(l);
    } else if (item.action === "remove" || item.action === "unlink" || item.action === "drop") {
      touched.add(item.key);
    }
    if (!isModPath(item.key)) continue;
    if (item.action === "add") afterMods.push(baseName((d as MockSyncFile).path));
    else if (item.action !== "remove" && item.action !== "drop" && item.onDiskAs !== null) afterMods.push(item.onDiskAs);
  }
  const after: PackSide = {
    version: refOf(plan.target),
    runtime: { minecraft: plan.target.minecraft, loader: { ...plan.target.loader } },
    ledger: { origin: plan.ledgerBefore.origin, entries },
    modified: state.modified.filter((k) => !touched.has(k)),
    missing: state.missing.filter((k) => !touched.has(k)),
    mods: afterMods.sort(byCodeUnit),
  };
  const packStash = plan.items.filter((i) => (i.action === "replace_pack" || i.action === "remove") && i.entry !== null).map((i) => i.entry as LedgerEntry);
  const playerStash = plan.items.filter((i) => i.action === "replace_player").map((i) => (i.entry !== null ? i.entry : (i.desired as MockSyncFile)));
  const packBackup: PackBackup = { backup_id: `${updateId}-pack`, version: plan.from, bytes: sumSizes(packStash), created_at: now, side: before };
  // 玩家改过的文件单放一份，没换下玩家的文件就不生成
  const playerBackup: PlayerBackup | null =
    playerStash.length === 0 ? null : { backup_id: `${updateId}-player`, pack_backup_id: packBackup.backup_id, bytes: sumSizes(playerStash), created_at: now };
  const downgrade = plan.dto.reasons.some((r) => r.kind === "downgrade");
  const books: Books = {
    backups: [packBackup, ...state.backups].slice(0, PACK_BACKUPS_KEPT),
    player: playerBackup === null ? [...state.player] : [playerBackup, ...state.player],
    paused: downgrade ? "downgrade" : state.paused,
  };
  const dto = plan.dto;
  const entry: ModpackHistoryEntryDto = {
    id: updateId,
    at: now,
    kind: "update",
    from: plan.from,
    to: dto.target,
    minecraft_from: plan.runtime.minecraft,
    minecraft_to: plan.target.minecraft,
    loader_from: plan.runtime.loader,
    loader_to: { ...plan.target.loader },
    added: dto.added.map(historyModOf),
    updated: dto.updated.map(historyModOf),
    removed: dto.removed.map(historyModOf),
    bundled_changed: [...dto.bundled_changed],
    scripts_changed: dto.scripts_changed,
    player_backed_up: [...dto.player_replaced],
    soft_kept: [...dto.soft_kept],
    not_placed: [...dto.not_placed],
    unlinked: [],
    disabled_maybe_reenabled: [...dto.disabled_maybe_reenabled],
    backup_ids: playerBackup === null ? [packBackup.backup_id] : [packBackup.backup_id, playerBackup.backup_id],
    update_notes: null,
  };
  return { kind: "update", from: plan.from, to: dto.target, created_at: now, before: { side: before, books: booksOf(state) }, after: { side: after, books }, entry, unlinked: [] };
}

function ledgerIndex(ledger: Ledger | null): Map<string, LedgerEntry> {
  return new Map((ledger === null ? [] : ledger.entries).map((e) => [e.path.toLowerCase(), e]));
}

/** from 里换成 to 之后内容会变的落点：to 里没有，或两边内容不同。 */
function differing(from: Map<string, LedgerEntry>, to: Map<string, LedgerEntry>): [string, LedgerEntry][] {
  return [...from.entries()].filter(([key, e]) => {
    const other = to.get(key);
    return other === undefined || other.hash !== e.hash;
  });
}

/** 整合包记录从 present 换成 incoming 时，更新记录里列的变更。 */
function ledgerChanges(
  present: Map<string, LedgerEntry>,
  incoming: Map<string, LedgerEntry>,
): Pick<ModpackHistoryEntryDto, "added" | "updated" | "removed" | "bundled_changed" | "scripts_changed"> {
  const arriving = differing(incoming, present);
  const arrivingMods = arriving.filter(([key]) => isModPath(key));
  return {
    added: arrivingMods.filter(([key]) => !present.has(key)).map(([, e]) => historyModOf(e)),
    updated: arrivingMods.filter(([key]) => present.has(key)).map(([, e]) => historyModOf(e)),
    removed: [...present.entries()].filter(([key]) => isModPath(key) && !incoming.has(key)).map(([, e]) => historyModOf(e)),
    bundled_changed: arriving.filter(([, e]) => e.provenance !== "platform").map(([, e]) => e.path),
    scripts_changed: arriving.filter(([key]) => isScriptPath(key)).length,
  };
}

/**
 * 签名整合包一次更新的未完成：换上服主那一版的整合包记录、游戏版本与加载器，此刻的状态进一份 pack 类备份。浏览器里没有
 * 磁盘，mods/ 里的文件不动。
 */
function signedUpdateJournal(id: string, state: SyncState, current: PackVersionRefDto, target: MockSignedRelease, notes: string | null): PendingApply {
  const now = Date.now();
  const updateId = nextId("update");
  const runtime = runtimeOf(id);
  const ledger = releaseLedger(target);
  const mods = namesOnDisk(diskView(id, state), [...modKeysOf(state.ledger), ...modKeysOf(ledger)]);
  const before: PackSide = { version: current, runtime, ledger: state.ledger, modified: [...state.modified], missing: [...state.missing], mods };
  const after: PackSide = { version: target.version, runtime: releaseRuntime(target), ledger, modified: [...state.modified], missing: [...state.missing], mods };
  const present = ledgerIndex(state.ledger);
  const incoming = ledgerIndex(ledger);
  const stashed = differing(present, incoming).map(([, e]) => e);
  const packBackup: PackBackup = { backup_id: `${updateId}-pack`, version: current, bytes: sumSizes(stashed), created_at: now, side: before };
  // 与结算绑定一致：签名整合包更新之后不再暂停
  const books: Books = { backups: [packBackup, ...state.backups].slice(0, PACK_BACKUPS_KEPT), player: [...state.player], paused: null };
  const entry: ModpackHistoryEntryDto = {
    id: updateId,
    at: now,
    kind: "update",
    from: current,
    to: target.version,
    minecraft_from: runtime.minecraft,
    minecraft_to: target.minecraft,
    loader_from: runtime.loader,
    loader_to: target.loader === null ? null : { ...target.loader },
    ...ledgerChanges(present, incoming),
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: [packBackup.backup_id],
    update_notes: notes,
  };
  return { kind: "update", from: current, to: target.version, created_at: now, before: { side: before, books: booksOf(state) }, after: { side: after, books }, entry, unlinked: [] };
}

/** 回到上一版的未完成：此刻的状态进一份新的 pack 类备份，换上那份备份里的状态。 */
function rollbackJournal(id: string, state: SyncState, backup: PackBackup): PendingApply {
  const now = Date.now();
  const rollbackId = nextId("rollback");
  const disk = diskView(id, state);
  const current = appliedVersion(id, state);
  const runtime = runtimeOf(id);
  const scope = [...modKeysOf(state.ledger), ...modKeysOf(backup.side.ledger), ...backup.side.mods.map((n) => `mods/${ledgerKey(n)}`.toLowerCase())];
  const side: PackSide = { version: current, runtime, ledger: state.ledger, modified: [...state.modified], missing: [...state.missing], mods: namesOnDisk(disk, scope) };
  const present = ledgerIndex(state.ledger);
  const restored = ledgerIndex(backup.side.ledger);
  const stashed = differing(present, restored).map(([, e]) => e);
  const fresh: PackBackup = { backup_id: `${rollbackId}-pack`, version: current, bytes: sumSizes(stashed), created_at: now, side };
  const books: Books = {
    backups: [fresh, ...state.backups.filter((b) => b.backup_id !== backup.backup_id)].slice(0, PACK_BACKUPS_KEPT),
    player: state.player.filter((p) => p.pack_backup_id !== backup.backup_id),
    paused: "rollback",
  };
  const entry: ModpackHistoryEntryDto = {
    id: rollbackId,
    at: now,
    kind: "rollback",
    from: current,
    to: backup.version,
    minecraft_from: runtime.minecraft,
    minecraft_to: backup.side.runtime.minecraft,
    loader_from: runtime.loader,
    loader_to: backup.side.runtime.loader,
    ...ledgerChanges(present, restored),
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: [fresh.backup_id],
    update_notes: null,
  };
  return { kind: "rollback", from: current, to: backup.version, created_at: now, before: { side, books: booksOf(state) }, after: { side: backup.side, books }, entry, unlinked: [] };
}

/**
 * 把实例换成 side 那份状态：整合包记录与版本、mods/ 里相关的文件、整合包记录与盘上的两张表，连同账。签名整合包没有平台
 * 整合包记录，版本记进状态，游戏版本与加载器直接改实例。
 */
function applySide(id: string, state: SyncState, target: { side: PackSide; books: Books }): void {
  const { side, books } = target;
  const loader = side.runtime.loader;
  if (state.signed !== null) {
    state.signed = { ...state.signed, current: side.version };
    setMockInstanceVersion(id, { mc_version: side.runtime.minecraft, loader: loader === null ? null : loader.kind, loader_version: loader === null ? null : loader.version, optifine: null });
  } else {
    const modpack = modpackOf(id);
    setMockInstanceModpack(id, { ...modpack, version_id: side.version.version_id, version: side.version.version_number }, { mcVersion: side.runtime.minecraft, loader: loader === null ? null : { ...loader } });
  }
  const scope = new Set([...modKeysOf(state.ledger), ...modKeysOf(side.ledger), ...side.mods.map((n) => `mods/${ledgerKey(n)}`.toLowerCase())]);
  const files = mockInstance(id).files;
  const wanted = new Set(side.mods);
  const present = new Set(files.map((f) => f.file_name));
  const remove = files.filter((f) => scope.has(`mods/${ledgerKey(f.file_name)}`.toLowerCase()) && !wanted.has(f.file_name)).map((f) => f.file_name);
  const sizes = new Map((side.ledger === null ? [] : side.ledger.entries).map((e) => [e.path.toLowerCase(), e.size]));
  const add = side.mods
    .filter((name) => !present.has(name))
    .map((name) => {
      const size = sizes.get(`mods/${ledgerKey(name)}`.toLowerCase());
      if (size === undefined) throw new Error(`mock 整合包记录里没有 ${name} 的大小`);
      return { file_name: name, size };
    });
  replaceMockPackMods(id, { add, remove, mcVersion: side.runtime.minecraft, loaders: loader === null ? [] : [loader.kind] });
  state.ledger = side.ledger;
  state.modified = [...side.modified];
  state.missing = [...side.missing];
  state.backups = [...books.backups];
  state.player = [...books.player];
  state.paused = books.paused;
}

function record(state: SyncState, entry: ModpackHistoryEntryDto): void {
  state.history = [entry, ...state.history].slice(0, HISTORY_MAX);
}

function outcomeOf(id: string, before: Runtime, side: PackSide, entry: ModpackHistoryEntryDto): ModpackSyncOutcomeDto {
  return {
    instance_id: id,
    version: side.version,
    history_id: entry.id,
    loader_changed: !sameRuntime(before, side.runtime),
    backup_ids: [...entry.backup_ids],
    unlinked: [...entry.unlinked],
  };
}

/** 两次核对都对不上的文件不碰，移出整合包记录。 */
function dropUnlinked(state: SyncState, unlinked: readonly string[]): void {
  if (unlinked.length === 0 || state.ledger === null) return;
  const keys = lowerSet(unlinked);
  state.ledger = { ...state.ledger, entries: state.ledger.entries.filter((e) => !keys.has(e.path.toLowerCase())) };
}

/**
 * 未完成的那次操作照原计划做完；finishing 为真时是玩家点了「继续完成」，记录的种类改为 finish。改用配置不换版本，
 * 与后端一样仍记作 adopt。
 */
function completePending(id: string, state: SyncState, pending: PendingApply, finishing: boolean): ModpackSyncOutcomeDto {
  const before = runtimeOf(id);
  applySide(id, state, pending.after);
  dropUnlinked(state, pending.unlinked);
  const kind = pending.entry.kind === "adopt" ? "adopt" : "finish";
  const entry: ModpackHistoryEntryDto = finishing ? { ...pending.entry, id: nextId("finish"), at: Date.now(), kind, unlinked: [...pending.unlinked] } : pending.entry;
  record(state, entry);
  state.pending = null;
  if (state.signed !== null) {
    const applied = parseMockSignedVersionId(pending.to.version_id);
    if (applied === null) throw new Error(`mock 签名整合包的版本 id ${pending.to.version_id} 不是 signed-<期号>-<序号>`);
    settleMockSignedApply(id, applied.serial, pending.kind);
  }
  return outcomeOf(id, before, pending.after.side, entry);
}

/** 未完成的那次操作撤回：换回中断前的状态，这次的备份一并丢掉。 */
function revertPending(id: string, state: SyncState, pending: PendingApply): ModpackSyncOutcomeDto {
  const before = runtimeOf(id);
  applySide(id, state, pending.before);
  dropUnlinked(state, pending.unlinked);
  const to = pending.before.side;
  const entry: ModpackHistoryEntryDto = {
    id: nextId("revert"),
    at: Date.now(),
    kind: "revert",
    from: pending.to,
    to: to.version,
    minecraft_from: pending.after.side.runtime.minecraft,
    minecraft_to: to.runtime.minecraft,
    loader_from: pending.after.side.runtime.loader,
    loader_to: to.runtime.loader,
    added: [],
    updated: [],
    removed: [],
    bundled_changed: [],
    scripts_changed: 0,
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [...pending.unlinked],
    disabled_maybe_reenabled: [],
    backup_ids: [],
    update_notes: null,
  };
  record(state, entry);
  state.pending = null;
  return outcomeOf(id, before, to, entry);
}

// ---------------------------------------------------------------- 参数

function parseChoices(cmd: string, raw: unknown): PlanChoicesDto {
  if (raw === undefined || raw === null) return { restore_missing: [], keep_missing: [], adopt_pack: [] };
  if (typeof raw !== "object" || Array.isArray(raw)) throw tauriArgError(cmd, "choices", "expected struct PlanChoices");
  const fields = raw as Record<string, unknown>;
  const list = (field: keyof PlanChoicesDto): string[] => {
    const value = fields[field];
    if (value === undefined) return [];
    if (!Array.isArray(value) || value.some((v) => typeof v !== "string")) throw tauriArgError(cmd, "choices", `invalid field \`${field}\``);
    return [...(value as string[])];
  };
  return { restore_missing: list("restore_missing"), keep_missing: list("keep_missing"), adopt_pack: list("adopt_pack") };
}

function invalidArgument(field: "level" | "mode" | "which", value: string, message: string): IpcError {
  return new IpcError("invalid_argument", message, { field, value });
}

// ---------------------------------------------------------------- 命令

/**
 * 签名整合包的状态，与后端同一口径：版本取账本记着的那一版，没有账本时按绑定上已应用的那一版；跟随级别固定为自动，暂停看
 * 绑定；游戏版本与加载器只在有账本时才给。
 */
function signedSyncStatus(id: string, binding: SignedStatusDto): ModpackSyncStatusDto {
  const known = states.get(keyOf(id));
  const state = known === undefined ? freshState({ platform: null }) : known;
  const book = state.signed;
  const runtime = state.ledger === null ? null : runtimeOf(id);
  const applied = binding.applied_serial === null ? null : { version_id: mockSignedVersionId(binding.epoch, binding.applied_serial), version_number: null, name: null, published_at: null };
  return {
    ...localStatus(id, state),
    platform: null,
    project_id: null,
    current: book === null ? applied : book.current,
    minecraft: runtime === null ? null : runtime.minecraft,
    loader: runtime === null ? null : runtime.loader,
    pack_sha512_known: false,
    level: "auto",
    delay_24h: false,
    paused: binding.paused ? "rollback" : null,
    delisted: null,
    modified_versions: [],
  };
}

/** 两种整合包共用的本机部分：账本来历、未完成的操作、备份与回滚目标、来自整合包的 Mod。 */
function localStatus(id: string, state: SyncState): Pick<ModpackSyncStatusDto, "ledger" | "pending" | "backups" | "rollback_target" | "managed_mods"> {
  const disk = diskView(id, state);
  const target = rollbackTarget(state);
  const managed: ManagedModDto[] =
    state.pending !== null || state.ledger === null
      ? []
      : state.ledger.entries
          .filter((e) => isModPath(e.path) && !e.kept_away && disk.mods.has(e.path.toLowerCase()))
          .map((e) => {
            const key = e.path.toLowerCase();
            return { path: e.path, file_name: baseName(e.path), disabled: (diskName(disk, key) as string).endsWith(DISABLED_SUFFIX), modified: disk.modified.has(key), project_id: e.project_id };
          });
  return {
    ledger: state.ledger === null ? null : state.ledger.origin,
    pending: state.pending === null ? null : { kind: state.pending.kind, from: state.pending.from, to: state.pending.to, created_at: state.pending.created_at },
    backups: usageOf(state),
    rollback_target: target === null ? null : { backup_id: target.backup_id, version: target.version },
    managed_mods: managed,
  };
}

function syncStatus(args: MockArgs): ModpackSyncStatusDto {
  const id = argReader("modpack_sync_status", args).string("id");
  requireReady(id);
  const binding = signedBindingOf(id);
  if (binding !== null) return signedSyncStatus(id, binding);
  const modpack = modpackOf(id);
  const state = peekState(id, modpack);
  const runtime = runtimeOf(id);
  return {
    ...localStatus(id, state),
    platform: modpack.platform,
    project_id: modpack.project_id,
    current: currentRef(modpack),
    minecraft: runtime.minecraft,
    loader: runtime.loader,
    pack_sha512_known: state.ledger !== null && state.ledger.origin === "import",
    level: state.level,
    delay_24h: state.delay_24h ?? false,
    paused: state.paused,
    delisted: state.delisted,
    modified_versions: [...state.modified_versions],
  };
}

function usageOf(state: SyncState): ModpackBackupUsageDto {
  const pack = state.backups.map((b) => ({ backup_id: b.backup_id, version: b.version, bytes: b.bytes, created_at: b.created_at }));
  const playerBytes = sum(state.player.map((p) => p.bytes));
  return { pack, player_bytes: playerBytes, total_bytes: sum(pack.map((p) => p.bytes)) + playerBytes };
}

function listVersions(args: MockArgs): ModpackVersionDto[] {
  const id = argReader("list_modpack_versions", args).string("id");
  requireReady(id);
  const { modpack, projectId, versionId } = requirePlatform(id);
  const keyError = keyFaultError();
  if (keyError !== null) throw keyError;
  if (unreachableFor("versions")) throw unreachable();
  const versions = projectVersions(projectId);
  const state = peekState(id, modpack);
  const runtime = runtimeOf(id);
  const current = versions.find((v) => v.brief.version_id === versionId);
  return versions
    .filter((v) => listed(v, versionId, state))
    .sort((a, b) => byCodeUnit(b.brief.date_published, a.brief.date_published))
    .map((v) => ({
      version: v.brief,
      same_line: onLine(runtime, v.brief),
      current: v.brief.version_id === versionId,
      newer: current !== undefined && v.brief.date_published > current.brief.date_published,
      modified_after_publish: state.modified_versions.includes(v.brief.version_id),
    }));
}

function planModpackUpdate(args: MockArgs): Promise<ModpackPlanDto> {
  const read = argReader("plan_modpack_update", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const versionId = read.string("versionId");
  const choices = parseChoices("plan_modpack_update", args.choices);
  // 与后端一样以 modifying 占住实例（与运行中的游戏兼容），登记任务只为能取消
  const hold = acquireMockInstance(id, "modifying");
  return runMockTask(taskId, async () => {
    await idleStep(taskId);
    return checkedPlan(id, versionId, choices, "").dto;
  }).finally(() => hold.release());
}

/** 实例此刻的继承链，加上要换上的那一版的原版（与导入一样只占原版那一层）。 */
function basesFor(id: string, minecraft: readonly string[]): string[] {
  return [...mockInheritanceChain(id), ...minecraft];
}

/**
 * 更新的步骤表，与后端同一口径：没换游戏版本与加载器时只下整合包文件（modpack_sync_fetch）；换了的，整合包文件与游戏本体、
 * 加载器合成一批同时下（downloads），Forge、NeoForge 下完再排队、跑处理器。
 */
function updateSteps(runtimeChanged: boolean, loader: PackLoader | null): InstallPhase[] {
  if (!runtimeChanged) return ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"];
  return ["modpack_sync_plan", "downloads", ...loaderTail(loader), "modpack_sync_apply"];
}

/** 步骤表里拿文件的那一步，紧跟在算计划之后。 */
function fetchStepOf(steps: readonly InstallPhase[]): "modpack_sync_fetch" | "downloads" {
  const key = steps[1];
  if (key !== "modpack_sync_fetch" && key !== "downloads") throw new Error(`更新的步骤表 ${steps.join()} 第二步不是拿文件`);
  return key;
}

/** 走拿文件那一步：只有整合包文件时单独一批；换了游戏版本或加载器时与游戏本体、加载器合成一批，下完再走加载器余下的几步。 */
async function fetchFiles(taskId: string, steps: readonly InstallPhase[], loader: PackLoader | null, files: { files: number; bytes: number }): Promise<void> {
  if (fetchStepOf(steps) === "modpack_sync_fetch") {
    await fakeBatch(taskId, files);
    return;
  }
  // 更新这条命令里这是头一批下载
  await fakeGroupedBatch(taskId, 0, files, runtimeFiles(loader));
  for (const key of loaderTail(loader)) await walkIdle(taskId, steps, key);
}

function updateModpack(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("update_modpack", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const versionId = read.string("versionId");
  const planDigest = read.string("planDigest");
  const confirmed = read.strings("confirmed");
  const choices = parseChoices("update_modpack", args.choices);
  ensureMockGameDir(args, "update_modpack");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const binding = signedBindingOf(id);
    if (binding !== null) {
      const target = signedTarget(id, binding, versionId);
      hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, [target.minecraft]));
      return updateSigned(taskId, id, binding, target, planDigest);
    }
    const modpack = modpackOf(id);
    const target = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, versionId);
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, target === undefined ? [] : [target.minecraft]));
    const prelude: InstallPhase[] = ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"];
    phase(taskId, prelude, "modpack_sync_plan");
    failAt("modpack_sync_plan");
    await idleStep(taskId);
    // 开工时照计划命令重算一次：哈希不同或有没确认的理由就不更新，交回新的哈希让界面重新取计划
    const plan = checkedPlan(id, versionId, choices, takePlanChanged() ? "changed" : "");
    const unconfirmed = plan.dto.reasons.map((r) => r.key).filter((key) => !confirmed.includes(key));
    if (plan.dto.digest !== planDigest || unconfirmed.length > 0) {
      throw new IpcError("modpack_sync_plan_changed", "要更新的内容与确认时不同，请重新查看后再确认", { digest: plan.dto.digest, unconfirmed });
    }
    const state = ensureState(id, modpack);
    // 补账得出的记录在开工时先存下，与后端一致
    if (plan.backfilled) state.ledger = plan.ledgerBefore;
    const needed = plan.dto.pack_bytes + plan.dto.download_bytes;
    if (faultIs("disk_space")) {
      const available = Math.floor(needed / 4);
      throw new IpcError("modpack_sync_disk_space", `磁盘空间不足：需要 ${needed} 字节，可用 ${available} 字节`, { needed, available });
    }
    const steps = updateSteps(plan.dto.line.change !== "same", plan.target.loader);
    const fetch = fetchStepOf(steps);
    phase(taskId, steps, fetch);
    failAt(fetch);
    if (faultIs("distribution_blocked")) {
      throw new IpcError(DISTRIBUTION_BLOCKED, `有 ${MOCK_UPDATE_BLOCKED_FILES.length} 个文件需要到 CurseForge 网页手动下载`, {
        files: MOCK_UPDATE_BLOCKED_FILES.map((file) => ({ ...file })),
      });
    }
    const downloads = plan.items.filter((i) => writes(i) && (i.desired as MockSyncFile).provenance === "platform").length;
    await fetchFiles(taskId, steps, plan.target.loader, { files: downloads + 1, bytes: needed });
    phase(taskId, steps, "modpack_sync_apply");
    // 从这里起应用日志已经写下：不再理会取消，中途出错留下未完成
    const pending = updateJournal(id, state, plan);
    state.pending = pending;
    failAt("modpack_sync_apply");
    if (faultIs("interrupt")) throw new IpcError("io", `文件 IO 失败: ${id}/mods`, { causes: ["进程在替换文件时被结束"] });
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    return completePending(id, state, pending, false);
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

/** 签名整合包更新的目标：只能是绑定上见过的那一版，没有见过的（没经假后端订阅）或不是它报 version_unavailable，与后端一致。 */
function signedTarget(id: string, binding: SignedStatusDto, versionId: string): MockSignedRelease {
  const known = states.get(keyOf(id));
  const book = known === undefined ? null : known.signed;
  const seenId = binding.seen_serial === null ? null : mockSignedVersionId(binding.epoch, binding.seen_serial);
  if (book === null || versionId !== seenId || book.seen.version.version_id !== versionId) {
    throw new IpcError("modpack_sync_version_unavailable", `平台上取不到版本 ${versionId}`, { version_id: versionId });
  }
  return book.seen;
}

/**
 * 签名整合包的更新：步骤与平台整合包相同，不算计划，摘要哈希对不上启动前检查交出的那份即报 plan_changed。换了游戏版本或
 * 加载器版本时游戏本体与加载器的文件同整合包文件一起下；更新说明只在目标比已应用的那一版新时才有，与后端一致。
 */
async function updateSigned(taskId: string, id: string, binding: SignedStatusDto, target: MockSignedRelease, planDigest: string): Promise<ModpackSyncOutcomeDto> {
  const prelude: InstallPhase[] = ["modpack_sync_plan", "modpack_sync_fetch", "modpack_sync_apply"];
  phase(taskId, prelude, "modpack_sync_plan");
  failAt("modpack_sync_plan");
  await idleStep(taskId);
  const state = ensurePackState(id);
  if (state.pending !== null) throw pendingError(id, state.pending);
  if (instanceDto(id).isolated === false) {
    throw new IpcError("modpack_sync_isolation_off", `实例 ${id} 未开启版本隔离，就地更新会改到别的实例共用的文件，已停止`, { id });
  }
  const parsed = parseMockSignedVersionId(target.version.version_id);
  if (parsed === null) throw new Error(`mock 签名整合包的版本 id ${target.version.version_id} 不是 signed-<期号>-<序号>`);
  const digest = mockSignedPlanDigest(parsed.serial);
  if (planDigest !== digest) throw new IpcError("modpack_sync_plan_changed", "要更新的内容与确认时不同，请重新查看后再确认", { digest, unconfirmed: [] });
  const current = appliedVersion(id, state);
  const runtime = releaseRuntime(target);
  const steps = updateSteps(!sameRuntime(runtimeOf(id), runtime), runtime.loader);
  const fetch = fetchStepOf(steps);
  phase(taskId, steps, fetch);
  failAt(fetch);
  const fetched = differing(ledgerIndex(releaseLedger(target)), ledgerIndex(state.ledger)).map(([, e]) => e);
  await fetchFiles(taskId, steps, runtime.loader, { files: fetched.length + 1, bytes: sumSizes(fetched) });
  phase(taskId, steps, "modpack_sync_apply");
  // 从这里起应用日志已经写下：不再理会取消，中途出错留下未完成
  const newer = binding.applied_serial === null || parsed.serial > binding.applied_serial;
  const pending = signedUpdateJournal(id, state, current, target, newer ? target.notes : null);
  state.pending = pending;
  failAt("modpack_sync_apply");
  if (faultIs("interrupt")) throw new IpcError("io", `文件 IO 失败: ${id}/mods`, { causes: ["进程在替换文件时被结束"] });
  for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
  return completePending(id, state, pending, false);
}

function parseAllowUnlisted(raw: unknown): boolean {
  if (raw === undefined || raw === null) return false;
  if (typeof raw !== "boolean") throw tauriArgError("rollback_modpack", "allowUnlisted", "expected a boolean");
  return raw;
}

function ensureSignerNotRevoked(id: string): void {
  if (mockSignedStatus(id)?.state === "signer_revoked") {
    throw new IpcError(PACK_REVOKED, `实例 ${id} 关联的整合包签名密钥已被吊销`, { id, scope: "signer" });
  }
}

function rollbackModpack(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("rollback_modpack", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const backupId = read.string("backupId");
  const allowUnlisted = parseAllowUnlisted(args.allowUnlisted);
  ensureMockGameDir(args, "rollback_modpack");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const modpack = mockInstanceModpack(id);
    const state = ensurePackState(id);
    const backup = rollbackTarget(state);
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, backup === null ? [] : [backup.side.runtime.minecraft]));
    if (state.pending !== null) throw pendingError(id, state.pending);
    if (backup === null || backup.backup_id !== backupId) throw new IpcError("modpack_sync_no_backup", "没有可以回到的上一版");
    ensureSignerNotRevoked(id);
    // 勾了「仍然回到此版本」就不再向平台核对，离线也能回去；签名整合包没有平台可核对，与后端一样不核对
    if (modpack !== null && !allowUnlisted) {
      if (unreachableFor("versions")) throw unreachable();
      const versionId = backup.version.version_id;
      const found = modpack.project_id === null ? undefined : findSyncVersionFor(modpack.project_id, versionId);
      if (found === undefined || !listed(found, modpack.version_id, state)) {
        throw new IpcError("modpack_sync_rollback_unlisted", "上一版已不在平台的版本列表中，回到这一版之前需要确认", { version_id: versionId });
      }
    }
    await paceTick(taskId);
    const steps: InstallPhase[] = ["modpack_sync_restore"];
    phase(taskId, steps, "modpack_sync_restore");
    const pending = rollbackJournal(id, state, backup);
    state.pending = pending;
    failAt("modpack_sync_restore");
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    return completePending(id, state, pending, false);
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

function finishModpackUpdate(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("finish_modpack_update", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const mode = read.string("mode");
  if (mode !== "complete" && mode !== "revert") throw invalidArgument("mode", mode, `无法识别的处理方式 ${mode}`);
  ensureMockGameDir(args, "finish_modpack_update");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const state = ensurePackState(id);
    const pending = state.pending;
    const ends = pending === null ? [] : [pending.before.side.runtime.minecraft, pending.after.side.runtime.minecraft];
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, ends));
    if (pending === null) throw new IpcError("modpack_sync_nothing_pending", `实例 ${id} 没有未完成的更新`, { id });
    if (mode === "complete") ensureSignerNotRevoked(id);
    // 日志从一开始就在：全程不看取消
    const steps: InstallPhase[] = ["modpack_sync_resume"];
    phase(taskId, steps, "modpack_sync_resume");
    failAt("modpack_sync_resume");
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    return mode === "complete" ? completePending(id, state, pending, true) : revertPending(id, state, pending);
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

/**
 * 此刻可以改用整合包版本的配置：曾在某次更新里保留下来、仍在整合包记录里（不是保持不要）、盘上仍是玩家改过的 soft 落点。
 * 假后端的记录在保留时已记成新版，「盘上与整合包当前那份不同」就是还在 modified 里。
 */
function adoptableOf(state: SyncState): string[] {
  if (state.pending !== null || state.ledger === null) return [];
  const kept = lowerSet(state.history.flatMap((e) => e.soft_kept));
  const modified = lowerSet(state.modified);
  const missing = lowerSet(state.missing);
  return state.ledger.entries
    .filter((e) => {
      const key = e.path.toLowerCase();
      return !e.kept_away && policyOf(e.path) === "soft" && kept.has(key) && modified.has(key) && !missing.has(key);
    })
    .map((e) => e.path)
    .sort(byCodeUnit);
}

function adoptableFiles(args: MockArgs): string[] {
  const id = argReader("modpack_adoptable_files", args).string("id");
  requireReady(id);
  const state = states.get(keyOf(id));
  return state === undefined ? [] : adoptableOf(state);
}

function adoptModpackFiles(args: MockArgs): Promise<ModpackSyncOutcomeDto> {
  const read = argReader("adopt_modpack_files", args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const paths = read.strings("paths");
  if (paths.length === 0) throw new IpcError("invalid_argument", "paths 不能为空");
  ensureMockGameDir(args, "adopt_modpack_files");
  let hold: MockChainHold | null = null;
  return runMockTask(taskId, async () => {
    requireReady(id);
    const state = ensurePackState(id);
    hold = acquireMockInstanceWithBases(id, "installing", basesFor(id, []));
    if (state.pending !== null) throw pendingError(id, state.pending);
    const keys = lowerSet(paths);
    const offered = lowerSet(adoptableOf(state));
    if ([...keys].some((key) => !offered.has(key))) {
      throw new IpcError("modpack_sync_adopt_unavailable", "无法取得所选配置在整合包当前版本中的内容，请重新打开更新记录后再选择，或先更新整合包");
    }
    const ledger = state.ledger;
    if (ledger === null) throw new Error("可改用的配置不为空时整合包记录一定在");
    const current = appliedVersion(id, state);
    const entries = ledger.entries.filter((e) => keys.has(e.path.toLowerCase()));
    const bytes = sumSizes(entries);
    const steps: InstallPhase[] = ["modpack_sync_adopt", "modpack_sync_apply"];
    phase(taskId, steps, "modpack_sync_adopt");
    await fakeBatch(taskId, { files: entries.length, bytes });
    phase(taskId, steps, "modpack_sync_apply");
    for (let tick = 0; tick < APPLY_TICKS; tick++) await paceWait();
    // 盘上换成整合包那份；玩家那份进玩家备份，挂在此刻的回滚目标上，回到上一版时随它一起放回
    state.modified = state.modified.filter((key) => !keys.has(key));
    const now = Date.now();
    const backupId = nextId("adopt-player");
    const target = rollbackTarget(state);
    if (target !== null) state.player = [{ backup_id: backupId, pack_backup_id: target.backup_id, bytes, created_at: now }, ...state.player];
    const runtime = runtimeOf(id);
    const entry: ModpackHistoryEntryDto = {
      id: nextId("adopt"),
      at: now,
      kind: "adopt",
      from: current,
      to: current,
      minecraft_from: runtime.minecraft,
      minecraft_to: runtime.minecraft,
      loader_from: runtime.loader,
      loader_to: runtime.loader,
      added: [],
      updated: [],
      removed: [],
      bundled_changed: [],
      scripts_changed: 0,
      player_backed_up: entries.map((e) => e.path),
      soft_kept: [],
      not_placed: [],
      unlinked: [],
      disabled_maybe_reenabled: [],
      backup_ids: target === null ? [] : [backupId],
      update_notes: null,
    };
    record(state, entry);
    return { instance_id: id, version: current, history_id: entry.id, loader_changed: false, backup_ids: [...entry.backup_ids], unlinked: [] };
  }).finally(() => {
    if (hold !== null) hold.release();
  });
}

function updateHistory(args: MockArgs): ModpackHistoryEntryDto[] {
  const id = argReader("modpack_update_history", args).string("id");
  requireMockInstanceId(id);
  const state = states.get(keyOf(id));
  return state === undefined ? [] : state.history;
}

const BACKUP_CLEARS = ["pack", "player", "all"] as const;

function clearBackups(args: MockArgs): ModpackBackupUsageDto {
  const read = argReader("clear_modpack_backups", args);
  const id = read.string("id");
  const which = read.string("which");
  if (!(BACKUP_CLEARS as readonly string[]).includes(which)) throw invalidArgument("which", which, `无法识别的备份类别 ${which}`);
  return withMockInstance(id, "modifying", () => {
    requireReady(id);
    const state = ensurePackState(id);
    // 应用日志的移出位置就在备份区里，清掉就撤不回去了
    if (state.pending !== null) throw pendingError(id, state.pending);
    if (which !== "player") state.backups = [];
    if (which !== "pack") state.player = [];
    return usageOf(state);
  });
}

function setFollowLevel(args: MockArgs): null {
  const read = argReader("set_modpack_follow_level", args);
  const id = read.string("id");
  const level = read.string("level");
  if (level !== "none" && level !== "prompt") throw invalidArgument("level", level, `跟随级别不能设为 ${level}`);
  return withMockInstance(id, "modifying", () => {
    requireReady(id);
    const modpack = modpackOf(id);
    // 本地文件导入的没有平台可查，只能不跟随
    if (modpack.platform === null && level !== "none") throw invalidArgument("level", level, `跟随级别不能设为 ${level}`);
    const state = ensureState(id, modpack);
    state.level = level;
    // 与真后端一致：「提示」级别下暂停不起作用，选「提示」即恢复跟随；「不跟随」保留暂停
    if (level === "prompt") state.paused = null;
    return null;
  });
}

/** 模拟后端没有平台可问：本地文件导入的实例一律按平台上没有处理，什么都不写。 */
function identifyOrigin(args: MockArgs): boolean {
  const read = argReader("identify_modpack_origin", args);
  requireReady(read.string("id"));
  return false;
}

export const handlers: MockHandlers = {
  modpack_sync_status: syncStatus,
  list_modpack_versions: listVersions,
  plan_modpack_update: planModpackUpdate,
  update_modpack: updateModpack,
  rollback_modpack: rollbackModpack,
  finish_modpack_update: finishModpackUpdate,
  modpack_update_history: updateHistory,
  modpack_adoptable_files: adoptableFiles,
  adopt_modpack_files: adoptModpackFiles,
  clear_modpack_backups: clearBackups,
  set_modpack_follow_level: setFollowLevel,
  identify_modpack_origin: identifyOrigin,
};

// ---------------------------------------------------------------- 测试与开发用的造数据入口

export interface MockModpackSeed {
  level?: FollowLevel;
  delay24h?: boolean;
  paused?: PauseReason | null;
  delisted?: DelistSignalDto | null;
  modifiedVersions?: string[];
  /** null：丢掉整合包记录，当作升级前导入、还没补账的老实例。 */
  ledger?: null;
  /** 玩家在盘上改过的落点。 */
  modified?: string[];
  /** 盘上已经没有的落点；mods/ 下的 jar 同时从 Mod 领域的文件表里删掉。 */
  missing?: string[];
  /** 一次停在替换文件那一步的更新：目标版本 id，以及继续完成或回到中断前时对不上的文件。 */
  pending?: { to: string; unlinked?: string[] };
}

/** 直接改一个实例的就地更新状态（包括构造中断在替换阶段的未完成状态）。实例要已经装好、带整合包记录。 */
export function seedMockModpackState(id: string, seed: MockModpackSeed): void {
  requireReady(id);
  const state = ensurePackState(id);
  if (seed.level !== undefined) state.level = seed.level;
  if (seed.delay24h !== undefined) state.delay_24h = seed.delay24h;
  if (seed.paused !== undefined) state.paused = seed.paused;
  if (seed.delisted !== undefined) state.delisted = seed.delisted;
  if (seed.modifiedVersions !== undefined) state.modified_versions = [...seed.modifiedVersions];
  if (seed.ledger === null) state.ledger = null;
  if (seed.modified !== undefined) state.modified = [...new Set([...state.modified, ...seed.modified.map((p) => p.toLowerCase())])];
  if (seed.missing !== undefined) {
    const disk = diskView(id, state);
    const gone = seed.missing.filter((p) => isModPath(p)).map((p) => {
      const name = diskName(disk, p.toLowerCase());
      if (name === null) throw new Error(`mock 实例 ${id} 的 mods 里本来就没有 ${p}`);
      return name;
    });
    if (gone.length > 0) {
      const runtime = runtimeOf(id);
      replaceMockPackMods(id, { add: [], remove: gone, mcVersion: runtime.minecraft, loaders: runtime.loader === null ? [] : [runtime.loader.kind] });
    }
    const others = seed.missing.filter((p) => !isModPath(p)).map((p) => p.toLowerCase());
    state.missing = [...new Set([...state.missing, ...others])];
  }
  if (seed.pending !== undefined) {
    if (state.pending !== null) throw new Error(`mock 实例 ${id} 已有未完成的整合包操作`);
    const { modpack, projectId } = requirePlatform(id);
    const target = findSyncVersionFor(projectId, seed.pending.to);
    if (target === undefined) throw new Error(`夹具里没有版本 ${seed.pending.to}`);
    const plan = buildPlan(id, state, modpack, target, NO_CHOICES, "");
    if (plan.backfilled) state.ledger = plan.ledgerBefore;
    const pending = updateJournal(id, state, plan);
    state.pending = { ...pending, unlinked: seed.pending.unlinked === undefined ? [] : [...seed.pending.unlinked] };
  }
}

/**
 * 订阅自托管签名整合包之后种下就地更新的状态：账本记着订阅的这一版，它也是绑定上见过的那一版；上一版换下的文件留在一份
 * pack 类备份里，「回到上一版」才有目标。同名实例留下的旧状态一并丢掉。
 */
export function seedMockSignedSync(id: string, seed: { current: MockSignedRelease; previous: MockSignedRelease; backupId: string; backedUpAt: number }): void {
  requireReady(id);
  const { current, previous } = seed;
  const state = freshState({ platform: null });
  const previousLedger = releaseLedger(previous);
  state.ledger = releaseLedger(current);
  const side: PackSide = { version: previous.version, runtime: releaseRuntime(previous), ledger: previousLedger, modified: [], missing: [], mods: [] };
  const replaced = differing(ledgerIndex(previousLedger), ledgerIndex(state.ledger)).map(([, e]) => e);
  state.backups = [{ backup_id: seed.backupId, version: previous.version, bytes: sumSizes(replaced), created_at: seed.backedUpAt, side }];
  state.signed = { current: current.version, seen: current };
  recordMockSignedNotes(id, current.notes);
  states.set(keyOf(id), state);
}

/** 给实例种几条更新记录（新的在前），排在已有的记录前面。自托管签名整合包订阅之前的更新记录只能这样来。 */
export function seedMockModpackHistory(id: string, entries: readonly ModpackHistoryEntryDto[]): void {
  requireMockInstanceId(id);
  const known = states.get(keyOf(id));
  const modpack = mockInstanceModpack(id);
  const state = known === undefined ? freshState({ platform: modpack === null ? null : modpack.platform }) : known;
  state.history = [...structuredClone(entries), ...state.history].slice(0, HISTORY_MAX);
  states.set(keyOf(id), state);
}

/** 同步来自 pack-gate 假后端的自动跟随与 24 小时延迟设置。 */
export function syncMockAutoFollowState(id: string, patch: { level?: FollowLevel; delay24h?: boolean; clearPause?: boolean }): void {
  const modpack = mockInstanceModpack(id);
  if (modpack === null) return;
  const state = ensureState(id, modpack);
  if (patch.level !== undefined) state.level = patch.level;
  if (patch.delay24h !== undefined) state.delay_24h = patch.delay24h;
  if (patch.clearPause) state.paused = null;
}

// ---------------------------------------------------------------- 随实例走

/** 实例改名：状态挪到新名字下（大小写不同的同一个名字不用挪）。 */
export function renameMockModpackSync(from: string, to: string): void {
  const known = states.get(keyOf(from));
  if (known === undefined) return;
  states.delete(keyOf(from));
  states.set(keyOf(to), known);
}

/** 实例删除或移到别的游戏目录：状态随实例目录一起离开。 */
export function forgetMockModpackSync(id: string): void {
  states.delete(keyOf(id));
}

export function reset(): void {
  states = new Map();
  sequence = 0;
  fault = null;
}

// 故障是看界面用的开关，不存。
export const persist: MockPersist = {
  version: 2,
  snapshot: () => [...states.entries()],
  restore: (data) => {
    states = new Map(data as [string, SyncState][]);
  },
};
