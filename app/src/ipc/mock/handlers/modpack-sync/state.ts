import type { Platform } from "../../../../domain/types";
import { IpcError } from "../../../errors";
import type { InstanceDto, InstanceModpackDto } from "../../../instances";
import type { PackLoader, PackLoaderKind } from "../../../modpack";
import type { DelistSignalDto, FollowLevel, ModpackHistoryEntryDto, PackVersionRefDto, PauseReason } from "../../../modpack-sync";
import type { SignedStatusDto } from "../../../pack-signed";
import type { MockSyncFile } from "../../modpack-sync-fixtures";
import type { MockPersist } from "../../types";
import { handlers as instanceHandlers, mockInstanceFacts, mockInstanceModpack, requireMockInstanceId } from "../instances";
import { mockSignedStatus } from "../pack-signed-card";

export const HISTORY_MAX = 50;

// 换了游戏版本或加载器的更新以 downloads 顶替 modpack_sync_fetch，同一个故障点
const SYNC_STEPS = ["modpack_sync_plan", "modpack_sync_fetch", "downloads", "modpack_sync_apply", "modpack_sync_restore", "modpack_sync_resume"] as const;
type SyncStep = (typeof SYNC_STEPS)[number];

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

export let fault: MockModpackFault | null = null;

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

export function unreachableFor(command: "check" | "versions" | "plan"): boolean {
  return fault !== null && fault.kind === "unreachable" && fault.command === command;
}

export function faultIs(kind: MockModpackFault["kind"]): boolean {
  return fault !== null && fault.kind === kind;
}

/** 当前故障是在这一步失败时抛出给定的错误。 */
export function failAt(step: SyncStep): void {
  if (fault !== null && fault.kind === "fail_step" && fault.step === step) throw new IpcError(fault.code, fault.message);
}

export function takePlanChanged(): boolean {
  if (!faultIs("plan_changed")) return false;
  fault = null;
  return true;
}

// ---------------------------------------------------------------- 状态

type LedgerOrigin = "import" | "backfill";

export interface LedgerEntry {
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

export interface Ledger {
  origin: LedgerOrigin;
  entries: LedgerEntry[];
}

export interface Runtime {
  minecraft: string;
  loader: PackLoader | null;
}

/** 一份能整份换上的整合包状态：pack 类备份与未完成的两端都存它。 */
export interface PackSide {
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

export interface PackBackup {
  backup_id: string;
  /** 回到这份备份就是回到这个版本。 */
  version: PackVersionRefDto;
  bytes: number;
  created_at: number;
  side: PackSide;
}

/** 玩家改过、更新时换下来的文件；随那次更新的 pack 类备份一起被回滚放回。 */
export interface PlayerBackup {
  backup_id: string;
  pack_backup_id: string;
  bytes: number;
  created_at: number;
}

/** 落地时与文件一起换的账：备份与暂停。 */
export interface Books {
  backups: PackBackup[];
  player: PlayerBackup[];
  paused: PauseReason | null;
}

export interface PendingApply {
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

export interface SyncState {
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

export let states = new Map<string, SyncState>();
/** 同一毫秒里的几次操作 id 也不重。 */
let sequence = 0;

export function keyOf(id: string): string {
  return id.toLowerCase();
}

export function freshState(modpack: Pick<InstanceModpackDto, "platform">): SyncState {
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
export function peekState(id: string, modpack: InstanceModpackDto): SyncState {
  const known = states.get(keyOf(id));
  return known === undefined ? freshState(modpack) : known;
}

/** 要改状态时用：没有就建一份记下。 */
export function ensureState(id: string, modpack: Pick<InstanceModpackDto, "platform">): SyncState {
  const known = states.get(keyOf(id));
  if (known !== undefined) return known;
  const fresh = freshState(modpack);
  states.set(keyOf(id), fresh);
  return fresh;
}

export function nextId(prefix: string): string {
  sequence += 1;
  return `${prefix}-${Date.now()}-${sequence}`;
}

// ---------------------------------------------------------------- 实例与平台

export function requireReady(id: string): void {
  requireMockInstanceId(id);
  if (mockInstanceFacts(id) === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
}

export function instanceDto(id: string): InstanceDto {
  const found = (instanceHandlers.list_instances({}) as InstanceDto[]).find((i) => i.id === id);
  if (found === undefined) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  return found;
}

const PACK_LOADER_KINDS: readonly PackLoaderKind[] = ["fabric", "quilt", "forge", "neoforge"];

export function runtimeOf(id: string): Runtime {
  const dto = instanceDto(id);
  if (dto.mc_version === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  const loader = dto.loaders.find((l) => (PACK_LOADER_KINDS as readonly string[]).includes(l.kind));
  return {
    minecraft: dto.mc_version,
    loader: loader === undefined || loader.version === null ? null : { kind: loader.kind as PackLoaderKind, version: loader.version },
  };
}

export function sameRuntime(a: Runtime, b: Runtime): boolean {
  return a.minecraft === b.minecraft && JSON.stringify(a.loader) === JSON.stringify(b.loader);
}

function notPlatform(id: string): IpcError {
  return new IpcError("modpack_sync_not_platform", `实例 ${id} 不是从平台整合包导入的，无法就地更新`, { id });
}

export function modpackOf(id: string): InstanceModpackDto {
  const modpack = mockInstanceModpack(id);
  if (modpack === null) throw notPlatform(id);
  return modpack;
}

/** 签名整合包实例的绑定；有平台整合包记录的实例与没订阅签名整合包的为 null。 */
export function signedBindingOf(id: string): SignedStatusDto | null {
  return mockInstanceModpack(id) === null ? mockSignedStatus(id) : null;
}

/** 要改状态时用：平台整合包与签名整合包的实例没有就建一份记下，两样都不是报 not_platform。 */
export function ensurePackState(id: string): SyncState {
  const modpack = mockInstanceModpack(id);
  if (modpack !== null) return ensureState(id, modpack);
  if (mockSignedStatus(id) === null) throw notPlatform(id);
  return ensureState(id, { platform: null });
}

/** 就地更新支持 Modrinth 与 CurseForge：没有平台来源报 not_platform。 */
export function requirePlatform(id: string): { modpack: InstanceModpackDto; platform: Platform; projectId: string; versionId: string } {
  const modpack = modpackOf(id);
  if (modpack.platform === null || modpack.project_id === null || modpack.version_id === null) throw notPlatform(id);
  return { modpack, platform: modpack.platform, projectId: modpack.project_id, versionId: modpack.version_id };
}

export function sum(values: readonly number[]): number {
  return values.reduce((total, v) => total + v, 0);
}

export function sumSizes(entries: readonly { size: number }[]): number {
  return sum(entries.map((e) => e.size));
}

export function invalidArgument(field: "level" | "mode" | "which", value: string, message: string): IpcError {
  return new IpcError("invalid_argument", message, { field, value });
}

export function pendingError(id: string, pending: PendingApply): IpcError {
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
