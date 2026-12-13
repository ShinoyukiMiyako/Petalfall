// 整合包就地更新：状态、版本列表、计划、更新、回到上一版、处理中断的更新、更新记录、备份、跟随级别。
// 第三方写的文字（版本号、版本名、文件名、路径、Mod 名）原样给出，界面显示前要过滤。
// 枚举取值在这里校验，认不出就抛错；后端把这一版不认识的落盘取值报成 unknown，unknown 是合法取值。

import type { Platform } from "../domain/types";
import { invoke } from "./bridge";
import type { ModpackVersionBriefDto, PackLoader, PackLoaderKind } from "./modpack";
import type { ModLoader, ReleaseChannel } from "./mods";

export const FOLLOW_LEVELS = ["none", "prompt", "auto"] as const;
export type FollowLevel = (typeof FOLLOW_LEVELS)[number];
/** 这一步界面上能设的两级；auto 只会从更新的版本写下的文件里读到，只作显示。 */
export type SettableFollowLevel = "none" | "prompt";
export const LEDGER_ORIGINS = ["import", "backfill", "unknown"] as const;
export const PAUSE_REASONS = ["rollback", "downgrade", "delisted", "team_changed", "unknown"] as const;
export type PauseReason = (typeof PAUSE_REASONS)[number];
export const DELIST_KINDS = ["version", "project", "unknown"] as const;
export const PENDING_KINDS = ["update", "rollback", "adopt", "unknown"] as const;
export const FILE_PROVENANCES = ["platform", "bundled", "unknown"] as const;
export type FileProvenance = (typeof FILE_PROVENANCES)[number];
export const GATE_RULES = ["mods_dir", "binary_header", "code_in_pack", "executable_ext"] as const;
export type GateRule = (typeof GATE_RULES)[number];
export const UNREACHABLE_REASONS = ["network", "rate_limited", "server_error", "key_missing", "key_rejected", "incomplete"] as const;
export type UnreachableReason = (typeof UNREACHABLE_REASONS)[number];
export const CONFIRM_REASON_KINDS = [
  "content",
  "mass_delete",
  "large_download",
  "line_change",
  "downgrade",
  "modified_after_publish",
  "new_dependency",
  "new_uploader",
] as const;
export const LINE_CHANGES = ["same", "loader_version", "line"] as const;
export const HISTORY_KINDS = ["update", "rollback", "finish", "revert", "adopt", "unknown"] as const;
export type HistoryKind = (typeof HISTORY_KINDS)[number];
export type FinishMode = "complete" | "revert";
export type BackupClear = "pack" | "player" | "all";

export interface PackVersionRefDto {
  version_id: string;
  version_number: string | null;
  name: string | null;
  /** RFC 3339；不知道为 null。 */
  published_at: string | null;
}
export interface PackLineDto {
  minecraft: string;
  loader: PackLoaderKind | null;
}
/** 时刻都是 Unix 毫秒。 */
export interface DelistSignalDto {
  kind: (typeof DELIST_KINDS)[number];
  version_id: string;
  seen_at: number;
}
export interface PendingApplyDto {
  kind: (typeof PENDING_KINDS)[number];
  from: PackVersionRefDto | null;
  to: PackVersionRefDto;
  created_at: number;
}
export interface PackBackupDto {
  backup_id: string;
  version: PackVersionRefDto;
  bytes: number;
  created_at: number;
}
export interface ModpackBackupUsageDto {
  pack: PackBackupDto[];
  player_bytes: number;
  total_bytes: number;
}
export interface RollbackTargetDto {
  backup_id: string;
  version: PackVersionRefDto;
}
/** 整合包记录里、落在 mods/ 顶层的 Mod；path、file_name 是启用态写法。modified：盘上内容与落樱写下时不同。 */
export interface ManagedModDto {
  path: string;
  file_name: string;
  disabled: boolean;
  modified: boolean;
  project_id: string | null;
}

export interface ModpackSyncStatusDto {
  /** 账本怎么来的；null：还没建账（升级前导入的实例，第一次计划时补）。 */
  ledger: (typeof LEDGER_ORIGINS)[number] | null;
  platform: Platform | null;
  project_id: string | null;
  current: PackVersionRefDto | null;
  minecraft: string | null;
  loader: PackLoader | null;
  pack_sha512_known: boolean;
  /** 没有 subscription.json 的平台实例为 prompt，本地文件导入的为 none。 */
  level: FollowLevel;
  /** 开启自动更新时，是否要求新版本发布满 24 小时后再自动应用；省略时按 false。 */
  delay_24h?: boolean;
  paused: PauseReason | null;
  delisted: DelistSignalDto | null;
  modified_versions: string[];
  pending: PendingApplyDto | null;
  backups: ModpackBackupUsageDto;
  rollback_target: RollbackTargetDto | null;
  /** 有未完成的更新时为空。 */
  managed_mods: ManagedModDto[];
}

export interface ModpackVersionDto {
  version: ModpackVersionBriefDto;
  /** 平台标签与当前版本线相符（只作预筛，开工时以清单复核）。 */
  same_line: boolean;
  current: boolean;
  /** 发布时刻晚于当前版本。 */
  newer: boolean;
  modified_after_publish: boolean;
}

export interface PlanChoicesDto {
  restore_missing: string[];
  keep_missing: string[];
  adopt_pack: string[];
}
export interface PlanModDto {
  path: string;
  file_name: string;
  project_id: string | null;
  title: string | null;
  provenance: FileProvenance;
}
export interface PlanCountsDto {
  add: number;
  update: number;
  remove: number;
  unlink: number;
  adopt: number;
  keep: number;
  unchanged: number;
}
export interface BackfillDto {
  version: PackVersionRefDto;
  unmodified: number;
  modified: string[];
  missing: string[];
}
export interface PlanLineDto {
  from: PackLineDto;
  to: PackLineDto;
  change: (typeof LINE_CHANGES)[number];
  loader_from: string | null;
  loader_to: string | null;
}

export type ConfirmReasonDto =
  | { key: string; kind: "content"; path: string; rule: GateRule }
  | { key: string; kind: "mass_delete"; removed: number; tracked: number }
  | { key: string; kind: "large_download"; bytes: number }
  | { key: string; kind: "line_change"; from: PackLineDto; to: PackLineDto }
  | { key: string; kind: "downgrade"; older_mods: string[] }
  | { key: string; kind: "modified_after_publish"; version_id: string }
  | { key: string; kind: "new_dependency"; platform: Platform; project_id: string; title: string; created_at: string | null; downloads: number }
  | { key: string; kind: "new_uploader"; uploader_id: string };

export interface PlanSummaryDto {
  counts: PlanCountsDto;
  added: PlanModDto[];
  updated: PlanModDto[];
  removed: PlanModDto[];
  /** 降级时会变旧的 Mod。 */
  older: PlanModDto[];
  bundled_changed: string[];
  scripts_changed: number;
  player_replaced: string[];
  soft_kept: string[];
  not_placed: string[];
  disabled_kept: number;
  disabled_maybe_reenabled: string[];
  extra_mods: number;
  recently_delisted: boolean;
}

export interface ModpackPlanDto extends PlanSummaryDto {
  from: PackVersionRefDto | null;
  target: PackVersionRefDto;
  pack_sha512: string;
  pack_bytes: number;
  /** 交回 update_modpack 的 planDigest。 */
  digest: string;
  line: PlanLineDto;
  /** 要下载的远程文件字节，不含整合包文件本身（pack_bytes）。 */
  download_bytes: number;
  /** 这次要先补账；补账按平台此刻给的那一版。 */
  backfill: BackfillDto | null;
  /** 逐条显示；确认时全部 key 原样交回 confirmed。为空也照常经摘要确认。 */
  reasons: ConfirmReasonDto[];
}

export interface ModpackSyncOutcomeDto {
  instance_id: string;
  version: PackVersionRefDto;
  history_id: string;
  loader_changed: boolean;
  backup_ids: string[];
  /** 两次核对都对不上、没碰并移出整合包记录的文件。 */
  unlinked: string[];
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export interface HistoryModDto {
  path: string;
  project_id: string | null;
  title: string | null;
  provenance: FileProvenance;
}
export interface ModpackHistoryEntryDto {
  id: string;
  at: number;
  kind: HistoryKind;
  from: PackVersionRefDto | null;
  to: PackVersionRefDto;
  minecraft_from: string | null;
  minecraft_to: string | null;
  loader_from: PackLoader | null;
  loader_to: PackLoader | null;
  added: HistoryModDto[];
  updated: HistoryModDto[];
  removed: HistoryModDto[];
  bundled_changed: string[];
  scripts_changed: number;
  player_backed_up: string[];
  soft_kept: string[];
  not_placed: string[];
  unlinked: string[];
  disabled_maybe_reenabled: string[];
  backup_ids: string[];
  /** 服主为 to 这一版写的更新说明（后端已过滤，保留换行），只有自托管签名整合包的更新才有。 */
  update_notes: string | null;
}

export const MODPACK_SYNC_ERROR = {
  notPlatform: "modpack_sync_not_platform",
  platformUnsupported: "modpack_sync_platform_unsupported",
  isolationOff: "modpack_sync_isolation_off",
  alias: "modpack_sync_alias",
  protectedPath: "modpack_sync_protected_path",
  pending: "modpack_sync_pending",
  planChanged: "modpack_sync_plan_changed",
  unverified: "modpack_sync_unverified",
  versionMismatch: "modpack_sync_version_mismatch",
  versionUnavailable: "modpack_sync_version_unavailable",
  packMismatch: "modpack_sync_pack_mismatch",
  backfillUnavailable: "modpack_sync_backfill_unavailable",
  noBackup: "modpack_sync_no_backup",
  rollbackUnlisted: "modpack_sync_rollback_unlisted",
  diskSpace: "modpack_sync_disk_space",
  nothingPending: "modpack_sync_nothing_pending",
  adoptUnavailable: "modpack_sync_adopt_unavailable",
} as const;

export const UPDATE_MODPACK_COMMAND = "update_modpack";
export const ROLLBACK_MODPACK_COMMAND = "rollback_modpack";
export const FINISH_MODPACK_UPDATE_COMMAND = "finish_modpack_update";
export const ADOPT_MODPACK_FILES_COMMAND = "adopt_modpack_files";

export const modpackSyncStatus = (id: string): Promise<ModpackSyncStatusDto> =>
  invoke<ModpackSyncStatusDto>("modpack_sync_status", { id }).then(checkedStatus);
export const listModpackVersions = (id: string): Promise<ModpackVersionDto[]> =>
  invoke<ModpackVersionDto[]>("list_modpack_versions", { id }).then(checkedVersions);
export const planModpackUpdate = (args: { taskId: string; id: string; versionId: string; choices?: PlanChoicesDto }): Promise<ModpackPlanDto> =>
  invoke<ModpackPlanDto>("plan_modpack_update", args).then(checkedPlan);
export const updateModpack = (args: {
  taskId: string;
  gameDir: string;
  id: string;
  versionId: string;
  planDigest: string;
  confirmed: string[];
  choices?: PlanChoicesDto;
}): Promise<ModpackSyncOutcomeDto> => invoke<ModpackSyncOutcomeDto>(UPDATE_MODPACK_COMMAND, args);
export const rollbackModpack = (args: { taskId: string; gameDir: string; id: string; backupId: string; allowUnlisted?: boolean }): Promise<ModpackSyncOutcomeDto> =>
  invoke<ModpackSyncOutcomeDto>(ROLLBACK_MODPACK_COMMAND, args);
export const finishModpackUpdate = (args: { taskId: string; gameDir: string; id: string; mode: FinishMode }): Promise<ModpackSyncOutcomeDto> =>
  invoke<ModpackSyncOutcomeDto>(FINISH_MODPACK_UPDATE_COMMAND, args);
export const modpackUpdateHistory = (id: string): Promise<ModpackHistoryEntryDto[]> =>
  invoke<ModpackHistoryEntryDto[]>("modpack_update_history", { id }).then(checkedHistory);
/** 此刻可以改用整合包版本的配置（路径），只读本机。 */
export const modpackAdoptableFiles = (id: string): Promise<string[]> => invoke<string[]>("modpack_adoptable_files", { id });
export const adoptModpackFiles = (args: { taskId: string; gameDir: string; id: string; paths: string[] }): Promise<ModpackSyncOutcomeDto> =>
  invoke<ModpackSyncOutcomeDto>(ADOPT_MODPACK_FILES_COMMAND, args);
export const clearModpackBackups = (id: string, which: BackupClear): Promise<ModpackBackupUsageDto> =>
  invoke<ModpackBackupUsageDto>("clear_modpack_backups", { id, which });
export const setModpackFollowLevel = (id: string, level: SettableFollowLevel): Promise<null> => invoke<null>("set_modpack_follow_level", { id, level });
/** 本地文件导入的整合包按包文件补认一次平台来源；这次认出并写下了来源时回 true，不用问、没问成、平台上没有都回 false。 */
export const identifyModpackOrigin = (id: string): Promise<boolean> => invoke<boolean>("identify_modpack_origin", { id });

// ---------------------------------------------------------------- 取值校验

// 版本表与来源信号里的枚举在其他模块只有类型；这里各列一份，satisfies 保证与类型同步。
const RELEASE_CHANNELS = ["release", "beta", "alpha"] as const satisfies readonly ReleaseChannel[];
const MOD_LOADERS = ["fabric", "quilt", "forge", "neoforge", "liteloader"] as const satisfies readonly ModLoader[];
const PLATFORMS = ["modrinth", "curseforge"] as const satisfies readonly Platform[];

function member(value: unknown, allowed: readonly string[], what: string): void {
  if (typeof value !== "string" || !allowed.includes(value)) throw new Error(`${what} 的取值 ${JSON.stringify(value)} 不在 ${allowed.join("、")} 之中`);
}

function memberOrNull(value: unknown, allowed: readonly string[], what: string): void {
  if (value !== null) member(value, allowed, what);
}

function checkedProvenances(mods: readonly { provenance: unknown }[], what: string): void {
  mods.forEach((m, i) => member(m.provenance, FILE_PROVENANCES, `${what}[${i}].provenance`));
}

/** 只校验枚举字段；认不出抛错，原样返回。 */
export function checkedStatus(status: ModpackSyncStatusDto): ModpackSyncStatusDto {
  memberOrNull(status.ledger, LEDGER_ORIGINS, "整合包状态的 ledger");
  member(status.level, FOLLOW_LEVELS, "整合包状态的 level");
  memberOrNull(status.paused, PAUSE_REASONS, "整合包状态的 paused");
  if (status.delisted !== null) member(status.delisted.kind, DELIST_KINDS, "整合包状态的 delisted.kind");
  if (status.pending !== null) member(status.pending.kind, PENDING_KINDS, "整合包状态的 pending.kind");
  return status;
}

export function checkedVersions(versions: ModpackVersionDto[]): ModpackVersionDto[] {
  versions.forEach((v, i) => {
    member(v.version.release_channel, RELEASE_CHANNELS, `整合包版本表[${i}].version.release_channel`);
    v.version.loaders.forEach((l, j) => member(l, MOD_LOADERS, `整合包版本表[${i}].version.loaders[${j}]`));
  });
  return versions;
}

export function checkedPlan(plan: ModpackPlanDto): ModpackPlanDto {
  member(plan.line.change, LINE_CHANGES, "整合包更新计划的 line.change");
  plan.reasons.forEach((r, i) => {
    member(r.kind, CONFIRM_REASON_KINDS, `整合包更新计划的 reasons[${i}].kind`);
    if (r.kind === "content") member(r.rule, GATE_RULES, `整合包更新计划的 reasons[${i}].rule`);
    if (r.kind === "new_dependency") member(r.platform, PLATFORMS, `整合包更新计划的 reasons[${i}].platform`);
  });
  checkedProvenances(plan.added, "整合包更新计划的 added");
  checkedProvenances(plan.updated, "整合包更新计划的 updated");
  checkedProvenances(plan.removed, "整合包更新计划的 removed");
  checkedProvenances(plan.older, "整合包更新计划的 older");
  return plan;
}

export function checkedHistory(history: ModpackHistoryEntryDto[]): ModpackHistoryEntryDto[] {
  history.forEach((entry, i) => {
    member(entry.kind, HISTORY_KINDS, `整合包更新记录[${i}].kind`);
    checkedProvenances(entry.added, `整合包更新记录[${i}].added`);
    checkedProvenances(entry.updated, `整合包更新记录[${i}].updated`);
    checkedProvenances(entry.removed, `整合包更新记录[${i}].removed`);
  });
  return history;
}
