// 复制实例与升级游戏版本：预检、执行（长任务）、升级记录与整次回滚。
//
// 复制与升级都是长任务，参数带 taskId 与发起时的 gameDir，进度经 core-event 推送；实例在忙时以 instance_busy 拒绝，
// 切换过游戏目录报 game_dir_changed。被预检拦下分别报 instance_clone_blocked、instance_upgrade_blocked，detail 为
// { id, blocker }，blocker 的形状见 CloneBlockerWire、UpgradeBlockerWire。回滚升级的前提不满足报 upgrade_not_revertible，
// detail 为 { id, reason }。

import { invoke } from "./bridge";
import type { BrokenReasonDto, IncompleteDto, InstallSpecDto, LoaderChoice } from "./instances";
import type { ModSource, ModVersionInfo } from "./mods";

export const INSTANCE_CLONE_BLOCKED_ERROR_CODE = "instance_clone_blocked";
export const INSTANCE_UPGRADE_BLOCKED_ERROR_CODE = "instance_upgrade_blocked";
export const UPGRADE_NOT_REVERTIBLE_ERROR_CODE = "upgrade_not_revertible";

/** 实例为什么要先修复才能复制、升级：版本 JSON 用不了时同实例列表的 broken_reason，否则是没清掉的未完成标记。 */
export type NotReadyReasonDto = BrokenReasonDto | { kind: "incomplete"; incomplete: IncompleteDto };

/** 读不出实例当前装的是什么：版本 JSON 用不了，或者装着的加载器、游戏版本读不出版本号。 */
export type CurrentUnknownReasonDto = BrokenReasonDto | { kind: "loader_version"; loader: string } | { kind: "game_version" };

/** 后端给的复制拦截项。原因是种类加参数，界面用的形状见 CloneBlockerDto（domain/blockers 负责换）。 */
export type CloneBlockerWire = { kind: "not_ready"; reason: NotReadyReasonDto } | Exclude<CloneBlockerDto, { kind: "not_ready" }>;

/** 界面用的复制拦截项：reason 已按界面语言写成一句。 */
export type CloneBlockerDto =
  | { kind: "not_ready"; reason: string }
  | { kind: "links"; paths: string[] }
  | { kind: "insufficient_space"; needed: number; available: number };

export interface ClonePreviewDto {
  id: string;
  bytes: number;
  files: number;
  available_bytes: number;
  isolated: boolean;
  blockers: CloneBlockerDto[];
}

/** 后端给的复制预检。 */
export type ClonePreviewWire = Omit<ClonePreviewDto, "blockers"> & { blockers: CloneBlockerWire[] };

export interface CloneOutcomeDto {
  id: string;
  new_id: string;
  bytes: number;
  files: number;
}

/** 升级目标，嵌套字段按 snake_case 原样交给后端。 */
export interface UpgradeTargetArg {
  mc_version: string;
  loader: LoaderChoice | null;
  loader_version: string | null;
}

export interface MigrationChoiceArg {
  file_name: string;
  mod_version_id: string;
}

/** 预检里一个 Mod 没查出结果的原因：truncated 是平台上的版本太多、没能全部读取，error 是查询报错，与命令错误同形状。 */
export type LookupFailureDto = { kind: "truncated" } | { kind: "error"; error: { code: string; message: string; detail?: unknown } };

/** 后端给的一个 Mod 的结论，与 ModMigrationDto 的关系同 CloneBlockerWire。 */
export type ModMigrationWire = { kind: "lookup_failed"; reason: LookupFailureDto } | Exclude<ModMigrationDto, { kind: "lookup_failed" }>;

/** 界面用的一个 Mod 的结论：没查出结果的 reason 已按界面语言写成一句。 */
export type ModMigrationDto =
  | { kind: "keep" }
  | { kind: "migrate"; to: ModVersionInfo; unverified: boolean }
  | { kind: "unadapted" }
  | { kind: "unidentified" }
  | { kind: "lookup_failed"; reason: string };

export interface ModMigrationItemDto {
  file_name: string;
  enabled: boolean;
  title: string | null;
  source: ModSource | null;
  /** 这个 jar 是 OptiFine 本身（按 jar 的内容认，只认没有来源的）。换了游戏版本时它判未适配：只能在自己那个游戏版本上运行。 */
  optifine: boolean;
  migration: ModMigrationDto;
}

/** 后端给的预检里的一行。 */
export type ModMigrationItemWire = Omit<ModMigrationItemDto, "migration"> & { migration: ModMigrationWire };

/** 后端给的升级拦截项，与 UpgradeBlockerDto 的关系同 CloneBlockerWire。 */
export type UpgradeBlockerWire =
  | { kind: "not_ready"; reason: NotReadyReasonDto }
  | { kind: "current_unknown"; reason: CurrentUnknownReasonDto }
  | Exclude<UpgradeBlockerDto, { kind: "not_ready" | "current_unknown" }>;

/** 界面用的升级拦截项：reason 已按界面语言写成一句。 */
export type UpgradeBlockerDto =
  | { kind: "not_ready"; reason: string }
  | { kind: "not_isolated" }
  | { kind: "has_dependents"; dependents: string[] }
  | { kind: "external_loader"; name: string }
  | { kind: "current_unknown"; reason: string }
  | { kind: "same_as_current" };

export interface UpgradePreviewDto {
  id: string;
  current: InstallSpecDto | null;
  target: InstallSpecDto;
  isolated: boolean;
  worlds: string[];
  saves_bytes: number;
  mods: ModMigrationItemDto[];
  blockers: UpgradeBlockerDto[];
  clone: ClonePreviewDto;
}

/** 后端给的升级预检。 */
export type UpgradePreviewWire = Omit<UpgradePreviewDto, "mods" | "blockers" | "clone"> & { mods: ModMigrationItemWire[]; blockers: UpgradeBlockerWire[]; clone: ClonePreviewWire };

export interface RecordedBackupDto {
  world: string;
  file: string;
}

export interface ModFailureDto {
  file_name: string;
  reason: string;
}

export interface UpgradeOutcomeDto {
  id: string;
  from: InstallSpecDto;
  to: InstallSpecDto;
  backed_up: RecordedBackupDto[];
  migrated: string[];
  disabled: string[];
  failed: ModFailureDto[];
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export type UpgradeStageDto = "installing" | "migrating" | "done";

export interface UpgradeRecordDto {
  started_at: number;
  from: InstallSpecDto;
  to: InstallSpecDto;
  stage: UpgradeStageDto;
  migrated: number;
  disabled: number;
  world_backups: RecordedBackupDto[];
}

export interface RevertOutcomeDto {
  id: string;
  rolled_back: number;
  removed: string[];
  enabled: string[];
}

export const previewInstanceClone = (id: string): Promise<ClonePreviewWire> => invoke<ClonePreviewWire>("preview_instance_clone", { id });
export const cloneInstance = (taskId: string, gameDir: string, id: string, newName: string): Promise<CloneOutcomeDto> =>
  invoke<CloneOutcomeDto>("clone_instance", { taskId, gameDir, id, newName });
export const previewInstanceUpgrade = (id: string, target: UpgradeTargetArg): Promise<UpgradePreviewWire> =>
  invoke<UpgradePreviewWire>("preview_instance_upgrade", { id, target });
export const upgradeInstance = (
  taskId: string,
  gameDir: string,
  id: string,
  target: UpgradeTargetArg,
  migrations: MigrationChoiceArg[],
  disable: string[],
  backupWorlds: boolean,
  carryWorlds: string[] | null = null,
): Promise<UpgradeOutcomeDto> => invoke<UpgradeOutcomeDto>("upgrade_instance", { taskId, gameDir, id, target, migrations, disable, backupWorlds, carryWorlds });
export const getUpgradeRecord = (id: string): Promise<UpgradeRecordDto | null> => invoke<UpgradeRecordDto | null>("get_upgrade_record", { id });
export const revertInstanceUpgrade = (id: string): Promise<RevertOutcomeDto> => invoke<RevertOutcomeDto>("revert_instance_upgrade", { id });
