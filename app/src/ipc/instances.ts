// 实例：列表、设置、内容、侧栏固定、新建、补全、删除、改名、打开文件夹、新实例的默认设置，以及新建页要的版本清单、
// 加载器版本、所需 Java 与下载体积。
//
// 会改动实例目录的命令（新建、整合包导入、补全、改名、删除，以及装、删、启停、更新、回滚 Mod 与装资源）
// 在实例正忙时以 instance_busy 拒绝，detail.activity 指出正在做的事（Mod 与资源的改动彼此、与运行中的
// 游戏可以并行，记为 modifying；备份、恢复、导出存档记为 backing_up，只与 modifying、inherited 并行；复制实例记为
// cloning，只与另一份复制、inherited 并行；升级游戏版本与回滚升级记为 upgrading，与一切互斥）；被别的实例经 inheritsFrom
// 依赖时以 instance_has_dependents 拒绝。参数类问题一律是
// invalid_argument，detail.field 指出哪一项：名称问题带 detail.rule（见 NameRule），侧栏固定带
// detail.reason（too_many / duplicate / not_found）与 detail.id。

import type { FailureReasonDto, MoveFollowUpReasonDto, StampProblemDto } from "./backend-reasons";
import { invoke } from "./bridge";
import type { PlatformId } from "./discover";
import { isIpcError } from "./errors";
import type { UpdateChannel } from "./system";

export type LoaderChoice = "fabric" | "quilt" | "forge" | "neoforge";
export const LOADER_CHOICES: readonly LoaderChoice[] = ["fabric", "quilt", "forge", "neoforge"];

/** 已装实例里能探测到的加载器，比可安装的多两种。 */
export type DetectedLoaderKind = LoaderChoice | "optifine" | "liteloader";

/**
 * 实例此刻在做的事。inherited：别的实例正以它为基底（在那个实例的 inheritsFrom 链上），那个实例启动到游戏退出、
 * 补全、导入整合包或移到其他游戏目录期间，这个实例的启动、删除、改名、补全以 instance_busy 拒绝，detail.used_by 是正在用它的实例。
 * moving：正在移到其他游戏目录，与一切互斥。cloning：正在整份复制实例目录，只与另一份复制、inherited 并行。
 * upgrading：正在升级游戏版本或回滚升级，与一切互斥。
 */
export type InstanceActivity = "installing" | "repairing" | "renaming" | "deleting" | "launching" | "running" | "modifying" | "inherited" | "backing_up" | "moving" | "cloning" | "upgrading";

export interface LoaderDto {
  kind: DetectedLoaderKind;
  version: string | null;
}

/** 未完成标记里记下的安装内容。 */
export interface InstallSpecDto {
  mc_version: string;
  loader: LoaderChoice | null;
  loader_version: string | null;
  /** 一起安装的 OptiFine 版本号（如 HD_U_I6），没装时为 null。 */
  optifine: string | null;
}

/** 实例的未完成状态：新建或补全中断、失败、被取消。 */
export interface IncompleteDto {
  /** install：新建没装完；repair：补全没做完；modpack：整合包没导入完（补全补不回来）；unknown：标记文件读不出来。 */
  kind: "install" | "repair" | "modpack" | "unknown";
  /** pending：进行中，或启动器在进行中被关掉了。 */
  outcome: "pending" | "failed" | "cancelled" | "unknown";
  started_at: number | null;
  spec: InstallSpecDto | null;
  /** 失败原因；标记读不出来时 code 为 marker_unreadable，另带是哪个文件、底层给的原因。 */
  error: { code: string; message: string; detail?: FileFaultDetail } | null;
}

/** 一份文件读不出来的细节：path 是哪个文件，cause 是系统或解析器给的原因（后端中文原文里不含中文的那一层）。 */
export interface FileFaultDetail {
  path: string;
  cause: string;
}

/**
 * 版本 JSON 为什么用不了。missing_json：目录里没有与实例同名的版本 JSON；parse：不是合法的 UTF-8 或 JSON；unreadable：读盘出错。
 * message 是后端的中文原文，cause 见 FileFaultDetail。
 */
export type BrokenReasonDto = { kind: "missing_json" } | { kind: "parse"; message: string; cause: string } | ({ kind: "unreadable"; message: string } & FileFaultDetail);

/**
 * 补全为什么修不好一个 broken 实例（对它发起补全以 instance_failed 报不可补全）。unreadable：版本 JSON 读盘出错（被占用、没有权限、
 * 那个位置是个目录），文件可能完好，这时不论有没有安装记录、未完成标记是不是 install 都修不好；放开占用或修好权限后重新扫描，没有未完成
 * 标记的就恢复，带着标记的扫描不动标记，版本 JSON 读得出来以后还要再修复一次。no_record：版本 JSON 缺失或损坏，又没有安装记录可照着重装；
 * rename_to 只在实例目录里恰有一份名字对不上的版本 JSON、且实例改得成那个名字时非空，改成它就能认出来。unknown_loader：记着当初安装内容的
 * 文件（marker 未完成标记 / record 安装记录）里写的加载器认不出来。modpack：整合包没有导入完（未完成标记是 modpack）。
 */
export type UnrepairableDto =
  | { kind: "unreadable" }
  | { kind: "no_record"; rename_to: string | null }
  | { kind: "unknown_loader"; source: "marker" | "record"; loader: string }
  | { kind: "modpack" };

/**
 * 补全或重新安装加载器被拒的原因（instance_failed 的 detail.reason）。unrepairable 与列表上的 unrepairable、broken_reason 同形状，
 * broken_reason 在判定用不上版本 JSON 时为 null；其余是加载器不能原样装回：external_loader 装着 LiteLoader、叠在其他加载器上、预览版或读不出
 * 版本号的 OptiFine（单独安装的正式版照原样重装），no_loader 没有装
 * 加载器，loader_version、game_version 读不出版本号。loader 是加载器显示名。
 */
export type RepairRefusalDto =
  | { kind: "unrepairable"; unrepairable: UnrepairableDto; broken_reason: BrokenReasonDto | null }
  | { kind: "external_loader"; loader: string }
  | { kind: "no_loader" }
  | { kind: "loader_version"; loader: string }
  | { kind: "game_version" };

/** 补全或重新安装加载器被拒时 instance_failed 的 detail；同一个码的其余失败形状不同，reason 不是对象。 */
export interface RepairRefusedDetail {
  id: string;
  reason: RepairRefusalDto;
}

export const INSTANCE_FAILED_ERROR_CODE = "instance_failed";

/** 实例所来自的整合包。 */
export interface InstanceModpackDto {
  /** 从本地文件导入时为 null。 */
  platform: PlatformId | null;
  project_id: string | null;
  version_id: string | null;
  /** 整合包自己的名字（实例名可以被改成别的）。 */
  name: string;
  version: string | null;
}

export interface QuickPlaySupportDto {
  singleplayer: boolean;
  multiplayer: boolean;
}

export interface InstanceDto {
  id: string;
  /** ready：版本 JSON 可用；broken：缺失或损坏，原因见 broken_reason。只说版本 JSON，安装写到一半时也是 ready：判断能不能用要同时看 incomplete 为空。 */
  status: "ready" | "broken";
  broken_reason: BrokenReasonDto | null;
  /** 只在 broken 且补全会被拒绝时非空；补全修得好的损坏实例与 ready 的实例都为 null。 */
  unrepairable: UnrepairableDto | null;
  /** 原版版本号；识别不出或 broken 时为 null。 */
  mc_version: string | null;
  loaders: LoaderDto[];
  /** release / snapshot / old_beta / old_alpha。 */
  release_type: string | null;
  is_release: boolean;
  /** 需要的 Java 主版本；继承链断了或 broken 时为 null。 */
  java_major: number | null;
  /**
   * 版本能否直接进入存档、直接加入服务器（按版本 JSON 里的启动参数规则判定，沿继承链合并）；
   * 继承链断了或 broken 时为 null。
   */
  quick_play: QuickPlaySupportDto | null;
  /** 工作目录 mods/ 下的 Mod 文件数（.jar 与 .jar.disabled）；broken、设置或工作目录读不出时为 null。 */
  mod_count: number | null;
  /** 工作目录 saves/ 下的存档数（每个文件夹算一个）；何时为 null 同 mod_count。 */
  world_count: number | null;
  /**
   * 工作目录 resourcepacks/ 下的资源包数，口径同读实例内容时列的资源包：文件夹与 .zip 文件（扩展名不分大小写）各算一个，
   * 不读压缩包、不进子目录；何时为 null 同 mod_count。
   */
  resource_pack_count: number | null;
  /** 隔离的生效值（实例覆盖、全局档位与已有数据共同决定）；何时为 null 同 mod_count。 */
  isolated: boolean | null;
  /** 名字是否落在启动时交给 Java 的路径上。是的话改名、复制不收 Java 读不了的字符，不是的话收，界面给提示。 */
  name_on_java_path: boolean;
  description: string | null;
  /** 封面方块 id；null 时按默认规则推导。 */
  cover: string | null;
  /** 封面方块用的玩家图片在材质协议 /cover/ 下的取图键；没设、设置读不出或文件不见了为 null。 */
  cover_image: string | null;
  /** 封面方块图片的主色调（HSL 色相 0-359）；cover_image 为 null、图片太灰或是没记色调的旧版本导入的为 null。 */
  cover_image_hue: number | null;
  /** 卡面背景；设置读不出时为 follow。 */
  background: CoverBackgroundDto;
  /** 卡面背景图片的取图键；何时为 null 同 cover_image。 */
  background_image: string | null;
  /** 实例设置里的最大内存 MB；null 为跟随全局（或设置读不出）。 */
  memory_mb: number | null;
  /** 实例设置里的版本隔离（不是生效值，生效值见 isolated）；设置读不出时为 null。 */
  isolation: IsolationOverride | null;
  /** 实例设置读不出来的原因；此时 description、cover、memory_mb、isolation 为 null。 */
  settings_error: FailureReasonDto | null;
  /** 从整合包导入时记下的整合包；不是整合包实例或记录读不出时为 null。 */
  modpack: InstanceModpackDto | null;
  /** 整合包记录读不出来的原因。 */
  modpack_error: FailureReasonDto | null;
  /** 是否为自托管签名清单订阅的实例（由 .petalfall/pack-sync-signed.json 存在与否决定，无 modpack.json）。 */
  signed_pack?: boolean;
  /** 最近一次崩溃的毫秒时间戳；没崩溃过或记录读不出时为 null。 */
  last_crash_at: number | null;
  /** 崩溃记录读不出来的原因。 */
  last_crash_error: FailureReasonDto | null;
  incomplete: IncompleteDto | null;
  /** 实例目录创建时刻（毫秒时间戳）；文件系统不记录或目录读不出时为 null。 */
  created_at: number | null;
  /** 实例目录或工作目录读不出来的原因；此时 created_at 或 mod_count、world_count、resource_pack_count、isolated 为 null。 */
  dir_error: FailureReasonDto | null;
  /** 有几件事并行时报最值得界面知道的那一件：实例自己的事优先，其次 modifying，最后 inherited。 */
  activity: InstanceActivity | null;
  /** 正以它为基底的实例；有几个时为最早占到的那个（与 instance_busy 报的同一个），没被当作基底时为 null。 */
  used_by: string | null;
  /** 继承链上此刻容不下基底占用的基底（由近及远第一个），形状与这时 instance_busy 的 detail 相同；非空时补全、重新安装加载器会被拒。 */
  base_busy: { id: string; activity: InstanceActivity } | null;
  /** 累计游玩分钟（向下取整）；没玩过为 0，游玩记录读不出时为 null。 */
  playtime_min: number | null;
  /** 上次游玩结束的毫秒时间戳；没玩过或游玩记录读不出时为 null。 */
  last_played_at: number | null;
  /** 游玩记录读不出来的原因。 */
  play_error: FailureReasonDto | null;
}

export type IsolationOverride = "follow_global" | "enabled" | "disabled";

/** follow 跟随外观设置里的默认背景；image 用 background_image 指的玩家图片。 */
export type CoverBackgroundDto = "follow" | "art" | "texture" | "image";

/** 卡面上用玩家图片的位置：背景，或封面方块的面。 */
export type CoverImageSlotDto = "background" | "block";

/** 实例设置。读写同一形状，写入时多出或缺少字段都会被拒绝。 */
export interface InstanceSettingsDto {
  description: string | null;
  /** 封面方块 id：小写字母、数字与下划线，1 到 64 个。 */
  cover: string | null;
  /** 封面方块用的玩家图片文件名（block-<16 位十六进制>.png），只由导入命令写下。 */
  cover_image: string | null;
  background: CoverBackgroundDto;
  /** 卡面背景图片文件名（background-<16 位十六进制>.png 或 .jpg），只由导入命令写下；背景换成别的样式时仍保留。 */
  background_image: string | null;
  isolation: IsolationOverride;
  /** 最大内存 MB，至少 1024 且为 512 的整数倍；null 跟随全局。 */
  memory_mb: number | null;
  /** "auto"，或 java 可执行文件的绝对路径。 */
  java: string;
  jvm_args: string;
  /** 宽 320-7680、高 240-4320。 */
  resolution: { width: number; height: number };
  fullscreen: boolean;
  /** 窗口尺寸与全屏是否跟随全局；null 是没记过选择的旧设置，未全屏且为 1280×720 时视为跟随。 */
  window_follows_global: boolean | null;
}

export type GameModeDto = "survival" | "creative" | "adventure" | "spectator" | "hardcore";

export interface WorldDto {
  dir_name: string;
  /** ok：level.dat 读出来了；missing：没有 level.dat；unreadable：读不出来，原因见 level_error。 */
  level_status: "ok" | "missing" | "unreadable";
  level_error: string | null;
  /** 存档名；读不出来时为 null，界面用 dir_name。 */
  name: string | null;
  mode: GameModeDto | null;
  /** 最后游玩时刻（毫秒时间戳，来自 level.dat）。 */
  last_played: number | null;
  /** 最后写下这个存档的游戏版本（level.dat 的 Version.Name）；1.9 之前的存档与读不出来时为 null。 */
  game_version: string | null;
  size_bytes: number;
  modified_at: number | null;
}

export interface PackDto {
  file_name: string;
  is_dir: boolean;
  size_bytes: number;
  modified_at: number | null;
}

export interface ResourcePackDto extends PackDto {
  /** 游戏里启用时的加载顺序（从 1 起）；未启用为 null。 */
  load_order: number | null;
}

export interface ShaderPackDto extends PackDto {
  active: boolean;
}

export interface InstanceContentDto {
  resource_packs: ResourcePackDto[];
  shader_packs: ShaderPackDto[];
  worlds: WorldDto[];
}

export interface DeletionPreviewDto {
  id: string;
  /** 随实例一起删掉的存档（实例目录里的；共用目录的存档不受影响）。 */
  worlds: WorldDto[];
  size_bytes: number;
  file_count: number;
  /** 依赖它的实例；非空时删除会以 instance_has_dependents 拒绝。 */
  dependents: string[];
  /** 非空时删除会以 instance_busy 拒绝。 */
  activity: InstanceActivity | null;
  /** 正以它为基底的实例；含义同实例列表的 used_by。 */
  used_by: string | null;
  /** 这个实例的存档备份所在的目录（instances/<id>），删除实例不动它。 */
  backups_dir: string;
  /** 这个实例各存档的备份份数之和；为 0 时 backups_dir 可能还不存在。 */
  backup_count: number;
}

// ---------------------------------------------------------------- 存档备份

/** auto：退出游戏后自动备份的，会按保留份数与总量上限清理；manual：手动备份的，不会被自动清理。 */
export type BackupKind = "auto" | "manual";

export interface WorldBackupDto {
  /** 备份目录里的 zip 文件名；恢复与删除按它指认是哪一份。 */
  file: string;
  kind: BackupKind;
  /** 备份时刻（毫秒时间戳）。 */
  created_at: number;
  /** zip 在盘上的字节数。 */
  size_bytes: number;
  /** 备份时 level.dat 里的存档名；读不出为 null。 */
  level_name: string | null;
}

export interface WorldBackupListDto {
  world: string;
  /** instance：隔离实例自己的存档；shared：共用 .minecraft/saves 的存档，所有不隔离的实例看到同一份。 */
  scope: "instance" | "shared";
  /** 这个存档的备份目录（绝对路径）；还没有备份时可能还不存在。 */
  dir: string;
  /** 新的在前。 */
  backups: WorldBackupDto[];
  total_bytes: number;
}

/** 备份归在哪份存档名下：隔离实例自己的（这个实例可能已经删除），或不隔离的实例共用的。找回时原样传回。 */
export type WorldSourceDto = { scope: "instance"; id: string } | { scope: "shared" };

/** 一个能从备份找回的存档。 */
export interface RecoverableWorldDto {
  /** 存档文件夹名。 */
  world: string;
  source: WorldSourceDto;
  /** 来自这个实例此刻用的那份存档，文件夹已经不在；为 false 时来自别的实例或共用存档。 */
  missing: boolean;
  /** 来源实例已不在当前游戏目录里。 */
  instance_deleted: boolean;
  /** 新的在前，至少一份。 */
  backups: WorldBackupDto[];
  total_bytes: number;
}

export interface RecoverableWorldsDto {
  /** 这个实例里已经不在的在前，两组各按最近一份备份从新到旧。 */
  worlds: RecoverableWorldDto[];
  /** 清单无法解析、没能列出的存档备份目录。 */
  unreadable: string[];
}

/** 当前游戏目录下某个来源的存档备份。 */
export interface SourceWorldBackupsDto {
  world: string;
  source: WorldSourceDto;
  /** 共用存档固定为 true；隔离实例的备份以该实例是否仍在当前游戏目录中为准。 */
  source_exists: boolean;
  backups: WorldBackupDto[];
  total_bytes: number;
}

/** 当前游戏目录下的全部存档备份（含已删除实例留下的备份），不要求存在任何可用实例。 */
export interface AllWorldBackupsDto {
  backups_dir: string;
  worlds: SourceWorldBackupsDto[];
  unreadable: string[];
}

export interface BackupResultDto {
  backup: WorldBackupDto;
  /** 这次写完后按保留规则清掉的旧自动备份份数。 */
  pruned: number;
}

export interface RestoreResultDto {
  /** 恢复出的存档文件夹名；从别处找回又撞上同名存档时与备份的存档名不同。 */
  world: string;
  /** 恢复前的存档是否移进了回收站；存档目录原本不存在、或是从别处找回时为 false。 */
  previous_in_recycle_bin: boolean;
}

export interface ExportResultDto {
  path: string;
  size_bytes: number;
}

export interface InstallResultDto {
  id: string;
  mc_version: string;
  loader: { kind: LoaderChoice; version: string } | null;
  libraries: number;
  assets: number;
  natives: number;
  /** 新建时请求了沿用默认设置才有；没请求为 null。 */
  template: TemplateOutcomeDto | null;
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

// ---------------------------------------------------------------- 默认设置（新实例模板）

/**
 * 模板只收这几个文件，按这个顺序列出与复制：原版的设置与服务器列表，以及 OptiFine 写在游戏目录根下的两份设置。
 * 与后端的白名单一致；template_source_empty 的 detail.files 就是它。
 */
export const TEMPLATE_FILES: readonly string[] = ["options.txt", "servers.dat", "optionsof.txt", "optionsshaders.txt"];

/** 保存默认设置时实例的工作目录里一个白名单文件都没有（还没进过游戏）；detail 为 { id, files }。 */
export const TEMPLATE_SOURCE_EMPTY_ERROR_CODE = "template_source_empty";

export interface TemplateFileDto {
  name: string;
  size: number;
}

export interface TemplateInfoDto {
  /** files 不为空。 */
  present: boolean;
  /** 模板目录里存在的白名单文件，按白名单顺序。 */
  files: TemplateFileDto[];
  /** 从哪个实例保存的；文件是手放进数据目录的、没有记录时为 null。 */
  source_instance: string | null;
  /** 保存时刻（毫秒时间戳）；没有记录时为 null。 */
  saved_at: number | null;
  /** 配置里新建实例时是否套用模板；为 false 时任何路径都不套。 */
  enabled: boolean;
}

/** 没有套上的原因：配置里关了、模板是空的、新实例与别的实例共用游戏目录根下的设置。 */
export type TemplateSkipReason = "disabled" | "empty" | "shared_working_dir";

/**
 * 套模板的结果：copied 是补进实例的文件，kept 是实例里本来就有、原样保留的文件，left_to_mods 是实例里还没有、
 * 但整合包在 YOSBR 或 Default Options 的默认设置里带了同名且不是空的文件、留给模组第一次启动时去铺的。
 */
export type TemplateOutcomeDto =
  | { status: "applied"; copied: string[]; kept: string[]; left_to_mods: string[] }
  | { status: "skipped"; reason: TemplateSkipReason };

export interface RepairResultDto {
  /** 是否按记下的安装内容重装（新建没装完的实例）。 */
  reinstalled: boolean;
  libraries: number;
  assets: number;
  natives: number;
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export interface LoaderVersionDto {
  version: string;
  stable: boolean;
}

/** OptiFine 的一版能否与所选加载器版本一起安装：needs_newer 要求更新的加载器版本，unsupported 这一版不支持这种加载器。 */
export type OptiFineLoaderFit = "fits" | "needs_newer" | "unsupported";

/** BMCLAPI 收录的一个 OptiFine 正式版。 */
export interface OptiFineBuildDto {
  /** 版本号，如 HD_U_I6；新建时原样交回。 */
  edition: string;
  /** 查询时给了加载器与版本才有。 */
  loader_fit: OptiFineLoaderFit | null;
}

export interface ManifestVersionDto {
  id: string;
  /** release / snapshot / old_beta / old_alpha。 */
  release_type: string;
  release_time: string;
  /** 可以装在这个版本上的加载器，固定按 fabric、quilt、forge、neoforge 的顺序。 */
  loaders: LoaderChoice[];
}

export interface ManifestDto {
  latest: { release: string; snapshot: string };
  versions: ManifestVersionDto[];
  /** 拉不到、也没有缓存的加载器；它们不出现在任何版本的 loaders 里。message 已按界面语言写好。 */
  loader_errors: { loader: LoaderChoice; message: string }[];
  /** 有数据来自离线缓存时，最旧那份缓存的时刻（毫秒时间戳）；全部新鲜时为 null。 */
  stale_since: number | null;
  /** 退回缓存的原因，已按界面语言写好。 */
  fetch_error: string | null;
}

/** 后端给的版本清单：拉取失败的原因是码、正文与细节，同命令错误。 */
export type ManifestWire = Omit<ManifestDto, "loader_errors" | "fetch_error"> & {
  loader_errors: { loader: LoaderChoice; code: string; message: string; detail?: unknown }[];
  fetch_error: { code: string; message: string; detail?: unknown } | null;
};

/**
 * open_folder 能打开的文件夹。game_dir、data_dir（启动器数据目录）、launcher_logs（启动器自己的日志目录）
 * 与 downloads_dir（系统的下载文件夹）不需要 id；world 与 world_datapacks（存档里的 datapacks 文件夹，缺了先建出来）还需要存档文件夹名。logs 是游戏自己写的日志，
 * session_logs 是启动器记下的每局会话日志。
 */
export type FolderTarget =
  | "game_dir"
  | "data_dir"
  | "launcher_logs"
  | "downloads_dir"
  | "instance"
  | "mods"
  | "saves"
  | "resourcepacks"
  | "shaderpacks"
  | "logs"
  | "session_logs"
  | "screenshots"
  | "world"
  | "world_datapacks";

// ---------------------------------------------------------------- 命名规则

/** 名称长度上限，按 UTF-16 码元计（与输入框 maxLength 的计法一致）。 */
export const INSTANCE_NAME_MAX_UNITS = 32;

/** 名称规则码，按校验顺序；与后端 invalid_argument 的 detail.rule 一致。 */
export type NameRule = "empty" | "too_long" | "illegal_char" | "reserved" | "leading_dot" | "duplicate" | "unreadable";

export const ILLEGAL_NAME_CHARS: readonly string[] = ["\\", "/", ":", "*", "?", '"', "<", ">", "|"];

const RESERVED_NAMES = [
  "CON",
  "PRN",
  "AUX",
  "NUL",
  ...Array.from({ length: 9 }, (_, i) => `COM${i + 1}`),
  ...Array.from({ length: 9 }, (_, i) => `LPT${i + 1}`),
];

/** 除 ASCII 外 Java 读得了的字符，由后端按系统代码页给出；null 为什么字符都读得了，没读到之前也按它算，后端落盘前会再查。 */
let nameCharset: string | null = null;

/** 读一次 Java 读得了的字符，入口在首帧之前调用：名称校验在渲染里同步算，等不了后端。 */
export async function loadNameCharset(): Promise<void> {
  nameCharset = await invoke<string | null>("get_name_charset");
}

/** 名称里第一个 Java 读不了的字符（按码点，不切开代理对）；没有为 null。 */
export function unreadableNameChar(name: string): string | null {
  const charset = nameCharset;
  if (charset === null) return null;
  const found = [...name].find((ch) => ch > "\u007f" && !charset.includes(ch));
  return found === undefined ? null : found;
}

/**
 * 实例名称校验，返回第一条不满足的规则，全部满足为 null。与后端落盘前的校验逐条一致：
 * 去空白后为空、超长、含非法字符、Windows 不接受（以点或空格结尾、保留设备名含带扩展名的、控制字符）、
 * 以点开头、与现有实例不分大小写重名、含 Java 读不了的字符。改名时 current 传实例自己的 id，与自己同名（含只改大小写）
 * 不算重名。新实例的名字总落在交给 Java 的路径上；改名与复制时 onJavaPath 传现有实例的 name_on_java_path，为 false 时
 * 不看最后一条。
 */
export function checkInstanceName(name: string, existing: readonly string[], current: string | null = null, onJavaPath = true): NameRule | null {
  if (name.trim() === "") return "empty";
  if (name.length > INSTANCE_NAME_MAX_UNITS) return "too_long";
  if ([...name].some((c) => ILLEGAL_NAME_CHARS.includes(c))) return "illegal_char";
  const stem = name.split(".")[0].replace(/ +$/, "").toUpperCase();
  if (name.endsWith(".") || name.endsWith(" ") || RESERVED_NAMES.includes(stem) || /\p{Cc}/u.test(name)) return "reserved";
  if (name.startsWith(".")) return "leading_dot";
  const folded = name.toLowerCase();
  if (existing.some((other) => other !== current && other.toLowerCase() === folded)) return "duplicate";
  if (onJavaPath && unreadableNameChar(name) !== null) return "unreadable";
  return null;
}

// ---------------------------------------------------------------- 命令

/** 全部实例，版本、加载器、设置摘要、未完成状态、Mod 数与正在做的事一次给齐。 */
export const listInstances = (): Promise<InstanceDto[]> => invoke<InstanceDto[]>("list_instances");

export const getInstanceSettings = (id: string): Promise<InstanceSettingsDto> =>
  invoke<InstanceSettingsDto>("get_instance_settings", { id });

/** 整份写入，返回写下的内容。任一字段不合法时整次不生效。 */
export const setInstanceSettings = (id: string, settings: InstanceSettingsDto): Promise<InstanceSettingsDto> =>
  invoke<InstanceSettingsDto>("set_instance_settings", { id, settings });

/** 落樱要自己设、或不让玩家设的环境变量，与后端 RESERVED_ENV_NAMES 一致；Windows 的变量名不分大小写，比较时也不分。 */
export const RESERVED_ENV_NAMES = ["PATH", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"] as const;

/** 传给游戏进程的一个环境变量。 */
export interface EnvVarDto {
  name: string;
  value: string;
}

/** 实例的启动前后命令与环境变量，与实例设置分开存：只由玩家在实例设置里填，复制实例与导出整合包都不带。 */
export interface LaunchHooksDto {
  /** 启动前执行的命令；null 为不执行。 */
  pre_launch: string | null;
  /** 等启动前命令执行完再启动；它以非 0 退出时中止这次启动（pre_launch_failed）。 */
  wait_pre_launch: boolean;
  /** 游戏退出后执行的命令；null 为不执行。 */
  post_exit: string | null;
  env: EnvVarDto[];
}

/** 没设过时为默认值：两条命令为 null、等启动前命令执行完、没有变量。 */
export const getLaunchHooks = (id: string): Promise<LaunchHooksDto> => invoke<LaunchHooksDto>("get_launch_hooks", { id });

/**
 * 整份写入，返回写下的内容。取值不合法时整次不生效，报 invalid_argument（detail.field 为 pre_launch、post_exit 或 env），
 * 校验规则见 domain/launch-hooks；实例忙碌报 instance_busy。
 */
export const setLaunchHooks = (id: string, hooks: LaunchHooksDto): Promise<LaunchHooksDto> => invoke<LaunchHooksDto>("set_launch_hooks", { id, hooks });

/**
 * 把本机一张图片用作卡面背景或封面方块：后端解码、重新编码进实例目录，把文件名写进实例设置（背景位同时把
 * background 设为 image），返回写下的设置；被换下的旧图随之删除。只认 PNG、JPEG、WebP，原文件不超过 20 MiB、
 * 边长不超过 8192。图片读不了、太大、格式不认、解码失败报 invalid_argument（detail.field 为 path，detail.reason
 * 区分原因）；slot 不认识报 invalid_argument（field 为 slot）；重新编码失败报 internal；实例忙碌报 instance_busy。
 */
export const importCoverImage = (id: string, slot: CoverImageSlotDto, path: string): Promise<InstanceSettingsDto> =>
  invoke<InstanceSettingsDto>("import_cover_image", { id, slot, path });

/** 资源包、光影包与存档，从实例运行时的工作目录读。 */
export const listInstanceContent = (id: string): Promise<InstanceContentDto> =>
  invoke<InstanceContentDto>("list_instance_content", { id });

/** 侧栏固定的实例，按显示顺序；已不存在的不返回。 */
export const getSidebarPins = (): Promise<string[]> => invoke<string[]>("get_sidebar_pins");

/** 整份设置侧栏固定列表（最多 5 个、不重复、须为现有实例），返回写下的列表。 */
export const setSidebarPins = (pins: string[]): Promise<string[]> => invoke<string[]>("set_sidebar_pins", { pins });

/**
 * 长任务：把原版 id（可选叠加加载器）新建为名为 targetName 的实例。进度经 core-event 推送并带 task_id，
 * 可用 cancelTask(taskId) 取消，取消后新建到一半的实例整个删掉；失败时实例保留并标为未完成，可补全重试。
 * 原版安装时 loader 与 loaderVersion 都传 null；Forge / NeoForge 必须给 loaderVersion。
 * useTemplate 为 true 时装好后沿用默认设置（只补实例里没有的文件），结果见 InstallResultDto.template；
 * 不传与 false 相同，后端对旧任务表里重放的、没有这个键的新建任务也这样处理。
 * optifine 是 listOptiFineBuilds 给出的版本号：原版时单独安装 OptiFine，Forge 与 NeoForge 时作为 Mod 放进 mods；其他加载器以 install_failed 拒绝。
 */
export const installVersion = (
  taskId: string,
  gameDir: string,
  id: string,
  loader: LoaderChoice | null,
  loaderVersion: string | null,
  targetName: string,
  useTemplate?: boolean,
  optifine?: string,
): Promise<InstallResultDto> =>
  invoke<InstallResultDto>("install_version", { taskId, gameDir, id, loader, loaderVersion, targetName, useTemplate, optifine });

/** 默认设置的现状：有哪些文件、取自哪个实例、配置里开没开。只读。 */
export const templateInfo = (): Promise<TemplateInfoDto> => invoke<TemplateInfoDto>("template_info");

/**
 * 把实例工作目录里的白名单文件整份存为默认设置（实例没有的文件，新模板里也没有），返回存完之后的状态。
 * 实例正在安装、补全、改名、删除或移到其他游戏目录时以 instance_busy 拒绝；游戏运行中可以保存。工作目录里一个白名单文件都没有时
 * 以 TEMPLATE_SOURCE_EMPTY_ERROR_CODE 拒绝，原来的默认设置不动。
 */
export const saveInstanceAsTemplate = (id: string): Promise<TemplateInfoDto> => invoke<TemplateInfoDto>("save_instance_as_template", { id });

/** 删掉默认设置，返回删完之后的状态（present 为 false）。本来就没有也算成功。 */
export const clearTemplate = (): Promise<TemplateInfoDto> => invoke<TemplateInfoDto>("clear_template");

/**
 * 长任务：补全实例文件；新建没装完的实例照当初的内容重装。可取消。reinstallLoader 把版本 JSON 里读出的加载器原样重装一遍，
 * 版本号、Mod、配置与存档不变，单独安装的 OptiFine 正式版同样装回同一版；读不出能原样装回的内容（原版、叠着 OptiFine 或 LiteLoader、版本号读不出来）
 * 时报 instance_failed。
 * 上次补全败在 loader_library_missing 时，不带它也走重装。列表上补全修不好的实例（unrepairable 非空，含版本 JSON 读不出来的）
 * 补全与重装加载器都以 instance_failed 拒绝，detail 见 RepairRefusedDetail，判定与列表给的是同一个（读不出来时再读了一次盘，系统给的
 * 那段可能与列表上的不同）。
 */
export const repairInstance = (taskId: string, gameDir: string, id: string, opts: { reinstallLoader?: true } = {}): Promise<RepairResultDto> =>
  invoke<RepairResultDto>("repair_instance", { taskId, gameDir, id, ...opts });

/**
 * 改名或删除本身已经完成（目录、侧栏固定与当前选中都已改好），只是游玩记录没能跟着改：照成功处理（刷新列表、
 * 迁移界面上挂在旧 id 上的状态）再提示。detail.id 为原实例 id，改名时 detail.renamed_to 为新名字。没改成的记录
 * 由后端记着，之后读写游玩记录时补上。
 */
export const PLAY_RECORDS_FAILED_ERROR_CODE = "play_records_failed";

/**
 * 改名本身已经完成，只是存档备份没能从旧名下挪过来：照成功处理再提示。detail 为 { id, renamed_to, path }，
 * path 是留在旧名下的备份目录。备份与游玩记录都没跟上时报的是 PLAY_RECORDS_FAILED_ERROR_CODE。
 */
export const WORLD_BACKUPS_NOT_MOVED_ERROR_CODE = "world_backups_not_moved";

export const previewInstanceDeletion = (id: string): Promise<DeletionPreviewDto> =>
  invoke<DeletionPreviewDto>("preview_instance_deletion", { id });

/** 移入回收站并从侧栏固定、当前选中与游玩记录里去掉。目录已不在时 existed 为 false。只有游玩记录没清成时以 PLAY_RECORDS_FAILED_ERROR_CODE 拒绝。 */
export const deleteInstance = (id: string): Promise<{ existed: boolean }> =>
  invoke<{ existed: boolean }>("delete_instance", { id });

/** 改名：目录、版本 JSON、jar、游玩记录、侧栏固定与当前选中一起改。返回新的实例 id。只有游玩记录没跟上时以 PLAY_RECORDS_FAILED_ERROR_CODE 拒绝。 */
export const renameInstance = (id: string, newName: string): Promise<{ id: string }> =>
  invoke<{ id: string }>("rename_instance", { id, newName });

/** 版本清单，每个版本附带可装的加载器；断网时退回缓存，stale_since 与 fetch_error 说明情况。 */
export const listManifest = (): Promise<ManifestWire> => invoke<ManifestWire>("list_manifest");

/** 某加载器对某游戏版本的全部可用版本，新的在前。 */
export const listLoaderVersions = (loader: LoaderChoice, mcVersion: string): Promise<LoaderVersionDto[]> =>
  invoke<LoaderVersionDto[]>("list_loader_versions", { loader, mcVersion });

/** 某游戏版本能安装的 OptiFine 正式版，新的在前；给了加载器与版本时每一版带上能否与它一起安装，原版两项都传 null。断网时退回缓存。 */
export const listOptiFineBuilds = (mcVersion: string, loader: LoaderChoice | null, loaderVersion: string | null): Promise<OptiFineBuildDto[]> =>
  invoke<OptiFineBuildDto[]>("list_optifine_builds", { mcVersion, loader, loaderVersion });

/** 新建这个游戏版本的实例需要的 Java 主版本。 */
export const requiredJava = (mcVersion: string): Promise<number> => invoke<number>("required_java", { mcVersion });

export interface VersionRequirementsDto {
  java_major: number;
  /** 全新下载的字节数（客户端、本机适用的库、资源索引与资源文件、日志配置），不含 Java 与加载器、
   * 不扣除本地已有的文件；版本 JSON 有一项没标大小时为 null。 */
  download_bytes: number | null;
}

/** 新建这个游戏版本要的 Java 主版本与下载体积。版本清单不带这两项，按选中的版本逐个查；后端按版本缓存。 */
export const versionRequirements = (mcVersion: string): Promise<VersionRequirementsDto> =>
  invoke<VersionRequirementsDto>("version_requirements", { mcVersion });

/**
 * 长任务：把存档打包成一份手动备份，写完按保留规则清理旧的自动备份。实例启动中或游戏中以 instance_busy 拒绝
 * （detail.activity 为 launching / running）；存档正被别的程序打开以 world_in_use 拒绝；存档里有符号链接、目录联接
 * 或名字不是合法 Unicode 的项时以 world_entry_unpackable 拒绝（detail.rule 为 symlink / not_unicode），什么都不写。
 */
export const backupWorld = (taskId: string, gameDir: string, id: string, world: string): Promise<BackupResultDto> =>
  invoke<BackupResultDto>("backup_world", { taskId, gameDir, id, world });

/** 某个存档的全部备份，新的在前。只读，不占实例；存档文件夹已经不在时照常列出它留下的备份。 */
export const listWorldBackups = (id: string, world: string): Promise<WorldBackupListDto> =>
  invoke<WorldBackupListDto>("list_world_backups", { id, world });

/** 当前游戏目录下的全部存档备份（含已删除实例与共用存档），按最近备份时间从新到旧排列。 */
export const listAllWorldBackups = (): Promise<AllWorldBackupsDto> =>
  invoke<AllWorldBackupsDto>("list_all_world_backups");

/** 在系统资源管理器中打开当前游戏目录的存档备份根目录（不存在时自动建立）。 */
export const openWorldBackupsDir = (): Promise<void> =>
  invoke<void>("open_world_backups_dir");

/**
 * 长任务：把某份存档备份压缩包原样导出到 destination（系统保存对话框选定的 .zip 路径），无需存在可用实例。来源是实例时以
 * modifying 占住它的名字，不挡它的游戏；取消或失败时不留半截文件。
 */
export const exportWorldBackupArchive = (
  taskId: string,
  gameDir: string,
  source: WorldSourceDto,
  world: string,
  file: string,
  destination: string,
): Promise<ExportResultDto> =>
  invoke<ExportResultDto>("export_world_backup_archive", { taskId, gameDir, source, world, file, destination });

/** 按来源把某份存档备份移至系统回收站并更新对应清单，无需原实例仍存在。 */
export const deleteSourceWorldBackup = (source: WorldSourceDto, world: string, file: string): Promise<void> =>
  invoke<void>("delete_source_world_backup", { source, world, file });

/**
 * 实例 id 能从备份找回的存档：它自己的存档里文件夹已经不在的，加上别的实例（含已删除的）与共用存档留下的备份。
 * 只读，不占实例；清单无法解析的存档记进 unreadable，不拦住其余的。
 */
export const listRecoverableWorlds = (id: string): Promise<RecoverableWorldsDto> => invoke<RecoverableWorldsDto>("list_recoverable_worlds", { id });

/**
 * 长任务：用一份备份替换现在的存档，现在的存档移入回收站。file 不在备份表里时以 world_backup_not_found 拒绝；
 * 备份校验不过（含越出存档目录的条目）以 world_backup_corrupt 拒绝，这时现在的存档原样不动。
 *
 * 带上 source（listRecoverableWorlds 给出的来源）时改为找回：world 与 file 指来源名下的那份备份，恢复成实例 id 的
 * 新存档，从不替换已有的存档，撞上同名存档时另起名字，结果里的 world 是实际的文件夹名。
 */
export const restoreWorldBackup = (taskId: string, gameDir: string, id: string, world: string, file: string, source?: WorldSourceDto): Promise<RestoreResultDto> =>
  invoke<RestoreResultDto>("restore_world_backup", { taskId, gameDir, id, world, file, source });

/** 把一份备份移入回收站并从备份表里去掉。不占实例，可以在游戏运行时做。 */
export const deleteWorldBackup = (id: string, world: string, file: string): Promise<void> =>
  invoke<void>("delete_world_backup", { id, world, file });

/**
 * 长任务：把存档打包到 dest（绝对路径、扩展名 .zip、父目录存在）；已有同名文件时覆盖。存档里有打不进包的项时
 * 与备份一样以 world_entry_unpackable 拒绝，什么都不写。
 */
export const exportWorld = (taskId: string, gameDir: string, id: string, world: string, dest: string): Promise<ExportResultDto> =>
  invoke<ExportResultDto>("export_world", { taskId, gameDir, id, world, dest });

/** 用系统文件管理器打开文件夹；路径由后端按实例 id 解析。 */
export const openFolder = (target: FolderTarget, id: string | null, world: string | null = null): Promise<void> =>
  invoke<void>("open_folder", { target, id, world });

/**
 * 在系统文件管理器里选中一个启动器自己产出的文件或文件夹：存档备份区里的路径（备份列表的目录、改名后没挪过来的
 * 旧备份目录），或这次运行里导出存档、导出整合包写成的文件。别的路径后端报 invalid_argument。
 */
export const revealInFolder = (path: string): Promise<void> => invoke<void>("reveal_in_folder", { path });

// ---------------------------------------------------------------- 移到其他游戏目录

/**
 * 拦着一次移动的问题。预检把它们全列出来；执行前后端重新预检，遇到的第一个以 instance_move_blocked 拒绝，
 * detail.blocker 是同一形状。same_directory：目标就是实例现在所在的游戏目录；target_inside_source：目标在实例目录里面；
 * name_taken：目标里已有同名（不分大小写）的版本；has_dependents：别的实例经 inheritsFrom 依赖它；links：实例目录或它的
 * 备份目录里有符号链接、目录联接；base_conflict：目标里已有同名、却不能当成同一个复用的基底版本目录，bases 是这些基底的
 * id，conflicts 逐个说明（较早的任务日志里没有 conflicts）；insufficient_space：要写的字节加
 * 256 MiB 余量超过目标盘剩余；pending：上一次移动中断后还没收尾；source_changed：只在执行时出现，当前游戏目录已不是
 * 发起移动时带上的 source（发起之后切换过），不动当前目录里同名的实例；data_too_new：目标游戏目录被更新的版本用过，
 * 字段同 game_dir_data_too_new 的 detail；data_format_unreadable：目标游戏目录里记数据格式的文件读不懂，字段同
 * data_format_unreadable 的 detail。
 * 类型参数是 data_format_unreadable 的 reason 的形状，见 DataFormatUnreadableDto。
 */
export type MoveBlockerDto<Problem = string> =
  | { kind: "same_directory" }
  | { kind: "target_inside_source" }
  | { kind: "name_taken" }
  | { kind: "has_dependents"; dependents: string[] }
  | { kind: "links"; paths: string[] }
  | { kind: "base_conflict"; bases: string[]; conflicts?: BaseConflictDto[] }
  | { kind: "insufficient_space"; needed: number; available: number }
  | { kind: "pending" }
  | { kind: "source_changed" }
  | ({ kind: "data_too_new" } & GameDirDataTooNewDto)
  | ({ kind: "data_format_unreadable" } & DataFormatUnreadableDto<Problem>);

/**
 * 目标里挡着一个基底版本的同名目录。path 是那个目录；reason：differs 版本 JSON 内容不同，missing_json 目录里没有版本 JSON，
 * unreadable_json 版本 JSON 读不懂；listed 为 false 时目标的实例库不列它（启动器早先落下、没当实例用过的依赖版本目录，
 * 界面里找不到）；dependents 是目标里靠它运行的版本，同删除、改名前拦着的那份名单。
 */
export interface BaseConflictDto {
  id: string;
  path: string;
  reason: BaseConflictReason;
  listed: boolean;
  dependents: string[];
}

export type BaseConflictReason = "differs" | "missing_json" | "unreadable_json";

/** 移动前的预检，不写盘、不占实例。源是当前游戏目录，目标可以还不存在。类型参数同 MoveBlockerDto。 */
export interface MovePreviewDto<Problem = string> {
  id: string;
  /** 实例此刻所在的游戏目录。发起移动时原样作为 source 交回，后端据此认出发起之后有没有切换过游戏目录。 */
  source: string;
  target: string;
  /** 目标在游戏目录列表里的显示名；还没记录的新文件夹按同一规则推出。 */
  target_name: string;
  /** 目标已在游戏目录列表里；为 false 时移动成功后会记进去。 */
  target_registered: boolean;
  /** 两个游戏目录在同一个卷上：实例目录与备份直接改名过去，不复制。 */
  same_volume: boolean;
  instance_bytes: number;
  instance_files: number;
  /** 随实例带走的存档备份。 */
  backup_bytes: number;
  backup_count: number;
  /** 目标里缺、要从原目录补过去的共用文件（库、资源、日志配置），不含基底版本。 */
  dependency_files: number;
  dependency_bytes: number;
  /** 目标里没有、要带过去的基底版本，由近及远。 */
  bases_to_copy: string[];
  /** 目标里已有、内容相同直接用的基底版本。 */
  reused_bases: string[];
  /** 原目录里也缺的共用文件数，下次启动时由补全下载。 */
  missing_in_source: number;
  /** 这次要写进目标盘的字节，不含余量。 */
  required_bytes: number;
  /** 目标盘剩余的字节。 */
  available_bytes: number;
  /** 不隔离时存档、Mod 与游戏设置在原游戏目录根下和别的实例共用，不跟着走。 */
  isolated: boolean;
  /** 为空才能移。 */
  blockers: MoveBlockerDto<Problem>[];
}

/**
 * 移动已经完成、只是有一项没跟过去要告诉玩家。reason 的形状是类型参数：后端给种类加参数，store 落地时写成当前语言的字符串
 * （默认）。config：实例已经移好，配置（原目录里对它的引用、
 * 目标记进游戏目录列表）没存上，下次打开时后端按移动日志补上。base_record：目标游戏目录的依赖版本记录里没能去掉它，
 * 那边的实例库可能不列它，下次打开时后端按移动日志再去。
 */
export type MoveFollowUpDto<Reason = string> =
  | { kind: "play_records"; reason: Reason }
  | { kind: "world_backups"; reason: Reason }
  | { kind: "base_record"; reason: Reason }
  | { kind: "cleanup"; path: string; reason: Reason }
  | { kind: "config"; reason: Reason };

export interface MoveOutcomeDto {
  id: string;
  source: string;
  target: string;
  target_name: string;
  /** 目标是这次新记进游戏目录列表的。 */
  registered: boolean;
  /** 为空即全部跟过去了。 */
  follow_ups: MoveFollowUpDto<MoveFollowUpReasonDto>[];
}

/** 执行前重新预检遇到了拦截项：detail 为 { id, blocker }，blocker 同 MoveBlockerDto。 */
export const INSTANCE_MOVE_BLOCKED_ERROR_CODE = "instance_move_blocked";

/** 跨盘复制出的文件读回比对不上：这次移动已放弃，原件没动。detail 为 { path }，是对不上的那份副本。 */
export const INSTANCE_MOVE_VERIFY_FAILED_ERROR_CODE = "instance_move_verify_failed";

/** 预检。target 不合法或访问不到时以 invalid_game_directory 拒绝。 */
export const previewInstanceMove = (id: string, target: string): Promise<MovePreviewDto<StampProblemDto>> =>
  invoke<MovePreviewDto<StampProblemDto>>("preview_instance_move", { id, target });

/**
 * 长任务：把实例从 source（发起时的游戏目录，取自预检）移到 target。执行时当前游戏目录已不是 source 就以
 * instance_move_blocked 拒绝（blocker 为 source_changed）。实例记为 moving，继承链上的基底按 inherited 占住；进度经
 * core-event 推 Phase 与 Download（Download 的 total、finished 为文件数，bytes、total_bytes 为字节，每一步重新计数）。
 * 可用 cancelTask(taskId) 取消，进入提交后取消不再生效、照常成功返回。侧栏固定由后端随移动去掉；这份配置没存上时
 * 照样成功返回，follow_ups 里带一项 config。
 */
export const moveInstance = (taskId: string, id: string, source: string, target: string): Promise<MoveOutcomeDto> =>
  invoke<MoveOutcomeDto>("move_instance", { taskId, id, source, target });

function stringList(raw: unknown, what: string): string[] {
  if (!Array.isArray(raw) || raw.some((item) => typeof item !== "string")) throw new Error(`${what} 应是字符串数组，实为 ${JSON.stringify(raw)}`);
  return raw as string[];
}

function byteCount(raw: unknown, what: string): number {
  if (typeof raw !== "number" || !Number.isSafeInteger(raw) || raw < 0) throw new Error(`${what} 应是非负整数，实为 ${JSON.stringify(raw)}`);
  return raw;
}

const BASE_CONFLICT_REASONS: readonly BaseConflictReason[] = ["differs", "missing_json", "unreadable_json"];

function parseBaseConflict(raw: unknown, where: string): BaseConflictDto {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new Error(`${where} 应是对象，实为 ${JSON.stringify(raw)}`);
  const r = raw as Record<string, unknown>;
  if (typeof r.id !== "string") throw new Error(`${where}.id 应是字符串，实为 ${JSON.stringify(r.id)}`);
  if (typeof r.path !== "string") throw new Error(`${where}.path 应是字符串，实为 ${JSON.stringify(r.path)}`);
  const reason = BASE_CONFLICT_REASONS.find((known) => known === r.reason);
  if (reason === undefined) throw new Error(`${where}.reason 不认识：${JSON.stringify(r.reason)}`);
  if (typeof r.listed !== "boolean") throw new Error(`${where}.listed 应是布尔值，实为 ${JSON.stringify(r.listed)}`);
  return { id: r.id, path: r.path, reason, listed: r.listed, dependents: stringList(r.dependents, `${where}.dependents`) };
}

/** base_conflict 的 conflicts：较早的任务日志里没有这一项，原样不带。 */
function baseConflicts(raw: unknown, where: string): { conflicts?: BaseConflictDto[] } {
  if (raw === undefined) return {};
  if (!Array.isArray(raw)) throw new Error(`${where} 应是数组，实为 ${JSON.stringify(raw)}`);
  return { conflicts: raw.map((item, index) => parseBaseConflict(item, `${where}[${index}]`)) };
}

/** 逐项校验一个拦截项（来自错误详情或任务日志），形状不对就抛错。 */
export function parseMoveBlocker(raw: unknown, where: string): MoveBlockerDto<string | StampProblemDto> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new Error(`${where} 应是对象，实为 ${JSON.stringify(raw)}`);
  const r = raw as Record<string, unknown>;
  switch (r.kind) {
    case "same_directory":
    case "target_inside_source":
    case "name_taken":
    case "pending":
    case "source_changed":
      return { kind: r.kind };
    case "has_dependents":
      return { kind: r.kind, dependents: stringList(r.dependents, `${where}.dependents`) };
    case "links":
      return { kind: r.kind, paths: stringList(r.paths, `${where}.paths`) };
    case "base_conflict":
      return { kind: r.kind, bases: stringList(r.bases, `${where}.bases`), ...baseConflicts(r.conflicts, `${where}.conflicts`) };
    case "insufficient_space":
      return { kind: r.kind, needed: byteCount(r.needed, `${where}.needed`), available: byteCount(r.available, `${where}.available`) };
    case "data_too_new":
      return { kind: r.kind, ...parseGameDirDataTooNew(r, where) };
    case "data_format_unreadable":
      return { kind: r.kind, ...parseDataFormatUnreadable(r, where) };
    default:
      throw new Error(`${where} 的种类不认识：${JSON.stringify(r.kind)}`);
  }
}

/** 错误码是 instance_move_blocked 时校验并返回 detail.blocker，形状不对就抛错；其余错误返回 null。 */
export function moveBlockerOf(error: unknown): MoveBlockerDto<string | StampProblemDto> | null {
  if (!isIpcError(error) || error.code !== INSTANCE_MOVE_BLOCKED_ERROR_CODE) return null;
  const detail = error.detail;
  if (typeof detail !== "object" || detail === null) throw new Error(`${INSTANCE_MOVE_BLOCKED_ERROR_CODE} 没有带 detail：${error.message}`);
  return parseMoveBlocker((detail as Record<string, unknown>).blocker, `${INSTANCE_MOVE_BLOCKED_ERROR_CODE} 的 detail.blocker`);
}

// ---------------------------------------------------------------- 游戏目录的数据格式

/**
 * 游戏目录被更新的版本用过（记下的数据格式比这一版认得的新），这一版不读写里面的实例。列实例、启动、新建、导入整合包、
 * 切换游戏目录与首次启动选目录都会报它；移动的预检遇到这种目标不报错，列为拦截项 data_too_new。
 */
export const GAME_DIR_DATA_TOO_NEW_ERROR_CODE = "game_dir_data_too_new";

/** 游戏目录里记数据格式的文件读不懂，为了不弄坏里面的实例没有打开它。报它的命令同上；移动的预检遇到这种目标列为拦截项。 */
export const DATA_FORMAT_UNREADABLE_ERROR_CODE = "data_format_unreadable";

/**
 * game_dir_data_too_new 的 detail，也是拦截项 data_too_new 的字段。path 是游戏目录；found、supported 是目录记下的与这一版
 * 认得的数据格式号，只供排错，界面不显示；written_by 是后端核过形状的版本号，记号里没写或形状不对时为 null；
 * written_by_channel 是这个版本所属的通道，由后端给出，written_by 为 null 时也为 null。
 */
export interface GameDirDataTooNewDto {
  path: string;
  found: number;
  supported: number;
  written_by: string | null;
  written_by_channel: UpdateChannel | null;
}

/**
 * data_format_unreadable 的 detail，也是拦截项 data_format_unreadable 的字段。path 是游戏目录，reason 是读不懂的原因：后端给种类
 * 加参数，state 层写成当前语言的字符串（默认）再往外交，任务日志里存的也是写好的字符串。
 */
export interface DataFormatUnreadableDto<Problem = string> {
  path: string;
  reason: Problem;
}

const UPDATE_CHANNELS: readonly UpdateChannel[] = ["dev", "beta", "stable"];

function text(raw: unknown, what: string): string {
  if (typeof raw !== "string") throw new Error(`${what} 应是字符串，实为 ${JSON.stringify(raw)}`);
  return raw;
}

function updateChannel(raw: unknown, what: string): UpdateChannel {
  const known = UPDATE_CHANNELS.find((channel) => channel === raw);
  if (known === undefined) throw new Error(`${what} 不认识：${JSON.stringify(raw)}`);
  return known;
}

function detailRecord(raw: unknown, where: string): Record<string, unknown> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new Error(`${where} 应是对象，实为 ${JSON.stringify(raw)}`);
  return raw as Record<string, unknown>;
}

/** 逐项校验游戏目录被更新的版本用过时的字段（错误详情或拦截项），形状不对就抛错。 */
export function parseGameDirDataTooNew(raw: unknown, where: string): GameDirDataTooNewDto {
  const r = detailRecord(raw, where);
  return {
    path: text(r.path, `${where}.path`),
    found: byteCount(r.found, `${where}.found`),
    supported: byteCount(r.supported, `${where}.supported`),
    written_by: r.written_by === null ? null : text(r.written_by, `${where}.written_by`),
    written_by_channel: r.written_by_channel === null ? null : updateChannel(r.written_by_channel, `${where}.written_by_channel`),
  };
}

/** 读不懂的原因：后端给的是带种类的对象；任务日志里的拦截项存的是写好的字符串。 */
function stampProblem(raw: unknown, what: string): string | StampProblemDto {
  if (typeof raw === "string") return raw;
  if (typeof raw !== "object" || raw === null || typeof (raw as Record<string, unknown>).kind !== "string") {
    throw new Error(`${what} 应是字符串或带种类的原因，实为 ${JSON.stringify(raw)}`);
  }
  return raw as StampProblemDto;
}

/** 逐项校验记数据格式的文件读不懂时的字段（错误详情或拦截项），形状不对就抛错。 */
export function parseDataFormatUnreadable(raw: unknown, where: string): DataFormatUnreadableDto<string | StampProblemDto> {
  const r = detailRecord(raw, where);
  return { path: text(r.path, `${where}.path`), reason: stampProblem(r.reason, `${where}.reason`) };
}
