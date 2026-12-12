// 复制实例与升级游戏版本：预检、执行（长任务）、升级记录与整次回滚。
//
// 复制与升级都是长任务，参数带 taskId 与发起时的 gameDir，进度经 core-event 推送；实例在忙时以 instance_busy 拒绝，
// 切换过游戏目录报 game_dir_changed。被预检拦下分别报 instance_clone_blocked、instance_upgrade_blocked，detail 为
// { id, blocker }，blocker 的形状见 CloneBlockerDto、UpgradeBlockerDto。回滚升级的前提不满足报 upgrade_not_revertible，
// detail 为 { id, reason }。

import { invoke } from "./bridge";
import type { InstallSpecDto, LoaderChoice } from "./instances";
import type { ModSource, ModVersionInfo } from "./mods";

export const INSTANCE_CLONE_BLOCKED_ERROR_CODE = "instance_clone_blocked";
export const INSTANCE_UPGRADE_BLOCKED_ERROR_CODE = "instance_upgrade_blocked";
export const UPGRADE_NOT_REVERTIBLE_ERROR_CODE = "upgrade_not_revertible";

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
  migration: ModMigrationDto;
}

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

export const previewInstanceClone = (id: string): Promise<ClonePreviewDto> => invoke<ClonePreviewDto>("preview_instance_clone", { id });
export const cloneInstance = (taskId: string, gameDir: string, id: string, newName: string): Promise<CloneOutcomeDto> =>
  invoke<CloneOutcomeDto>("clone_instance", { taskId, gameDir, id, newName });
export const previewInstanceUpgrade = (id: string, target: UpgradeTargetArg): Promise<UpgradePreviewDto> =>
  invoke<UpgradePreviewDto>("preview_instance_upgrade", { id, target });
export const upgradeInstance = (
  taskId: string,
  gameDir: string,
  id: string,
  target: UpgradeTargetArg,
  migrations: MigrationChoiceArg[],
  disable: string[],
  backupWorlds: boolean,
): Promise<UpgradeOutcomeDto> => invoke<UpgradeOutcomeDto>("upgrade_instance", { taskId, gameDir, id, target, migrations, disable, backupWorlds });
export const getUpgradeRecord = (id: string): Promise<UpgradeRecordDto | null> => invoke<UpgradeRecordDto | null>("get_upgrade_record", { id });
export const revertInstanceUpgrade = (id: string): Promise<RevertOutcomeDto> => invoke<RevertOutcomeDto>("revert_instance_upgrade", { id });
