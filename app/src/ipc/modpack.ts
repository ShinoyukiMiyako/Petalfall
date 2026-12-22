// 整合包：预览本地整合包文件，把平台或本地整合包导入为新实例。

import type { Platform } from "../domain/types";
import type { UnsupportedComponentDto } from "./backend-reasons";
import { invoke } from "./bridge";
import { isIpcError } from "./errors";
import type { UnreachableReason } from "./modpack-sync";
import type { ModLoader, ReleaseChannel } from "./mods";

export type { UnreachableReason } from "./modpack-sync";

export type PackFormat = "modrinth" | "curseforge";
export type PackLoaderKind = "fabric" | "quilt" | "forge" | "neoforge";

export interface PackLoader {
  kind: PackLoaderKind;
  version: string;
}

/** 整合包来源。本地路径来自系统文件对话框（WebView 里的文件选择拿不到绝对路径）。 */
export type ModpackSource =
  | { kind: "platform"; platform: Platform; project_id: string; version_id: string }
  | { kind: "file"; path: string };

/** 包里一个文件从哪来：清单里要下载的远程文件，或覆盖层里随包带着的文件。 */
export type PackFileOrigin = "remote" | "override";
/**
 * 这个文件导入时怎么到手：download 照常下载；bundled 随包自带；blocked 作者不允许启动器直接下载、下载文件夹里也还没认领到；
 * claimed 已从用户手动下载的文件里认领、校验通过。
 */
export type PackFileAvailability = "download" | "bundled" | "blocked" | "claimed";

export interface PackModDto {
  /** 相对实例目录、正斜杠的落点，如 mods/sodium.jar。 */
  path: string;
  file_name: string;
  origin: PackFileOrigin;
  /** Modrinth 清单里 env.client 为 optional 的文件；只有它能在导入前取消勾选。 */
  optional: boolean;
  /** CurseForge 远程文件的工程与文件 id；Modrinth 文件与覆盖层文件为 null。 */
  project_id: number | null;
  file_id: number | null;
  availability: PackFileAvailability;
}

/** 作者不允许启动器直接下载、要到 CurseForge 网页手动下载的文件。 */
export interface BlockedFileDto {
  project_id: number;
  file_id: number;
  file_name: string;
  /** 这个文件在 CurseForge 上的文件页。 */
  web_url: string;
  /** 相对实例目录、正斜杠的落点，如 mods/foo.jar。 */
  destination: string;
  sha1: string | null;
  /** 平台的文件指纹；0 表示平台没给。 */
  fingerprint: number;
  size: number | null;
}

/** 覆盖层里随包自带的一个 jar（任意深度），未经平台验证。 */
export interface BundledJarDto {
  /** 相对实例目录、正斜杠的落点；各覆盖层按落点不分大小写去重，上层胜出。 */
  path: string;
  /** 解压后的字节数。 */
  size: number;
  /** 落点直接在 mods/ 下，会被加载器加载。 */
  loaded: boolean;
}

export interface ModpackPreviewDto {
  format: PackFormat;
  name: string;
  version: string | null;
  summary: string | null;
  author: string | null;
  minecraft: string;
  loader: PackLoader | null;
  /** 导入要下载的远程文件数，与 remote_bytes 同一批文件：落点被覆盖层盖住的不算。 */
  remote_files: number;
  /** 导入后落进 mods/ 的 Mod 数：落进 mods/ 的远程文件加上覆盖层 mods/ 下的 .jar，与平台摘要同一口径。 */
  mod_files: number;
  /** 导入要下载的远程文件总字节数，落点被覆盖层盖住的不算；平台没给齐每个文件的大小时为 null。 */
  remote_bytes: number | null;
  override_files: number;
  override_bytes: number;
  /** 导入后落进 mods/ 的每个 Mod，按落点排序；条数等于 mod_files。 */
  mods: PackModDto[];
  /** 不直接落进 mods/ 的可选文件（资源包、光影、配置）。 */
  optional_extras: PackModDto[];
  /** 需要手动下载、还没认领到的文件。 */
  blocked_files: BlockedFileDto[];
  /** 覆盖层里随包自带的 jar，按落点不分大小写排序。mods/ 直下的那些同时以「包内自带」列在 mods 里。 */
  bundled_jars: BundledJarDto[];
  /** 包里写着、导入时不采用的内容。 */
  left_out: LeftOutDto[];
}

/**
 * 整合包里写着、导入时不采用的一项：JVM 参数、游戏参数、启动前后执行的命令、服务器自动更新地址，
 * 以及装不了的组件和对组件的自定义修改（与从其他启动器导入同一种写法）。
 */
export type LeftOutDto =
  | { kind: "jvm_args" }
  | { kind: "game_args" }
  | { kind: "commands" }
  | { kind: "update_server" }
  | UnsupportedComponentDto;

/** 平台整合包某个版本的清单摘要：不下载整包，只读包末尾的目录与清单。 */
export interface ModpackSummaryDto {
  format: PackFormat;
  name: string;
  version: string | null;
  minecraft: string;
  loader: PackLoader | null;
  /** 整合包文件本身的字节数。 */
  pack_bytes: number;
  /** 导入时要另外下载的远程文件数，与 remote_bytes 同一批文件：落点被覆盖层盖住的不算。 */
  remote_files: number;
  /** 导入后落进 mods/ 的 Mod 数，与本地预览同一口径；CurseForge 的远程文件按工程大类认，与导入的落点一致。 */
  mod_files: number;
  /** 导入要下载的远程文件总字节数，落点被覆盖层盖住的不算；平台没给齐每个文件的大小时为 null。 */
  remote_bytes: number | null;
  override_files: number;
  override_bytes: number;
  /** 覆盖层里随包自带的 jar，与本地预览同一口径。 */
  bundled_jars: BundledJarDto[];
}

/** 实例里记下的整合包信息。 */
export interface InstanceModpack {
  schema: number;
  format: PackFormat;
  /** 来自本地文件时 platform、project_id、version_id 都为 null。 */
  platform: Platform | null;
  project_id: string | null;
  version_id: string | null;
  /** 整合包自己的名字与版本（实例名可以不同）。 */
  name: string;
  version: string | null;
  minecraft: string;
  loader: PackLoader | null;
  remote_files: number;
  override_files: number;
  /** 导入完成的 Unix 秒。 */
  installed_at: number;
}

export interface ModpackInstallOutcomeDto {
  /** 新实例的版本 id，即实例名。 */
  version_id: string;
  version_dir: string;
  modpack: InstanceModpack;
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export interface ClaimedFileDto {
  file_id: number;
  /** 认领自哪个文件；暂存位里本来就有的给暂存路径。 */
  source_path: string;
}

/** 一次认领的结果：claimed 与 missing 合起来覆盖入参的每个文件，missing 按入参顺序。 */
export interface ClaimReportDto {
  claimed: ClaimedFileDto[];
  missing: number[];
}

/** 有文件需要到 CurseForge 网页手动下载（detail.files 为 BlockedFileDto[]）。 */
export const DISTRIBUTION_BLOCKED = "distribution_blocked";
/** CurseForge 拒绝了下载密钥（detail.realm、url、status）。 */
export const CURSEFORGE_KEY_REJECTED = "curseforge_key_rejected";
/** 整合包用了不支持的压缩方式（detail.path、entry、method）。 */
export const MODPACK_UNSUPPORTED_COMPRESSION = "modpack_unsupported_compression";
/** 整合包的这一版引用了平台上已经不可用的文件（detail.platform、project_id、file_id、state）。 */
export const PACK_FILE_UNAVAILABLE = "pack_file_unavailable";

/**
 * 读本地整合包的清单与条目表（不解压）。CurseForge 清单有远程文件时后端另问两个批量接口来数 Mod、算下载量，
 * 没配 API key 时报 CurseForge 源被禁用的同一个错误。
 */
export const previewModpack = (path: string): Promise<ModpackPreviewDto> => invoke<ModpackPreviewDto>("preview_modpack", { path });

/**
 * 平台整合包某个版本的 Mod 数与要下载的字节，供安装前确认。只按范围读包末尾的目录与清单条目，
 * 不下载整包；服务器不支持范围读取、包不是可读的 zip 或缺清单时报 remote_pack_unreadable（detail.url、detail.reason）。
 * CurseForge 另问批量文件与批量工程两个接口，没配 API key 时报 CurseForge 源被禁用的同一个错误。
 * 整合包文件本身不允许启动器直接下载时，认领过就读暂存副本，没认领过报 distribution_blocked，detail.files 里只有这个包。
 */
export const summarizePlatformModpack = (platform: Platform, projectId: string, versionId: string): Promise<ModpackSummaryDto> =>
  invoke<ModpackSummaryDto>("summarize_platform_modpack", { platform, projectId, versionId });

/**
 * 长任务：把整合包导入为新实例。name 为 null 时用整合包自己的名字。excludedOptional 是不装的可选文件落点，
 * 不是这个包里的可选文件时报 invalid_argument（detail.path）。
 * 进度经 core-event 推送并带 task_id，可用 cancelTask(taskId) 取消；失败或取消后不留半成品实例。
 * 还有需要手动下载的文件时以 distribution_blocked 失败，detail.files 只列没认领到的。
 * 包里的文件落在实例自己的版本文件上报 modpack_unsafe_path（detail.path）；要装原版或加载器的版本目录名下已经有
 * 一个别的版本报 modpack_base_occupied（detail.id、detail.inherited_by）。这两种的出路写在错误原文里，界面显示原文。
 * modpack_unsafe_path 与读包阶段的几种失败原样重试必然同样失败，界面上的重试置灰（见 state/tasks.ts 的 retryRepeatsReason）。
 */
export const installModpack = (
  taskId: string,
  gameDir: string,
  source: ModpackSource,
  name: string | null,
  excludedOptional: readonly string[],
  expectedPackHash: string | null = null,
): Promise<ModpackInstallOutcomeDto> =>
  invoke<ModpackInstallOutcomeDto>("install_modpack", {
    taskId,
    gameDir,
    source,
    name,
    excludedOptional,
    ...(expectedPackHash === null ? {} : { expectedPackHash }),
  });

/**
 * 从用户选的文件夹里认领手动下载的文件：只看文件夹顶层，按文件名或大小挑候选，再按 sha1 或指纹校验，
 * 命中的复制进暂存位（原文件不动）。不联网、不占实例；文件夹读不了时报 io（detail.path）。
 */
export const claimBlockedFiles = (folder: string, files: readonly BlockedFileDto[]): Promise<ClaimReportDto> =>
  invoke<ClaimReportDto>("claim_blocked_files", { folder, files });

/** 系统的下载文件夹，选文件夹对话框的默认位置；找不到时报 io。 */
export const downloadsFolder = (): Promise<string> => invoke<string>("downloads_folder");

/**
 * 「自动识别下载文件夹中的 CurseForge 文件」开着时，手动下载清单打开期间定期调用：只看系统下载文件夹的顶层，
 * 只认文件名与清单一致（浏览器给重名下载加的「 (N)」编号也算）、哈希匹配的文件，命中的复制进暂存位（原文件不动）。
 * 出参同 claimBlockedFiles。设置关着、清单为空、文件名不是单个文件名、file_id 重复报 invalid_argument；
 * 找不到或无法读取系统下载文件夹报 io。
 */
export const claimBlockedFilesFromDownloads = (files: readonly BlockedFileDto[]): Promise<ClaimReportDto> =>
  invoke<ClaimReportDto>("claim_blocked_files_from_downloads", { files });

/** 平台上的一个整合包版本（check_modpack_update 的出参用）。 */
export interface ModpackVersionBriefDto {
  version_id: string;
  version_number: string;
  name: string;
  release_channel: ReleaseChannel;
  /** ISO 8601。 */
  date_published: string;
  game_versions: string[];
  loaders: ModLoader[];
}

export type ModpackUpdateCheckDto =
  | { kind: "not_checked" }
  /** version_id 是检查时的当前版本；没有时不知道说的是哪一版，按过期的结果处理。 */
  | { kind: "current_missing"; checked_at_ms: number; version_id?: string }
  | {
      kind: "checked";
      checked_at_ms: number;
      newer: ModpackVersionBriefDto | null;
      other_line: ModpackVersionBriefDto | null;
      /** 当前版本在平台的原始版本列表里且状态为 listed；只靠按 id 直查取到、或在列表里但已被作者收起时为 false。 */
      current_listed: boolean;
    }
  | { kind: "unreachable"; checked_at_ms: number; reason: UnreachableReason }
  | { kind: "platform_malware"; checked_at_ms: number; version_id: string };

/** 整合包实例在平台上有没有新版本；只读。 */
export const checkModpackUpdate = (versionId: string): Promise<ModpackUpdateCheckDto> =>
  invoke<ModpackUpdateCheckDto>("check_modpack_update", { versionId });

function field(record: Record<string, unknown>, key: string, where: string): unknown {
  if (!(key in record)) throw new Error(`${where} 缺少 ${key}`);
  return record[key];
}

function wholeNumber(value: unknown, what: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new Error(`${what} 应是非负整数，实为 ${JSON.stringify(value)}`);
  return value;
}

function text(value: unknown, what: string): string {
  if (typeof value !== "string" || value === "") throw new Error(`${what} 应是非空字符串，实为 ${JSON.stringify(value)}`);
  return value;
}

/** 逐项校验一份需要手动下载的文件清单（来自错误详情或任务日志），形状不对就抛错。 */
export function parseBlockedFiles(raw: unknown, where: string): BlockedFileDto[] {
  if (!Array.isArray(raw)) throw new Error(`${where} 应是数组，实为 ${JSON.stringify(raw)}`);
  return raw.map((item: unknown, i) => {
    const at = `${where}[${i}]`;
    if (typeof item !== "object" || item === null || Array.isArray(item)) throw new Error(`${at} 应是对象，实为 ${JSON.stringify(item)}`);
    const r = item as Record<string, unknown>;
    const sha1 = field(r, "sha1", at);
    const size = field(r, "size", at);
    return {
      project_id: wholeNumber(field(r, "project_id", at), `${at}.project_id`),
      file_id: wholeNumber(field(r, "file_id", at), `${at}.file_id`),
      file_name: text(field(r, "file_name", at), `${at}.file_name`),
      web_url: text(field(r, "web_url", at), `${at}.web_url`),
      destination: text(field(r, "destination", at), `${at}.destination`),
      sha1: sha1 === null ? null : text(sha1, `${at}.sha1`),
      fingerprint: wholeNumber(field(r, "fingerprint", at), `${at}.fingerprint`),
      size: size === null ? null : wholeNumber(size, `${at}.size`),
    };
  });
}

/** 错误码是 distribution_blocked 时，逐项校验 detail.files 并返回清单，形状不对就抛错；其余错误返回 null。 */
export function blockedFilesOf(error: unknown): BlockedFileDto[] | null {
  if (!isIpcError(error) || error.code !== DISTRIBUTION_BLOCKED) return null;
  const detail = error.detail;
  if (typeof detail !== "object" || detail === null) throw new Error(`distribution_blocked 没有带 detail：${error.message}`);
  const files = parseBlockedFiles((detail as Record<string, unknown>).files, "distribution_blocked 的 detail.files");
  if (files.length === 0) throw new Error(`distribution_blocked 的 detail.files 是空的：${error.message}`);
  return files;
}

// ---------------------------------------------------------------- 导出

/** 随整合包一起打包的实例内容；顺序即界面顺序，也是发给后端的顺序。 */
export type ExportExtra = "config" | "defaultconfigs" | "kubejs" | "scripts" | "datapacks" | "resourcepacks" | "shaderpacks" | "tacz" | "options" | "saves";
export const EXPORT_EXTRAS: readonly ExportExtra[] = [
  "config",
  "defaultconfigs",
  "kubejs",
  "scripts",
  "datapacks",
  "resourcepacks",
  "shaderpacks",
  "tacz",
  "options",
  "saves",
];

/** 在 Modrinth 上找得到的启用 Mod：只写进索引，导入的人从 Modrinth 下载。 */
export interface ExportIndexedModDto {
  file_name: string;
  path: string;
  size: number;
  project_id: string;
  version_id: string;
  /** 卷宗里记下的名称；按哈希查到的为 null。 */
  title: string | null;
  /** ledger：卷宗记的版本里就有这个文件；hash：按文件哈希查到。 */
  matched_by: "ledger" | "hash";
}

/** 要把文件本身打包进去的 Mod。 */
export interface ExportBundledModDto {
  file_name: string;
  path: string;
  size: number;
  /** unlisted：Modrinth 上查不到；curseforge：卷宗记为 CurseForge（它的下载地址不能写进整合包）；disabled：停用的 Mod。 */
  reason: "unlisted" | "curseforge" | "disabled";
}

export interface ExportExtraStatDto {
  extra: ExportExtra;
  /** 过滤后的文件数；为 0 即实例里没有这一项。tacz 只数直接放在目录下的 zip，目录在、枪包一个没有时也是 0。 */
  files: number;
  bytes: number;
  /** 存档以外、实例里有的项默认勾选。 */
  default_selected: boolean;
  /** 这一项里名字不能安全写进整合包的文件（正斜杠相对路径）；勾上才算这次导出会跳过的。 */
  skipped: string[];
}

/** 导出前的盘面：每次读取都按此刻的文件重算。 */
export interface ModpackExportPreviewDto {
  /** 默认名称与版本号：实例记下的整合包信息，没有时为实例名与 1.0.0。 */
  name: string;
  version: string;
  minecraft: string;
  loader: PackLoader | null;
  indexed: ExportIndexedModDto[];
  bundled: ExportBundledModDto[];
  disabled: ExportBundledModDto[];
  extras: ExportExtraStatDto[];
  /** mods 目录里启用的 jar 中名字不能安全写进整合包的文件（正斜杠相对路径）；不看勾选，导出时总会跳过。 */
  mod_skipped: string[];
  /** 停用的 jar 中名字不能安全写进整合包的文件；带上停用的 Mod 时才算这次导出会跳过的。 */
  disabled_skipped: string[];
}

/** 嵌套对象的键是 snake_case；后端拒绝不认识的键。 */
export interface ModpackExportOptions {
  /** 系统保存对话框给的绝对路径，扩展名 .mrpack。 */
  destination: string;
  name: string;
  version: string;
  summary: string | null;
  extras: ExportExtra[];
  include_disabled: boolean;
}

export interface ModpackExportOutcomeDto {
  path: string;
  name: string;
  version: string;
  bytes: number;
  indexed_files: number;
  override_files: number;
  /** 打包进文件的启用 Mod 的文件名。 */
  bundled_mods: string[];
  /** 实际带上的停用 Mod 数。 */
  disabled_mods: number;
  skipped: string[];
}

/** 错误码 modpack_export_unsupported 的 detail.reason。 */
export type ExportBlockReason = "version_unknown" | "loader_unsupported" | "loader_version_unknown" | "multiple_loaders" | "incomplete";

/** 只读、不占实例：Mod 走 Modrinth 索引还是打包进文件、各额外项的文件数与体积。实例不能导出时报 modpack_export_unsupported。 */
export const previewModpackExport = (id: string): Promise<ModpackExportPreviewDto> => invoke<ModpackExportPreviewDto>("preview_modpack_export", { id });

/**
 * 长任务：把实例导出为 .mrpack。后端按此刻的盘面重新规划，不信任前端带回的清单；占实例的「改动中」，
 * 与游戏运行、存档备份、装 Mod 兼容。extras 含 saves 时要等存档安定：实例在启动、运行、备份或恢复，存档正被
 * 装数据包，或共用存档的实例有这些事时报 instance_busy。先写到同目录的临时文件、回读校验通过后才换到
 * destination，失败或取消不留文件。
 */
export const exportModpack = (taskId: string, gameDir: string, id: string, options: ModpackExportOptions): Promise<ModpackExportOutcomeDto> =>
  invoke<ModpackExportOutcomeDto>("export_modpack", { taskId, gameDir, id, options });

