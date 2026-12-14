// 从其他启动器导入实例；读取其他启动器为各版本单独保存的设置，写进同名实例。
// 原因与不导入的组件由后端给种类加参数。各类型的类型参数就是它们的形状：默认是写好的字符串，即 state/queries/foreign
// 交给组件的样子；命令返回的用 Raw 开头的那几个类型。

import type { FailureReasonDto, ForeignInvalidReasonDto, ForeignUnsupportedReasonDto, IgnoredReasonDto, UnsupportedComponentDto } from "./backend-reasons";
import { invoke } from "./bridge";
import type { PackLoader } from "./modpack";

export type ForeignLauncher = "prism" | "multimc" | "modrinth_app" | "curseforge" | "official";

/** 官方启动器的配置文件：普通版写 launcher_profiles.json，微软商店版写 launcher_profiles_microsoft_store.json。 */
export type ProfilesFile = "standard" | "microsoft_store";

/** 官方启动器里配置选的版本：最新版本、最新快照或指定的版本。 */
export type ProfileKind = "latest_release" | "latest_snapshot" | "custom";

/** 指向来源启动器里的一个实例；导入时后端按它重读来源。嵌套键是 snake_case。 */
export type ForeignInstanceRef =
  | { kind: "folder"; launcher: "prism" | "multimc" | "curseforge"; dir: string }
  | { kind: "modrinth_app"; data_dir: string; profile: string }
  | { kind: "official"; data_dir: string; file: ProfilesFile; profile: string };

/** 读到了、但不迁移的一项设置。 */
export interface IgnoredSettingDto<Ignored = string> {
  key: string;
  reason: Ignored;
}

export type SettingField = "memory_mb" | "java" | "jvm_args" | "resolution" | "fullscreen" | "isolation" | "description";

/** 映射成实例设置后的取值；null 为不改这一项。 */
export interface MappedSettingsDto<Ignored = string> {
  memory_mb: number | null;
  java: string | null;
  jvm_args: string | null;
  resolution: { width: number; height: number } | null;
  fullscreen: boolean | null;
  isolation: "enabled" | "disabled" | null;
  description: string | null;
  ignored: IgnoredSettingDto<Ignored>[];
}

export interface ForeignInstanceDto<Component = string> {
  source: ForeignInstanceRef;
  name: string;
  game_dir: string;
  minecraft: string;
  loader: PackLoader | null;
  /** 来源里有、不导入的组件；不为空时仍可导入。 */
  unsupported: Component[];
  /** 官方启动器的安装配置才有：选的版本与最近游玩时间（启动器写的 ISO 8601，没玩过为 null）。名称为空时按 kind 称呼。 */
  profile: { kind: ProfileKind; last_used: string | null } | null;
}

export interface ForeignBrokenDto<Failure = string> {
  dir: string;
  reason: Failure;
  /** 读不出的是官方启动器的安装配置时指认它；dir 是它的游戏文件夹。 */
  profile: { id: string; name: string; kind: ProfileKind } | null;
}

export interface ForeignSourceDto<Component = string, Failure = string> {
  launcher: ForeignLauncher;
  root: string;
  instances: ForeignInstanceDto<Component>[];
  broken: ForeignBrokenDto<Failure>[];
}

export type RawForeignSource = ForeignSourceDto<UnsupportedComponentDto, FailureReasonDto>;

export interface ForeignImportPreviewDto<Component = string, Ignored = string> {
  instance: ForeignInstanceDto<Component>;
  files: number;
  bytes: number;
  /** 不复制的链接，相对来源游戏文件夹、正斜杠。 */
  links: string[];
  mapped: MappedSettingsDto<Ignored>;
}

export type RawForeignImportPreview = ForeignImportPreviewDto<UnsupportedComponentDto, IgnoredReasonDto>;

export interface ForeignImportOutcomeDto {
  version_id: string;
  version_dir: string;
  launcher: ForeignLauncher;
  copied_files: number;
  copied_bytes: number;
  skipped_links: string[];
  ignored: IgnoredSettingDto<IgnoredReasonDto>[];
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export type SettingsSource = "pcl" | "hmcl";

export interface LauncherSettingsEntryDto<Ignored = string> {
  id: string;
  source: SettingsSource;
  /** 将写入的项；全为 null 时无需写入。 */
  changes: MappedSettingsDto<Ignored>;
  /** 已在启动器里更改过、保持不变的项。 */
  kept: SettingField[];
}

export interface LauncherSettingsBrokenDto<Failure = string> {
  id: string;
  path: string;
  reason: Failure;
}

export interface LauncherSettingsPreviewDto<Ignored = string, Failure = string> {
  game_dir: string;
  entries: LauncherSettingsEntryDto<Ignored>[];
  broken: LauncherSettingsBrokenDto<Failure>[];
}

export type RawLauncherSettingsPreview = LauncherSettingsPreviewDto<IgnoredReasonDto, FailureReasonDto>;

export interface LauncherSettingsAppliedDto {
  applied: string[];
}

/** 来源的文件读不懂。 */
export const FOREIGN_INSTANCE_INVALID = "foreign_instance_invalid";
export interface ForeignInstanceInvalidDetail {
  path: string;
  reason: ForeignInvalidReasonDto;
}
/** 读得懂但导入不了，或文件夹里认不出实例。 */
export const FOREIGN_INSTANCE_UNSUPPORTED = "foreign_instance_unsupported";
export interface ForeignInstanceUnsupportedDetail {
  dir: string;
  reason: ForeignUnsupportedReasonDto;
}

/** 扫各家的默认位置；单个来源读不出时该来源的 broken 里有一条，不让整次失败。 */
export const scanForeignLaunchers = (): Promise<RawForeignSource[]> => invoke<RawForeignSource[]>("scan_foreign_launchers");

/** 读用户选的文件夹；认不出时报 foreign_instance_unsupported。 */
export const scanForeignFolder = (path: string): Promise<RawForeignSource> => invoke<RawForeignSource>("scan_foreign_folder", { path });

/** 导入前确认：要复制的量、不复制的链接、映射后的设置。skipSaves 为真时不算存档目录，与导入同一口径。只读。 */
export const previewForeignImport = (source: ForeignInstanceRef, skipSaves = false): Promise<RawForeignImportPreview> =>
  invoke<RawForeignImportPreview>("preview_foreign_import", { source, skipSaves });

/**
 * 长任务：导入为新实例。进度经 core-event 推送并带 task_id，可用 cancelTask(taskId) 取消；失败或取消后不留半成品实例。
 * 前端经任务表的通用执行路径调用（state/store.ts），这里的封装供类型与 mock 对照。
 */
export const importForeignInstance = (taskId: string, gameDir: string, source: ForeignInstanceRef, name: string, skipSaves = false): Promise<ForeignImportOutcomeDto> =>
  invoke<ForeignImportOutcomeDto>("import_foreign_instance", { taskId, gameDir, source, name, skipSaves });

/** 当前游戏目录里各实例在其他启动器中单独保存的版本设置。只读。 */
export const previewLauncherSettings = (): Promise<RawLauncherSettingsPreview> => invoke<RawLauncherSettingsPreview>("preview_launcher_settings");

/** 写入这些实例；后端按此刻的盘面重算。返回实际有改动的实例。 */
export const applyLauncherSettings = (gameDir: string, ids: readonly string[]): Promise<LauncherSettingsAppliedDto> =>
  invoke<LauncherSettingsAppliedDto>("apply_launcher_settings", { gameDir, ids });
