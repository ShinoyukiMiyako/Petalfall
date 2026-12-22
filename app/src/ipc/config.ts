// 全局设置：读取、按字段更新，以及游戏目录的并存、切换与检查。

import { invoke } from "./bridge";

export type DownloadSourcePolicy = "auto" | "official_first" | "mirror_first";
export type IsolationPolicy =
  | "disabled"
  | "mod_loaders_only"
  | "non_release_only"
  | "mod_loaders_and_non_release"
  | "all";
/** 游戏启动后启动器窗口的去留。 */
export type AfterLaunch = "keep" | "minimize" | "close";
/** 界面语言：BCP 47 语言标签。哪些有译文见 domain/ui-language。 */
export type UiLanguage = "zh-CN" | "en-US" | "zh-TW";
export const UI_LANGUAGES: readonly UiLanguage[] = ["zh-CN", "en-US", "zh-TW"];
/** 启动器自己联网（下载、登录、资源搜索、启动器更新）走的代理；游戏本身联网不受它管。 */
export type ProxyMode = "system" | "none" | "http" | "socks5";
export const PROXY_MODES: readonly ProxyMode[] = ["system", "none", "http", "socks5"];
export const PROXY_PORT_RANGE = { min: 1, max: 65535 } as const;
/** 主机名的长度上限（DNS 名字的上限），按去掉方括号之后的 UTF-8 字节数算。 */
const PROXY_HOST_MAX_LENGTH = 253;

/**
 * config.json 里取值是枚举的字段，嵌套用点号连接。这些字段遇到这个版本不认识的取值时只退回默认，
 * 其余设置照常读入（经启动提示 config_fields_reset 告知）。
 */
export type ConfigEnumField =
  | "download_source"
  | "version_list_source"
  | "isolation_policy"
  | "appearance.mode"
  | "appearance.accent"
  | "appearance.cover_background"
  | "appearance.ui_scale"
  | "after_launch"
  | "language"
  | "proxy_mode";

/** default_java 取这个值表示按版本自动选择。 */
export const DEFAULT_JAVA_AUTO = "auto";

export interface MemorySettings {
  /** 手动分配的最大堆（MB），不低于 1024。auto 为 true 时启动改用 memoryAdvice 的推荐值，这里保留手动值。 */
  max_mb: number;
  /** 最小堆（MB），1 到 max_mb；null 表示不设。 */
  min_mb: number | null;
  auto: boolean;
}

/** 存档备份：退出游戏后自动备份玩过的存档，自动备份按两条规则清理，手动备份一直保留。 */
export interface WorldBackupSettings {
  auto: boolean;
  /** 每个存档保留的自动备份份数，1 到 50。 */
  keep_per_world: number;
  /** 全部备份的总量上限（GB），1 到 1000；超过时先删最旧的自动备份。 */
  max_total_gb: number;
}

export interface DefaultResolutionDto {
  width: number;
  height: number;
}

export interface GlobalEnvVarDto {
  name: string;
  value: string;
}

export interface ConfigDto {
  /** 当前游戏目录（.minecraft）绝对路径。 */
  game_dir: string;
  /** 数据目录下的默认游戏目录，「用回默认位置」用它。 */
  default_game_dir: string;
  data_dir: string;
  download_source: DownloadSourcePolicy;
  version_list_source: DownloadSourcePolicy;
  download_concurrency: number;
  /** 限制下载速度，缺省关；较早的 config.json 没有这个键时读成关。 */
  limit_download_speed: boolean;
  /** 下载速度上限，字节/秒；限速关着时也照样回传上次的值，缺省 4 MiB/s。 */
  download_speed_limit: number;
  memory: MemorySettings;
  isolation_policy: IsolationPolicy;
  has_client_id: boolean;
  /** 配置、环境变量、构建时内嵌三处至少有一个微软登录 client_id；fork 与自行构建没有内嵌时为 false。 */
  microsoft_login_available: boolean;
  auto_download_java: boolean;
  /**
   * CurseForge 上作者不允许第三方分发的文件，download-url 端点也拿不到地址时按文件编号与文件名拼出 CDN 地址，
   * 探得到就直接下载；探不到仍要手动下载。缺省关，较早的 config.json 没有这个键时读成关。
   */
  download_restricted_curseforge_files: boolean;
  /** 手动下载清单打开期间定期检查系统的下载文件夹，自动认领清单上的文件。缺省关，较早的 config.json 没有这个键时读成关。 */
  watch_downloads_for_curseforge_files: boolean;
  /** "auto" 或 java 可执行文件绝对路径。 */
  default_java: string;
  /** 全局默认窗口尺寸；未设置时为 null（游戏使用自身默认 1280×720）。 */
  default_resolution: DefaultResolutionDto | null;
  /** 全局默认全屏启动。 */
  default_fullscreen: boolean;
  /** 全局默认追加 JVM 参数（实例自身参数排在其后）。 */
  global_jvm_args: string[];
  /** 全局默认环境变量（实例同名环境变量优先覆盖）。 */
  global_env_vars: GlobalEnvVarDto[];
  /** 开启后，隔离实例共用 <游戏目录>/screenshots 截图文件夹。 */
  shared_screenshots: boolean;
  after_launch: AfterLaunch;
  /** 启动时是否自动检查启动器更新；手动检查不受它限制。 */
  check_updates: boolean;
  cache_directory: string | null;
  selected_version: string | null;
  /** 用户选了「跳过此版本」的启动器版本。 */
  skipped_update_version: string | null;
  /** 自动检查已经提示过的启动器版本，同一版本只提示一次。 */
  notified_update_version: string | null;
  language: UiLanguage;
  /** 手动添加的 java 可执行文件（规范化后的 java.exe 路径），只经 addJavaPath / removeJavaPath 修改。 */
  extra_java_paths: string[];
  /** 启动前把这次用的 java 设为 Windows 图形设置里的高性能显卡。 */
  prefer_dedicated_gpu: boolean;
  /** 实例第一次启动时不显示 Minecraft 的讲述人与无障碍提示；已经启动过的实例不受影响。 */
  skip_accessibility_onboarding: boolean;
  /**
   * 游戏语言跟随系统显示语言：启动前给还没设过语言的实例补上语言，导入整合包时去掉包里写着默认英文的那一行。
   * 缺省开，较早的 config.json 没有这个键时读成开。
   */
  follow_system_game_language: boolean;
  /** 新建实例与导入整合包时沿用默认设置（数据目录里的模板）；与 template_info 的 enabled 是同一项。 */
  new_instance_template: boolean;
  world_backup: WorldBackupSettings;
  /** 缺省 system；较早的 config.json 没有这几个键时读成 system、空主机、没有端口。 */
  proxy_mode: ProxyMode;
  /** 去掉首尾空白与 IPv6 的方括号后存下；空串表示没填。切回 system 或 none 时保留上次填的值。 */
  proxy_host: string;
  proxy_port: number | null;
}

/**
 * 参数键为 camelCase，只写出要改的字段。有一个字段不合法整次都不生效：枚举（含 language）、并发、client_id、
 * defaultJava 不合法报 invalid_argument；memory 缺字段或多字段是 Tauri 参数错误，归为 unknown。
 */
export interface ConfigPatch {
  downloadSource?: DownloadSourcePolicy;
  versionListSource?: DownloadSourcePolicy;
  /** 1 到 256。 */
  downloadConcurrency?: number;
  /** 只改开关时沿用存下的上限。 */
  limitDownloadSpeed?: boolean;
  /** 字节/秒，104858 到 1048576000（0.1 到 1000 MB/s）；只改上限时不动开关。 */
  downloadSpeedLimit?: number;
  /** 三个字段都必须给出。 */
  memory?: MemorySettings;
  isolationPolicy?: IsolationPolicy;
  autoDownloadJava?: boolean;
  downloadRestrictedCurseforgeFiles?: boolean;
  watchDownloadsForCurseforgeFiles?: boolean;
  cacheDirectory?: string;
  clientId?: string;
  /** 清掉填过的 client_id，回到运行期环境变量或构建时内嵌的值；与 clientId 同时给报 invalid_argument。 */
  clearClientId?: true;
  selectedVersion?: string;
  afterLaunch?: AfterLaunch;
  checkUpdates?: boolean;
  /** "auto"，或存在的 java 可执行文件的绝对路径。 */
  defaultJava?: string;
  /** 全局默认窗口尺寸，宽 320-7680、高 240-4320；与 clearDefaultResolution 同时给报 invalid_argument。 */
  defaultResolution?: DefaultResolutionDto;
  /** 清掉全局默认窗口尺寸，回到不指定。 */
  clearDefaultResolution?: true;
  defaultFullscreen?: boolean;
  globalJvmArgs?: string[];
  globalEnvVars?: GlobalEnvVarDto[];
  sharedScreenshots?: boolean;
  skippedUpdateVersion?: string;
  notifiedUpdateVersion?: string;
  language?: UiLanguage;
  preferDedicatedGpu?: boolean;
  skipAccessibilityOnboarding?: boolean;
  followSystemGameLanguage?: boolean;
  newInstanceTemplate?: boolean;
  /** 三个字段都必须给出；越界报 invalid_argument，detail.field 为 world_backup.keep_per_world 或 world_backup.max_total_gb。 */
  worldBackup?: WorldBackupSettings;
  /**
   * 不认识的取值报 invalid_argument。补丁带了三项里任何一项时，按应用后的结果查：模式是 http 或 socks5 而主机或端口没有，
   * 整次报 invalid_argument。从 system、none 切到手动代理时三项放在同一次补丁里给。
   */
  proxyMode?: ProxyMode;
  /** 按 checkProxyHost 的规则校验，不合法报 invalid_argument；空串表示清空。 */
  proxyHost?: string;
  /** PROXY_PORT_RANGE 以内的整数；越界报 invalid_argument，不是非负整数是 Tauri 参数错误。 */
  proxyPort?: number;
}

/** with_port：带冒号却不是 IPv6 地址，多半是把端口填进了主机；malformed：去掉方括号后是空的，或里面还有方括号。 */
export type ProxyHostRule = "whitespace" | "scheme" | "path" | "credentials" | "with_port" | "malformed" | "too_long";

/** 去掉首尾空白，两边成对的方括号也去掉（IPv6 地址可以带着填）：后端照这样存，读回来的就是它。 */
export function normalizeProxyHost(raw: string): string {
  const host = raw.trim();
  const bracketed = /^\[([\s\S]*)\]$/.exec(host);
  return bracketed === null ? host : bracketed[1];
}

/** 与后端按 std::net::Ipv6Addr 解析同一口径：不带方括号、不带区域编号的 IPv6 地址。 */
function isIpv6(host: string): boolean {
  try {
    new URL(`http://[${host}]/`);
    return true;
  } catch {
    return false;
  }
}

/**
 * 代理主机的校验，返回第一条不满足的规则，全部满足为 null；与后端 update_config 的 parse_proxy_host 拦下的写法一致
 * （后端不分哪一条，统一报 invalid_argument）。空串（含只有空白）合法，表示没填；手动代理缺主机由补丁应用后的整体检查拒绝。
 * 长度按 UTF-8 字节算，与后端一致。
 */
export function checkProxyHost(raw: string): ProxyHostRule | null {
  if (raw.trim() === "") return null;
  const host = normalizeProxyHost(raw);
  if (/\s/.test(host)) return "whitespace";
  if (host.includes("://")) return "scheme";
  if (/[/?#]/.test(host)) return "path";
  if (host.includes("@")) return "credentials";
  if (host.includes(":") && !isIpv6(host)) return "with_port";
  if (host === "" || /[[\]]/.test(host)) return "malformed";
  if (new TextEncoder().encode(host).length > PROXY_HOST_MAX_LENGTH) return "too_long";
  return null;
}

export const getConfig = (): Promise<ConfigDto> => invoke<ConfigDto>("get_config");

/** 本次生效的界面语言（选过的，或没选过时按系统显示语言推出）。main.tsx 在加载文案之前读。 */
export const getUiLanguage = (): Promise<UiLanguage> => invoke<UiLanguage>("get_ui_language");

export const updateConfig = (patch: ConfigPatch): Promise<void> => invoke<void>("update_config", { ...patch });

// ---- 游戏目录 ----

/** 游戏目录不能用时的 IpcError.code；detail 为 { path, problem }。 */
export const INVALID_GAME_DIRECTORY = "invalid_game_directory";
export type GameDirectoryProblem = "empty" | "not_absolute" | "contains_bang" | "unavailable";

export interface GameDirectoryDto {
  name: string;
  path: string;
  is_current: boolean;
  /** 此刻能否访问；为假时记录仍保留（移动硬盘拔了之类）。 */
  available: boolean;
  /**
   * versions 下的版本目录数，跳过文件和点开头的目录，versions 不存在算 0。
   * 目录不可达、探测超时或读取失败时为 null，这时说不上有几个，不能当成 0。
   */
  version_count: number | null;
}

export interface NamedDirectoryDto {
  name: string;
  path: string;
}

export interface GameDirectoryInspectionDto {
  exists: boolean;
  /** 已有 versions 文件夹：选它会直接接管已有游戏文件。 */
  has_versions: boolean;
}

/** 全部已知游戏目录：当前目录在前，其余按记录顺序，各目录限时探测是否可达并数一遍版本。 */
export const listGameDirectories = (): Promise<GameDirectoryDto[]> => invoke<GameDirectoryDto[]>("list_game_directories");

/** 这台机器上尚未记录的其它启动器的 .minecraft。只报告不写入。 */
export const discoverGameDirectories = (): Promise<NamedDirectoryDto[]> =>
  invoke<NamedDirectoryDto[]>("discover_game_directories");

/** 记下一个额外目录；同路径已记录时只改名字，与当前目录相同时什么都不做。 */
export const addGameDirectory = (name: string, path: string): Promise<void> =>
  invoke<void>("add_game_directory", { name, path });

/** 移除一条额外目录记录（不动磁盘文件），返回是否真的移除了一条。 */
export const removeGameDirectory = (path: string): Promise<boolean> => invoke<boolean>("remove_game_directory", { path });

/** 切换当前游戏目录。目标须此刻可访问（否则 invalid_game_directory / unavailable）；原目录在盘上存在时收进额外目录。 */
export const setGameDirectory = (path: string): Promise<void> => invoke<void>("set_game_directory", { path });

/** 检查一个候选目录是否存在、是否已有游戏文件。 */
export const inspectGameDirectory = (path: string): Promise<GameDirectoryInspectionDto> =>
  invoke<GameDirectoryInspectionDto>("inspect_game_directory", { path });
