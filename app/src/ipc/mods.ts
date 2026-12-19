// 实例内的 Mod：列表、启停、移除、更新检查与更新；下载页的版本列表、落位矩阵与安装计划；新实例的开局 Mod。
// 字段名与后端 DTO 的 serde 名一致（snake_case），入参键为 camelCase。

import { invoke } from "./bridge";
import type { BodyFormat, InstallableResourceType, PlatformId } from "./discover";
import { isIpcError } from "./errors";

export type ModLoader = "fabric" | "quilt" | "forge" | "neoforge" | "liteloader";

/** 改动 mods 目录时文件正被占用（游戏运行中）的错误码；`detail.path` 为被占用的文件。 */
export const MOD_FILE_BUSY_ERROR_CODE = "mod_file_busy";

export function isModFileBusy(error: unknown): boolean {
  return isIpcError(error) && error.code === MOD_FILE_BUSY_ERROR_CODE;
}

/**
 * 装或更新 Mod 时，平台给的主项或前置文件不是 .jar（.litemod、.zip 之类）的错误码：这一版只支持 .jar 格式的 Mod，装进去
 * 列表里看不见、也启停不了，所以下载之前整份拒绝。`detail.platform`、`detail.file_name` 是哪个平台的哪个文件。
 */
export const MOD_FILE_UNSUPPORTED_ERROR_CODE = "mod_file_unsupported";

export type MetadataFormat = "fabric" | "quilt_mod_json" | "forge_toml" | "neo_forge_toml";

export interface ModMetadata {
  mod_id: string;
  name: string | null;
  version: string | null;
  description: string | null;
  authors: string[];
  /** 声明的依赖 mod id（含 minecraft / fabricloader 这类平台伪 mod，原样列出）。 */
  depends: string[];
  /** 声明支持的 MC 版本约束原文。 */
  minecraft_version: string | null;
  /** jar 内的图标条目路径。 */
  icon: string | null;
  loader: ModLoader;
  format: MetadataFormat;
  /** Forge / NeoForge 描述文件头声明的语言加载器（如 kotlinforforge）。加载器自带的不输出，Fabric、Quilt 没有这一项。 */
  language_loader?: string;
}

/**
 * 检查更新时对这个 Mod 的处理：ignored 不检查；pinned 只报不晚于锁定版本发布的候选。
 * 键名与后端核心类型的 serde 名一致，list_mods 给出的值可以原样传回 set_mod_update_hold。
 */
export type UpdateHold = { kind: "ignored" } | { kind: "pinned"; version_id: string };

/** 已装 Mod 在卷宗里的平台来源。 */
export interface ModSource {
  platform: PlatformId;
  project_id: string;
  version_id: string;
  version_number: string | null;
  title: string | null;
  /** 作为谁的前置被带进来的（project_id）；玩家主动装的为 null。 */
  dependency_of: string | null;
  /** 装进实例的时刻，UNIX 秒；更新与回滚沿用原值。 */
  installed_at: number;
  /** 没设置为 null：照常检查更新。 */
  update_hold: UpdateHold | null;
}

export interface InstalledMod {
  path: string;
  /** 磁盘上的文件名，禁用态带 `.disabled` 后缀。 */
  file_name: string;
  enabled: boolean;
  size: number;
  /** 文件修改时刻，UNIX 毫秒。 */
  modified_ms: number;
  metadata: ModMetadata | null;
  /** 平台给的工程图标；来源不明或平台没给为 null。 */
  icon_url: string | null;
  /** 来源不明（手动放进来、还没被识别）为 null。 */
  source: ModSource | null;
}

export type ReleaseChannel = "release" | "beta" | "alpha";
export type DependencyKind = "required" | "optional" | "incompatible" | "embedded" | "tool";

export interface ModDependency {
  project_id: string | null;
  version_id: string | null;
  kind: DependencyKind;
}

export interface ModVersionInfo {
  version_id: string;
  project_id: string;
  platform: PlatformId;
  name: string;
  version_number: string;
  release_channel: ReleaseChannel;
  game_versions: string[];
  loaders: ModLoader[];
  file_name: string;
  file_size: number | null;
  sha1: string | null;
  download_url: string | null;
  /** ISO 8601；平台没给为空串。 */
  date_published: string;
  dependencies: ModDependency[];
}

export interface UpdateCandidate {
  /** 启用态文件名（磁盘上可能多一个 `.disabled`）。 */
  file_name: string;
  title: string | null;
  current_version_id: string;
  current_version_number: string | null;
  latest: ModVersionInfo;
}

/** 一次检查更新的结果。 */
export interface ModUpdatesDto {
  /**
   * 这次查过的 Mod 文件（启用态文件名，按字典序）：检查那一刻 mods 目录里的，认不出来源、忽略更新、受签名整合包管的也在里面；
   * 检查之后才放进来的不在。实例没有 Mod 加载器或认不出游戏版本时为空。
   */
  checked: string[];
  /** 可更新项，按文件名排。 */
  candidates: UpdateCandidate[];
}

/**
 * 一条前置没有照办的说明：种类加参数，句子由 copy/dep-notes 按界面语言写。project 是工程标题，平台没给出标题时是工程标识；为 null 的是
 * 声明里没有工程标识。file_name 是声明它的那个文件。requirer_changed 只出自补装前置：name 在动手之前已更换版本或已移除。
 * kept_existing 只出自安装与更新的结果，安装计划里没有：落盘前才认出实例里已有它，与 file_name 指定的版本比不出新旧。
 */
export type SkipNoteDto =
  | { kind: "missing_project_id"; file_name: string }
  | { kind: "pinned_gone"; project: string; version_id: string }
  | { kind: "no_compatible_version"; project: string }
  | { kind: "project_gone"; project: string }
  | { kind: "held_back"; project: string; file_name: string }
  | { kind: "pin_older_than_installed"; project: string; file_name: string }
  | { kind: "kept_existing"; project: string; file_name: string }
  | { kind: "pin_incompatible"; project: string; file_name: string }
  | { kind: "optional" }
  | { kind: "incompatible"; file_name: string; project: string | null }
  | { kind: "embedded"; file_name: string; project: string | null }
  | { kind: "tool"; project: string | null }
  | { kind: "requirer_changed"; name: string };

export interface ModUpdateOutcomeDto {
  file_name: string;
  path: string;
  platform: PlatformId;
  /** 新版本要的必需前置里没有照办的（被保留、已下架、没有适配版本）。更新不走确认计划，只有这里说得上。 */
  skipped: SkipNoteDto[];
}

/** 落位判定对不上或拿不准的原因；句子由 copy/compat-reasons 按界面语言写。 */
export type CompatReasonDto =
  | { kind: "no_mod_loader" }
  /** needed 是这个版本支持的加载器，installed 是实例里装着的。 */
  | { kind: "loader_mismatch"; needed: ModLoader[]; installed: ModLoader[] }
  | { kind: "game_version_mismatch"; mc_version: string }
  | { kind: "no_versions" }
  | { kind: "loaders_unlisted" }
  | { kind: "game_versions_unlisted" }
  | { kind: "instance_version_unknown" };

/** 后端给的兼容判定。 */
export type CompatibilityWire =
  | { kind: "match" }
  /** 平台元数据不全或认不出实例版本：软提示，仍可安装。 */
  | { kind: "unknown"; reason: CompatReasonDto }
  | { kind: "mismatch"; reason: CompatReasonDto };

/** 界面用的兼容判定：reason 已按界面语言写成一句。 */
export type Compatibility = { kind: "match" } | { kind: "unknown"; reason: string } | { kind: "mismatch"; reason: string };

/** 落位矩阵的四态：兼容 / 可能可行 / 已安装 / 不兼容。数组已按这个顺序排好。 */
export type MatchState = "compatible" | "maybe" | "installed" | "incompatible";

/** 已装在实例里的那份。资源包、光影、数据包没有卷宗，后端按盘上文件的文件名与大小对平台版本认出来。 */
export interface InstalledCopy {
  file_name: string;
  version_id: string;
  version_number: string | null;
  /** 数据包装在哪个存档（存档目录名）；其余类型为 null。 */
  world: string | null;
}

export interface InstanceMatch {
  version_id: string;
  mc_version: string | null;
  /** 实例已装加载器的小写名（OptiFine 也照实列出）。 */
  loaders: string[];
  state: MatchState;
  compatibility: Compatibility;
  best_version: ModVersionInfo | null;
  /** 数据包是 world_copies 的第一份。 */
  installed: InstalledCopy | null;
  /**
   * 只在数据包的矩阵里给出：各存档里认出的那一份，按存档文件夹名排序，哪个存档都没装时为空数组；其他资源类型为 null。
   */
  world_copies: InstalledCopy[] | null;
  /** 只在光影的矩阵里给出：实例能不能加载光影（版本带着 OptiFine，或启用着 Iris、Oculus、OptiFabric）；其他资源类型为 null。 */
  shader_loader: boolean | null;
  /**
   * 只在 Modrinth 上 Mod 的矩阵里给出：原生构建一份都用不上、实例能经 Sinytra Connector 跑这个工程的 Fabric 构建时非 null，
   * 其余为 null。非 null 时 state 与 compatibility 仍按原生给（通常是 incompatible，已装时是 installed），best_version 为 null；
   * 经不经桥接由玩家在界面上选。
   */
  bridge: BridgeMatch | null;
}

/** 后端给的落位矩阵的一行，兼容判定的原因还是种类与参数。 */
export type InstanceMatchWire = Omit<InstanceMatch, "compatibility"> & { compatibility: CompatibilityWire };

/** 经 Sinytra Connector 能装的 Fabric 构建。主项是 Fabric 构建、实例是 Forge 或 NeoForge 时，安装计划自带 Connector 与 Forgified Fabric API。 */
export interface BridgeMatch {
  /** 经桥接要装的版本：指定了版本时就是它，否则是该实例下最合适的 Fabric 构建。 */
  version: ModVersionInfo;
  /** 实例里启用着 Connector：玩家已经在这个实例上用着桥接，不必再问。 */
  connector_installed: boolean;
}

export interface PlannedItem {
  version: ModVersionInfo;
  title: string | null;
  icon_url: string | null;
  /** 因谁被带进来（project_id）；玩家选的主项为 null。 */
  required_by: string | null;
  /** 已装在实例里，本次跳过下载。 */
  already_satisfied: boolean;
  /**
   * 只出现在已满足的前置上：实例里装着的这一版在平台上已经找不到（下架或删除）。version 只由卷宗拼出，
   * 版本 id、工程、平台、文件名与版本号可信，平台才有的字段为空，它的前置也没有展开。
   */
  delisted?: true;
  /** 作者指定的版本比实例里那份新、安装时要换掉的旧文件；没有要换的不出现。没有它的前置安装时不动实例里已有的同一个 Mod。 */
  replaces?: string;
}

/** 计划里某一项声明的可选前置：实例里还没有，装不装由玩家定。 */
export interface OptionalDependency {
  /** 工程标识；勾选后原样传回 planInstall。 */
  project_id: string;
  /** 工程标题；平台没返回为 null。 */
  title: string | null;
  /** 声明它的计划项（project_id）。 */
  declared_by: string;
}

export interface InstallPlan {
  /** items[0] 恒为玩家选的主项，其余为必需前置与玩家勾选的可选前置。 */
  items: PlannedItem[];
  /** 计划里各项声明的可选前置，按声明顺序、按工程去重；勾选了的同时出现在 items 里，没有可用版本时说明在 skipped。 */
  optional: OptionalDependency[];
  /** 跳过的依赖。 */
  skipped: SkipNoteDto[];
}

export const listMods = (versionId: string): Promise<InstalledMod[]> => invoke<InstalledMod[]>("list_mods", { versionId });

/** 返回改名后的磁盘绝对路径。 */
export const setModEnabled = (versionId: string, fileName: string, enabled: boolean): Promise<string> =>
  invoke<string>("set_mod_enabled", { versionId, fileName, enabled });

/** 移除一个 Mod 文件；变更历史里记一条移除事件。 */
export const removeMod = (versionId: string, fileName: string): Promise<void> => invoke<void>("remove_mod", { versionId, fileName });

/**
 * 可更新的 Mod，连同查过哪些文件。忽略更新的 Mod 不在 candidates 里；锁定版本的不报晚于锁定版本的候选；按当前版本的发布通道过滤：
 * 正式版只报正式版，测试版报正式版或测试版，预览版三种都报。
 *
 * gameDir 只有重试「全部更新」前的预检传，是那个任务入队时的游戏目录：当前目录已经不是它时后端报 game_dir_changed，
 * 不去查新目录里的同名实例。Mod 页的检查更新不传，查当前目录。
 */
export const checkUpdates = (versionId: string, gameDir?: string): Promise<ModUpdatesDto> =>
  invoke<ModUpdatesDto>("check_updates", gameDir === undefined ? { versionId } : { versionId, gameDir });

/** 批量启停里一个文件的结果：成功给改名后的路径，失败给这一项的命令错误，其余文件不受影响。 */
export type ModToggleResult =
  | { status: "ok"; file_name: string; path: string }
  | { status: "error"; file_name: string; error: { code: string; message: string; detail?: unknown } };

/** 批量启用或停用；结果与入参逐项对应、顺序一致。整次调用只在实例解析与互斥失败时拒绝。 */
export const setModsEnabled = (versionId: string, fileNames: readonly string[], enabled: boolean): Promise<ModToggleResult[]> =>
  invoke<ModToggleResult[]>("set_mods_enabled", { versionId, fileNames, enabled });

/** 添加本地 jar 时一个文件的结果：成功给落盘的文件名，失败给这一项的命令错误，其余文件不受影响。 */
export type LocalModResult =
  | { status: "ok"; source: string; file_name: string }
  | { status: "error"; source: string; error: { code: string; message: string; detail?: unknown } };

/**
 * 把本地 jar 复制进实例的 mods 目录，结果与入参逐项对应、顺序一致。重名、同一个 Mod 已装、不是 jar 只拒那一项
 * （local_mod_refused，detail.reason 写明是哪一种）；整次调用只在实例解析与互斥失败时拒绝。
 */
export const addLocalMods = (versionId: string, paths: readonly string[]): Promise<LocalModResult[]> =>
  invoke<LocalModResult[]>("add_local_mods", { versionId, paths });

/** 改写卷宗里这个 Mod 的更新检查设置；hold 为 null 表示恢复检查更新。只改记录不碰文件，游戏运行中也可用。 */
export const setModUpdateHold = (versionId: string, fileName: string, hold: UpdateHold | null): Promise<void> =>
  invoke<void>("set_mod_update_hold", { versionId, fileName, hold });

/** 某个平台版本的更新日志。 */
export interface ModChangelog {
  version_id: string;
  /** Modrinth 为 markdown，CurseForge 为 html。 */
  format: BodyFormat;
  /** 平台没写（空或纯空白）为 null。 */
  body: string | null;
}

/** 取这个 Mod 某个平台版本的更新日志：只读，不占实例；按卷宗里的平台与工程去问。 */
export const modUpdateChangelog = (versionId: string, fileName: string, modVersionId: string): Promise<ModChangelog> =>
  invoke<ModChangelog>("mod_update_changelog", { versionId, fileName, modVersionId });

/**
 * 长任务：进度经 core-event 推送并带 task_id，可用 cancelTask(taskId) 取消。旧文件留作 `.old` 备份，可在变更历史里回滚。
 * gameDir 是入队那一刻的游戏目录，当前目录已经不是它时以 game_dir_changed 拒绝、什么都不动。新版本或它要补的前置不是 .jar
 * 时以 MOD_FILE_UNSUPPORTED_ERROR_CODE 拒绝，一个文件都不下。
 * 作为组合任务的一项调用时 step 给第几项（从 0 计），后端把它标在这次调用的每条事件上；此时 fileName 已不在 mods 目录里（随前面
 * 某个 Mod 的更新一并换掉，或已移除）就跳过这一项，返回 null。单独调用不给 step，文件不在就报错。
 */
export function updateMod(taskId: string, gameDir: string, versionId: string, fileName: string, modVersionId: string): Promise<ModUpdateOutcomeDto>;
export function updateMod(taskId: string, gameDir: string, versionId: string, fileName: string, modVersionId: string, step: number): Promise<ModUpdateOutcomeDto | null>;
export function updateMod(taskId: string, gameDir: string, versionId: string, fileName: string, modVersionId: string, step?: number): Promise<ModUpdateOutcomeDto | null> {
  return invoke<ModUpdateOutcomeDto | null>("update_mod", { taskId, gameDir, versionId, fileName, modVersionId, step });
}

/** 某工程的版本列表。 */
export interface ModVersionList {
  /** 发布时间倒序。 */
  versions: ModVersionInfo[];
  /** CurseForge 上文件太多、只翻到了页数上限（500 个文件）：更老的版本不在列表里，界面应说明列表不全。 */
  truncated: boolean;
}

/**
 * 工程的可用版本（发布时间倒序），连同列表是否截断；两个过滤维度传空数组表示不过滤。给了 resourceType 时只留能当这种资源
 * 装进实例的版本：平台标明是别种资源的不列（与落位矩阵挑版本同一口径），没标种类的照列；null 为不按种类筛（整合包）。
 */
export const modVersionList = (
  platform: PlatformId,
  projectId: string,
  gameVersions: string[],
  loaders: ModLoader[],
  resourceType: InstallableResourceType | null,
): Promise<ModVersionList> => invoke<ModVersionList>("list_mod_versions", { platform, projectId, gameVersions, loaders, resourceType });

/**
 * 工程对全部已装实例的落位矩阵；给出 modVersionId 时只按这个版本判定。
 * resourceType 决定判定口径：Mod 看加载器与游戏版本，资源包、光影、数据包只看游戏版本。
 */
export const matchInstances = (
  platform: PlatformId,
  projectId: string,
  resourceType: InstallableResourceType,
  modVersionId: string | null,
): Promise<InstanceMatchWire[]> => invoke<InstanceMatchWire[]>("match_instances", { platform, projectId, resourceType, modVersionId });

/** 实例里一个已装 Mod 的平台来源。 */
export interface InstalledSource {
  platform: PlatformId;
  project_id: string;
}

/** 一个实例里已装 Mod 的平台来源；读不出卷宗或 mods 目录时带上命令错误的形状，其余实例不受影响。 */
export type InstanceSources =
  | { status: "ready"; version_id: string; sources: InstalledSource[] }
  | { status: "error"; version_id: string; error: { code: string; message: string; detail?: unknown } };

/**
 * 全部实例已装 Mod 的平台来源，一次取齐，按实例 id 排序（发现页的「已装入 n 个实例」）。
 * 卷宗与 mods 目录 join，禁用态也算；只读文件名，不打开 jar、不联网。
 */
export const installedSources = (): Promise<InstanceSources[]> => invoke<InstanceSources[]>("installed_sources");

/** optional 是玩家勾选的可选前置（工程标识），与必需前置一样解析进计划；不在这份计划的可选前置里的标识不起作用。 */
export const planInstall = (versionId: string, platform: PlatformId, projectId: string, modVersionId: string, optional: readonly string[]): Promise<InstallPlan> =>
  invoke<InstallPlan>("plan_install", { versionId, platform, projectId, modVersionId, optional });

// ---------------------------------------------------------------- 开局 Mod

/** 开局表里的分组：加载器的 API（Fabric API / QFAPI）与性能优化组合。 */
export type StarterGroup = "api" | "performance";
/** no_version：这个游戏版本与加载器下没有能用的版本；not_found：平台上已经没有这个工程（内置表过时）。 */
export type StarterMissingReason = "no_version" | "not_found";
/** 开局表按加载器分组；LiteLoader 没有开局表，以 invalid_argument（detail.reason 为 unsupported）拒绝。 */
export type StarterLoader = "fabric" | "quilt" | "forge" | "neoforge";

export interface StarterModDto {
  group: StarterGroup;
  /** Modrinth 工程 id。 */
  project_id: string;
  name: string;
  /** 挑出的版本：与实例完全匹配的版本里，按正式版、测试版、内测版的顺序取最好那一档里最新的。 */
  version: ModVersionInfo;
}

export interface StarterMissingDto {
  group: StarterGroup;
  project_id: string;
  name: string;
  reason: StarterMissingReason;
}

export interface StarterModsDto {
  loader: StarterLoader;
  mc_version: string;
  /** available 与 missing 都按开局表的顺序（API 在前）。 */
  available: StarterModDto[];
  missing: StarterMissingDto[];
}

/**
 * 某加载器与游戏版本下开局表里能装的项与缺的项，只查 Modrinth。某项没有这个版本时进 missing，不报错；
 * 断网、超时这类失败让整次调用失败，不给半张表。参数问题报 invalid_argument：未知加载器 detail.reason 为 unknown，
 * LiteLoader 为 unsupported，游戏版本去掉首尾空白后为空时 detail.field 为 mc_version、reason 为 empty。
 */
export const starterMods = (loader: StarterLoader, mcVersion: string): Promise<StarterModsDto> => invoke<StarterModsDto>("starter_mods", { loader, mcVersion });

// ---------------------------------------------------------------- 依赖体检与补装

/** 依赖体检的一项问题。文件名都是 mods 目录里的磁盘文件名（停用态带 .disabled）。 */
export type DependencyIssue =
  /** 已启用的 Mod 需要的前置没有任何已启用的文件提供；disabled_providers 是能提供它、但已停用的文件。 */
  | { kind: "missing"; id: string; required_by: string[]; disabled_providers: string[] }
  /** 约束与版本都读得懂且判定不满足。version 是约束原文，found 是 provider 的版本。 */
  | { kind: "version_unsatisfied"; id: string; version: string; found: string; provider: string; required_by: string }
  /** 同一个 id 由两个及以上已启用的文件在顶层提供。 */
  | { kind: "duplicate"; id: string; files: string[] };

export interface ModDependencyNode {
  file_name: string;
  enabled: boolean;
  /** 没有可识别元数据为 null，不参与依赖关系。 */
  mod_id: string | null;
  /** 它的必需前置由哪些已装文件提供（启用与停用都算）。 */
  requires: string[];
  /** 哪些已装文件（启用与停用都算）以它为必需前置。 */
  required_by: string[];
  /** 卷宗记为被谁带入的前置（project_id）；玩家主动装的与本地文件为 null。 */
  dependency_of: string | null;
}

export interface ModDependencyReport {
  /** 与 list_mods 同序。 */
  nodes: ModDependencyNode[];
  /** 缺前置在前，版本不符其次，重复在后。 */
  issues: DependencyIssue[];
  /** 孤儿前置：卷宗记为被带入、此刻没有任何已装文件以它为前置的文件名。 */
  orphans: string[];
}

/** 只读本地：重扫 mods 目录（走元数据缓存）并读卷宗，不联网、不占实例。 */
export const modDependencyReport = (versionId: string): Promise<ModDependencyReport> =>
  invoke<ModDependencyReport>("mod_dependency_report", { versionId });

/** 补装时要按当前版本补一次前置（installMissingDependencies）的要求方：它的当前版本已装，计划里只剩它缺的必需前置。 */
export interface RepairTarget {
  platform: PlatformId;
  project_id: string;
  version_id: string;
  file_name: string;
  title: string | null;
  /** 它要补的前置的下载总量；有一项平台没给大小时为 null。 */
  download_bytes: number | null;
}

/**
 * 无法自动补装的原因：local_dependent 要求方没有平台来源；not_declared 要求方的平台版本没有声明这个前置；
 * version_gone 要求方当前版本在平台上已不存在；curseforge_key_missing 没有 CurseForge API key。
 */
export type UnresolvedReason = "local_dependent" | "not_declared" | "version_gone" | "curseforge_key_missing";

export interface UnresolvedRequirement {
  id: string;
  required_by: string[];
  reason: UnresolvedReason;
}

export interface DependencyRepairPlan {
  targets: RepairTarget[];
  /** 将要安装的前置，按工程去重；required_by 是带它进来的要求方工程。 */
  items: PlannedItem[];
  /** 各计划里没有照办的必需前置说明，去重。 */
  skipped: SkipNoteDto[];
  unresolved: UnresolvedRequirement[];
}

/** 联网：对每个缺前置的要求方按它当前版本算一次安装计划。只读，不占实例。 */
export const planDependencyRepair = (versionId: string): Promise<DependencyRepairPlan> =>
  invoke<DependencyRepairPlan>("plan_dependency_repair", { versionId });

export interface MissingDependenciesOutcomeDto {
  /** 没有照办的必需前置；要求方在补装前已被更新或移除时只有说明这件事的一条。 */
  skipped: SkipNoteDto[];
}

/**
 * 长任务，「安装缺少的前置」组合任务的一项：按要求方在补装计划里的平台版本补它缺的必需前置，主项不动。这一版此刻已不在实例里
 * （之后被更新或移除）时什么都不装，只在 skipped 里说明，不会把它降回计划时的版本或重新装回来。gameDir 与 step 的口径同 updateMod。
 */
export const installMissingDependencies = (
  taskId: string,
  gameDir: string,
  versionId: string,
  platform: PlatformId,
  projectId: string,
  modVersionId: string,
  step: number,
): Promise<MissingDependenciesOutcomeDto> =>
  invoke<MissingDependenciesOutcomeDto>("install_missing_dependencies", { taskId, gameDir, versionId, platform, projectId, modVersionId, step });
