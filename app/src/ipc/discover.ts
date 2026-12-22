// 发现：跨 Modrinth / CurseForge 聚合搜索、工程详情，把平台上的 Mod 与资源装进实例。

import type { Platform } from "../domain/types";
import { invoke } from "./bridge";
import type { ModLoader, ModVersionInfo, SkipNoteDto } from "./mods";

// 版本视图在 Mod 管理与发现两侧是同一个后端类型，只在 mods 定义一份，免得两边字段漂移。
export type { DependencyKind, ModDependency, ModVersionInfo, ReleaseChannel } from "./mods";

export type PlatformId = Platform;
/** world 是地图：下载后导入成存档，只有 CurseForge 有；搜全部类型时不含它，要单独选。 */
export type ResourceType = "mod" | "modpack" | "resource_pack" | "shader" | "data_pack" | "plugin" | "world";
/** 发现页能搜的类型。 */
export type DiscoverableType = Exclude<ResourceType, "plugin">;
/** 能作为单个文件装进实例的类型（整合包走 installModpack）。 */
export type InstallableResourceType = "mod" | "resource_pack" | "shader" | "data_pack" | "world";
export type SortField = "relevance" | "downloads" | "follows" | "newest" | "updated";
/** 某平台没参与本次搜索的原因：只搜了另一个平台 / 没有 CurseForge API key / 该分类在 CurseForge 没有对应。 */
export type SkipReason = "filtered" | "key_missing" | "category_unmapped";
export type BodyFormat = "markdown" | "html";

/** 中文名对照表里的条目种类：MC 百科的模组条目与整合包条目。 */
export type ZhKind = "mod" | "modpack";

/** 挂在搜索卡与详情上的中文名，来自内置的 MC 百科中文名对照表。 */
export interface ZhName {
  kind: ZhKind;
  mcmod_id: number;
  /** 主中文名。 */
  zh: string;
  /** 英文名；对照表里没有时为 null。 */
  en: string | null;
  /** MC 百科条目页。 */
  mcmod_url: string;
}

/** 中文查询的一个候选条目。 */
export interface ZhCandidate {
  kind: ZhKind;
  mcmod_id: number;
  zh: string;
  en: string | null;
}

/** 中文查询实际怎么处理的：按第 1 名改写 / 按指定候选改写 / 按原文 / 对照表里没有匹配、按原文。 */
export type ZhOutcome = "auto" | "picked" | "raw" | "no_match";

/** 中文查询的改写情况。 */
export interface ZhQuery {
  /** 用户输入的原文。 */
  input: string;
  /** 实际发给两个平台的关键词；没有改写时等于 input。 */
  sent: string;
  outcome: ZhOutcome;
  /** 本次按它搜的候选；raw 与 no_match 时为 null。 */
  used: ZhCandidate | null;
  /** 其余候选，按名次排列，最多 5 个，不含 used。 */
  others: ZhCandidate[];
}

/** 对中文查询的选择：按第 1 名改写、按原文、按指定候选改写。翻页时原样带上。 */
export type ZhChoice = "auto" | "raw" | `pick:${ZhKind}:${number}`;

/** 合并卡里某一个平台的那份工程。 */
export interface HitSource {
  platform: PlatformId;
  project_id: string;
  slug: string | null;
  page_url: string | null;
  downloads: number;
  follows: number | null;
}

/** 一张搜索卡。两个平台上标题与作者一致的同一工程合并成一张：顶层字段取 Modrinth 那份，下载量相加，`sources` 列出各平台。 */
export interface SearchEntry {
  platform: PlatformId;
  project_id: string;
  slug: string | null;
  title: string;
  description: string;
  author: string | null;
  downloads: number;
  follows: number | null;
  icon_url: string | null;
  gallery_url: string | null;
  /** 主色的色相 0..360；平台没给主色时为 null。 */
  hue: number | null;
  categories: string[];
  loaders: ModLoader[];
  resource_type: ResourceType;
  date_modified: string | null;
  page_url: string | null;
  sources: HitSource[];
  /** 中文名；对照表里没有这个工程时为 null。 */
  zh_name: ZhName | null;
}

export interface PlatformCursor {
  offset: number;
  exhausted: boolean;
  total: number | null;
  absorbed: string[];
}

/** 翻页游标：原样回传上一页的 next_cursor，前端不解读内容。 */
export interface SearchCursor {
  modrinth: PlatformCursor;
  curseforge: PlatformCursor;
}

export interface SkippedPlatform {
  platform: PlatformId;
  reason: SkipReason;
  /** category_unmapped 时是这个平台没有对应的那几个分类键，按查询里的顺序；其余原因为空。 */
  categories: string[];
}

export interface SearchResultDto {
  hits: SearchEntry[];
  /** 参与平台报告的总数之和（合并前计数，界面写「约」）。 */
  total: number;
  /** 部分平台失败时，其余平台的结果照常返回，失败原因在这里：码、正文与细节同命令错误。 */
  errors: { platform: PlatformId; code: string; message: string; detail?: unknown }[];
  skipped: SkippedPlatform[];
  /** 下一页游标；null 表示到底。 */
  next_cursor: SearchCursor | null;
  /** 中文查询的改写情况；查询不含汉字或资源类型不适用（资源包、光影）时为 null。 */
  zh_query: ZhQuery | null;
}

export interface SearchArgs {
  /** 关键词；null 或空白表示不按关键词筛。 */
  query: string | null;
  /** 空数组表示全部可搜类型。 */
  resourceTypes: DiscoverableType[];
  /** 分类键（Modrinth 的分类名，小写字母、数字与连字符），几个之间为「与」；空数组表示不限。 */
  categories: string[];
  /** 只搜一个平台；null 表示两个都搜。 */
  platform: PlatformId | null;
  loaders: ModLoader[];
  gameVersions: string[];
  sort: SortField;
  /** 1..=50。 */
  limit: number;
  /** 首页传 null。 */
  cursor: SearchCursor | null;
  /** 对中文查询的选择；查询不含汉字时后端不看它。 */
  zh: ZhChoice;
}

/** 详情页「必需前置」里的一项。 */
export interface DependencyProject {
  platform: PlatformId;
  project_id: string;
  title: string;
  icon_url: string | null;
  author: string | null;
  latest_version: string | null;
}

export interface ProjectDetail {
  platform: PlatformId;
  project_id: string;
  slug: string | null;
  title: string;
  summary: string;
  /** 介绍正文：Modrinth 为 Markdown，CurseForge 为 HTML，见 body_format。 */
  body: string;
  body_format: BodyFormat;
  author: string | null;
  downloads: number;
  follows: number | null;
  icon_url: string | null;
  gallery: string[];
  hue: number | null;
  categories: string[];
  resource_type: ResourceType;
  loaders: ModLoader[];
  game_versions: string[];
  date_published: string | null;
  date_modified: string | null;
  page_url: string | null;
  source_url: string | null;
  issues_url: string | null;
  wiki_url: string | null;
  latest_version: ModVersionInfo | null;
  dependencies: DependencyProject[];
  /** CurseForge 作者禁止第三方分发时为 false：只能去网页下载。 */
  distribution_allowed: boolean;
  /** 中文名；对照表里没有这个工程时为 null。 */
  zh_name: ZhName | null;
}

export interface ModInstallOutcomeDto {
  file_name: string;
  path: string;
  platform: PlatformId;
  /** 这个版本要的必需前置里没有照办的。 */
  skipped: SkipNoteDto[];
  /** 计划要装、落盘前认出实例里已有同一个 Mod 而没装的前置（工程标识）；asDependency 的主项自己没装时也在内。 */
  kept: string[];
}

export interface ResourceInstallOutcomeDto {
  /** 落盘的文件名；地图是导入后的存档文件夹名，与已有存档重名时带着序号。 */
  file_name: string;
  path: string;
  platform: PlatformId;
  resource_type: InstallableResourceType;
  /** 数据包装进的存档；其余类型为 null。 */
  world: string | null;
  /** 换下来、已移至回收站的旧文件名；首次安装、没认出旧版本时为空。 */
  replaced: string[];
  /** 新文件此刻在不在用：资源包看启用列表，光影看是不是当前光影；数据包与地图为 null。 */
  active: boolean | null;
}

/**
 * save_resource_file（长任务，由任务队列按命令名调用）的出参：一个版本的主文件另存到玩家选的文件夹。
 * file_name 是落盘的名字，文件夹里已有同名的别的文件时带着序号；已有的就是这个文件时不再下载，名字照旧。
 */
export interface SavedFileDto {
  file_name: string;
  path: string;
}

export interface InstallResourceArgs {
  taskId: string;
  /** 入队那一刻的游戏目录：当前目录已经不是它时后端以 game_dir_changed 拒绝，什么都不动。 */
  gameDir: string;
  versionId: string;
  resourceType: InstallableResourceType;
  /** 数据包必须给出存档目录名，其余类型必须为 null。 */
  world: string | null;
  platform: PlatformId;
  projectId: string;
  /** Modrinth 版本 id / CurseForge 文件 id。 */
  fileVersionId: string;
}

export const searchResources = (args: SearchArgs): Promise<SearchResultDto> =>
  invoke<SearchResultDto>("search_resources", { ...args });

export const projectDetail = (platform: PlatformId, projectId: string): Promise<ProjectDetail> =>
  invoke<ProjectDetail>("project_detail", { platform, projectId });

/**
 * 长任务：进度经 core-event 推送并带 task_id，可用 cancelTask(taskId) 取消。gameDir 是入队那一刻的游戏目录，当前目录已经不是它时
 * 以 game_dir_changed 拒绝、什么都不动。作为组合任务的一项调用时 step 给第几项（从 0 计），后端把它标在这次调用的每条事件上；
 * 单独调用不给。主项或要补的前置不是 .jar 时以 mod_file_unsupported 拒绝（见 ipc/mods 的 MOD_FILE_UNSUPPORTED_ERROR_CODE）。
 * asDependency 为 true 时它是安装计划带进来的前置：实例里已有同一个 Mod 就保留原来那份，写进出参的 kept；否则照旧换掉旧文件。
 */
export const installMod = (
  taskId: string,
  gameDir: string,
  versionId: string,
  platform: PlatformId,
  projectId: string,
  modVersionId: string,
  step?: number,
  asDependency?: boolean,
): Promise<ModInstallOutcomeDto> =>
  invoke<ModInstallOutcomeDto>("install_mod", { taskId, gameDir, versionId, platform, projectId, modVersionId, step, asDependency });

/**
 * 长任务：资源包进 resourcepacks/，光影进 shaderpacks/，数据包进 saves/<存档>/datapacks/，地图导入成 saves/ 下的新存档。Mod 不走这里（报 invalid_argument），用 installMod。
 * 目录里认得出同一工程的旧版本时换掉它，这时本实例或共用工作目录的实例开着游戏报 instance_busy；只新增时不限制。
 */
export const installResource = (args: InstallResourceArgs): Promise<ResourceInstallOutcomeDto> =>
  invoke<ResourceInstallOutcomeDto>("install_resource", { ...args });
