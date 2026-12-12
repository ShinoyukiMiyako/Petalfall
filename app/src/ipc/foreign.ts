// 从其他启动器导入实例；读取其他启动器为各版本单独保存的设置，写进同名实例。

import { invoke } from "./bridge";
import type { PackLoader } from "./modpack";

export type ForeignLauncher = "prism" | "multimc" | "modrinth_app" | "curseforge";

/** 指向来源启动器里的一个实例；导入时后端按它重读来源。嵌套键是 snake_case。 */
export type ForeignInstanceRef =
  | { kind: "folder"; launcher: "prism" | "multimc" | "curseforge"; dir: string }
  | { kind: "modrinth_app"; data_dir: string; profile: string };

/** 读到了、但不迁移的一项设置。 */
export interface IgnoredSettingDto {
  key: string;
  reason: string;
}

export type SettingField = "memory_mb" | "java" | "jvm_args" | "resolution" | "fullscreen" | "isolation" | "description";

/** 映射成实例设置后的取值；null 为不改这一项。 */
export interface MappedSettingsDto {
  memory_mb: number | null;
  java: string | null;
  jvm_args: string | null;
  resolution: { width: number; height: number } | null;
  fullscreen: boolean | null;
  isolation: "enabled" | "disabled" | null;
  description: string | null;
  ignored: IgnoredSettingDto[];
}

export interface ForeignInstanceDto {
  source: ForeignInstanceRef;
  name: string;
  game_dir: string;
  minecraft: string;
  loader: PackLoader | null;
  /** 来源里有、不导入的组件；不为空时仍可导入。 */
  unsupported: string[];
}

export interface ForeignBrokenDto {
  dir: string;
  reason: string;
}

export interface ForeignSourceDto {
  launcher: ForeignLauncher;
  root: string;
  instances: ForeignInstanceDto[];
  broken: ForeignBrokenDto[];
}

export interface ForeignImportPreviewDto {
  instance: ForeignInstanceDto;
  files: number;
  bytes: number;
  /** 不复制的链接，相对来源游戏文件夹、正斜杠。 */
  links: string[];
  mapped: MappedSettingsDto;
}

export interface ForeignImportOutcomeDto {
  version_id: string;
  version_dir: string;
  launcher: ForeignLauncher;
  copied_files: number;
  copied_bytes: number;
  skipped_links: string[];
  ignored: IgnoredSettingDto[];
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export type SettingsSource = "pcl" | "hmcl";

export interface LauncherSettingsEntryDto {
  id: string;
  source: SettingsSource;
  /** 将写入的项；全为 null 时无需写入。 */
  changes: MappedSettingsDto;
  /** 已在启动器里更改过、保持不变的项。 */
  kept: SettingField[];
}

export interface LauncherSettingsBrokenDto {
  id: string;
  path: string;
  reason: string;
}

export interface LauncherSettingsPreviewDto {
  game_dir: string;
  entries: LauncherSettingsEntryDto[];
  broken: LauncherSettingsBrokenDto[];
}

export interface LauncherSettingsAppliedDto {
  applied: string[];
}

/** 来源的文件读不懂（detail.path、detail.reason）。 */
export const FOREIGN_INSTANCE_INVALID = "foreign_instance_invalid";
/** 读得懂但导入不了，或文件夹里认不出实例（detail.dir、detail.reason）。 */
export const FOREIGN_INSTANCE_UNSUPPORTED = "foreign_instance_unsupported";

/** 扫各家的默认位置；单个来源读不出时该来源的 broken 里有一条，不让整次失败。 */
export const scanForeignLaunchers = (): Promise<ForeignSourceDto[]> => invoke<ForeignSourceDto[]>("scan_foreign_launchers");

/** 读用户选的文件夹；认不出时报 foreign_instance_unsupported。 */
export const scanForeignFolder = (path: string): Promise<ForeignSourceDto> => invoke<ForeignSourceDto>("scan_foreign_folder", { path });

/** 导入前确认：要复制的量、不复制的链接、映射后的设置。只读。 */
export const previewForeignImport = (source: ForeignInstanceRef): Promise<ForeignImportPreviewDto> =>
  invoke<ForeignImportPreviewDto>("preview_foreign_import", { source });

/**
 * 长任务：导入为新实例。进度经 core-event 推送并带 task_id，可用 cancelTask(taskId) 取消；失败或取消后不留半成品实例。
 * 前端经任务表的通用执行路径调用（state/store.ts），这里的封装供类型与 mock 对照。
 */
export const importForeignInstance = (taskId: string, gameDir: string, source: ForeignInstanceRef, name: string): Promise<ForeignImportOutcomeDto> =>
  invoke<ForeignImportOutcomeDto>("import_foreign_instance", { taskId, gameDir, source, name });

/** 当前游戏目录里各实例在其他启动器中单独保存的版本设置。只读。 */
export const previewLauncherSettings = (): Promise<LauncherSettingsPreviewDto> => invoke<LauncherSettingsPreviewDto>("preview_launcher_settings");

/** 写入这些实例；后端按此刻的盘面重算。返回实际有改动的实例。 */
export const applyLauncherSettings = (gameDir: string, ids: readonly string[]): Promise<LauncherSettingsAppliedDto> =>
  invoke<LauncherSettingsAppliedDto>("apply_launcher_settings", { gameDir, ids });
