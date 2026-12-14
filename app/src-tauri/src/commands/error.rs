//! 命令边界的统一错误形状 `{ code, message, detail? }`。
//!
//! 前端按 `code` 分支（取消、登录失败的具体原因、参数非法……），`message` 原样进提示正文，
//! `detail` 放分支需要的结构化参数与完整的原因链，供「复制错误原文」与排查使用。
//!
//! 取码规则：
//! - 取消一律是 [`code::CANCELLED`]，无论它从哪一层冒上来。
//! - 账户与登录错误取 petalfall-auth 错误枚举的变体名（如 `DeviceCodeExpired`、`XstsChildAccount`），
//!   XSTS 的 XErr 数值放进 `detail.xerr`。
//! - 其余取 snake_case 码，见 [`code`]；同一来源的不同失败只在前端需要区别对待时才拆码。
//! - 原因链上有网络层失败（连不上、等不到响应）时，不论码是什么，`detail.network` 标明是哪一种
//!   （`connect` / `timeout`）：前端据此判断要不要做一次连通性探测，而不必认识每一个可能联网的错误码。

use std::error::Error as StdError;
use std::path::Path;

use petalfall_core::data_format::StampProblem;
use petalfall_core::instance_move::{BaseConflict, BaseConflictReason};
use petalfall_core::pack_signed::{SignedSyncError, SyncManifestError};
use petalfall_core::plugin::PluginError;
use petalfall_core::{
    AuthError, BaseError, CloneBlocker, CoreError, CoverImageError, CredentialRealm,
    CurrentUnknownReason, DownloadError, InstallError, InstanceError, JavaError, LaunchError,
    ModPlatformError, ModpackError, MoveBlocker, NameViolation, NotReadyReason, SkinFileError,
    SyncError, UpgradeBlocker, VersionError, WorldProblem, TEMPLATE_FILES,
};
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::commands::instances::{incomplete_dto, BrokenReasonDto, RepairRefusalDto};
use crate::commands::modpack::BlockedFileDto;
use crate::commands::packs::pack_kind_name;

/// 命令层与门面错误映射用到的全部错误码（账户错误码见 [`auth_code`]）。
pub mod code {
    /// 任务被取消（cancel_task，或长任务在取消后才失败）。
    pub const CANCELLED: &str = "cancelled";
    /// 前端传入的参数不合法（未知枚举字符串、空任务 id 等）。
    pub const INVALID_ARGUMENT: &str = "invalid_argument";
    /// 同一个任务 id 已在运行。
    pub const TASK_CONFLICT: &str = "task_conflict";
    /// 任务日志文件损坏或版本不符。
    pub const TASK_JOURNAL_INVALID: &str = "task_journal_invalid";
    /// 文件读写失败。
    pub const IO: &str = "io";
    /// 下载内容校验不通过。
    pub const HASH_MISMATCH: &str = "hash_mismatch";
    /// 定位不到数据目录。
    pub const DATA_DIR_MISSING: &str = "data_dir_missing";
    /// petalfall-base 的其余失败（HTTP 客户端构建、URL 改写）。
    pub const BASE: &str = "base";
    /// 版本 JSON 非法或继承链有误。
    pub const VERSION_JSON_INVALID: &str = "version_json_invalid";
    /// 文件下载失败（重试与换源后仍失败）。
    pub const DOWNLOAD_FAILED: &str = "download_failed";
    /// 加载器没有可用版本（含 Forge / NeoForge 未给版本号）。
    pub const LOADER_VERSION_NOT_FOUND: &str = "loader_version_not_found";
    /// 安装失败（原版补全、加载器安装器、处理器）。
    pub const INSTALL_FAILED: &str = "install_failed";
    /// 实例目录、版本发现或隔离解析失败，以及补全、重新安装加载器被拒。被拒时 detail：`{ id, reason }`，reason 为
    /// 种类加参数（[`RepairRefusalDto`](super::RepairRefusalDto)）。
    pub const INSTANCE_FAILED: &str = "instance_failed";
    /// Java 探测或运行时下载失败。
    pub const JAVA_FAILED: &str = "java_failed";
    /// 手动添加的 Java 路径不能用。detail：`{ path, reason }`，reason 为 not_absolute / not_java_executable /
    /// not_found / probe_failed / probe_timeout。
    pub const JAVA_PATH_INVALID: &str = "java_path_invalid";
    /// 手动添加的 Java 缺少运行时文件。detail：`{ path, missing }`，missing 相对 Java 根目录、以 `/` 分隔。
    pub const JAVA_RUNTIME_INCOMPLETE: &str = "java_runtime_incomplete";
    /// 读不到本机显卡信息（DXGI 枚举失败）。detail：`{ hresult: "0x%08X", causes }`。
    pub const GPU_QUERY_FAILED: &str = "gpu_query_failed";
    /// 启动链路失败（命令拼装、进程拉起）。
    pub const LAUNCH_FAILED: &str = "launch_failed";
    /// 未配置 CurseForge API 密钥。
    pub const CURSEFORGE_KEY_MISSING: &str = "curseforge_key_missing";
    /// CurseForge 的下载服务器拒绝了下载密钥（HTTP 401），换源与重试都没用，只能换一个可用的密钥。
    /// detail：`{ realm: "curseforge", url, status }`，url 为被拒的那一跳。
    pub const CURSEFORGE_KEY_REJECTED: &str = "curseforge_key_rejected";
    /// 启停 Mod 时启用与禁用两份文件同时存在。
    pub const MOD_STATE_CONFLICT: &str = "mod_state_conflict";
    /// 资源平台请求或本地 Mod 扫描的其余失败。
    pub const MOD_PLATFORM_FAILED: &str = "mod_platform_failed";
    /// 读配置文件失败。
    pub const CONFIG_IO: &str = "config_io";
    /// 配置文件内容非法（含外观的未知枚举值）。
    pub const CONFIG_INVALID: &str = "config_invalid";
    /// 配置序列化失败。
    pub const CONFIG_SERIALIZE: &str = "config_serialize";
    /// 目标版本本地未安装。
    pub const VERSION_NOT_INSTALLED: &str = "version_not_installed";
    /// 平台上找不到请求的 Mod 版本。
    pub const MOD_VERSION_NOT_FOUND: &str = "mod_version_not_found";
    /// 找不到匹配主版本的 Java 且未开自动下载。
    pub const JAVA_MISSING: &str = "java_missing";
    /// 启动前检查有阻断项。
    pub const PRECHECK_FAILED: &str = "precheck_failed";
    /// 当前平台不支持该操作（账户凭据加密仅限 Windows）。
    pub const PLATFORM_UNSUPPORTED: &str = "platform_unsupported";
    /// 后台任务异常结束，属于程序缺陷。
    pub const INTERNAL: &str = "internal";
    /// 数据包要装进的存档不存在（detail.version_id、world）。
    pub const WORLD_NOT_FOUND: &str = "world_not_found";
    /// 直达的世界文件夹名过不了系统代码页，Java 收不到（detail.version_id、world、char）。
    pub const WORLD_NAME_UNENCODABLE: &str = "world_name_unencodable";
    /// 平台给出的文件名不能安全落盘（detail.platform、file_name）。
    pub const UNSAFE_FILE_NAME: &str = "unsafe_file_name";
    /// 要装的 Mod 文件（主项或前置）不是 .jar，这一版只支持 .jar 格式的 Mod，一个文件都没下
    /// （detail.platform、file_name）。
    pub const MOD_FILE_UNSUPPORTED: &str = "mod_file_unsupported";
    /// CurseForge 作者禁止第三方分发，文件只能去网页手动下载。detail.files 为对象数组，每项
    /// `{ project_id, file_id, file_name, web_url, destination, sha1, fingerprint, size }`。
    pub const DISTRIBUTION_BLOCKED: &str = "distribution_blocked";
    /// 选的文件扩展名既不是 .mrpack 也不是 .zip（detail.path）。
    pub const MODPACK_UNSUPPORTED_EXTENSION: &str = "modpack_unsupported_extension";
    /// 压缩包根目录没有整合包清单（detail.path）。
    pub const MODPACK_MANIFEST_MISSING: &str = "modpack_manifest_missing";
    /// 整合包清单读不懂或有重复落点（detail.document、reason，或 detail.path）。
    pub const MODPACK_MANIFEST_INVALID: &str = "modpack_manifest_invalid";
    /// 整合包文件不完整或已损坏（detail.path）。
    pub const MODPACK_CORRUPT: &str = "modpack_corrupt";
    /// 整合包里有条目用了不支持的压缩方式（detail.path、entry、method）。
    pub const MODPACK_UNSUPPORTED_COMPRESSION: &str = "modpack_unsupported_compression";
    /// 整合包里有越出实例目录、写进启动器元数据目录、落在实例自己的版本文件上或符号链接的条目（detail.path）。
    pub const MODPACK_UNSAFE_PATH: &str = "modpack_unsafe_path";
    /// 新实例名不可用（detail.name、rule：empty / too_long / illegal_char / reserved / leading_dot /
    /// duplicate）。
    pub const INSTANCE_NAME_INVALID: &str = "instance_name_invalid";
    /// 整合包要用的原版或加载器的版本目录名下已经有一个别的版本，装了会换掉它的版本 JSON（detail.id 为那个
    /// 版本，detail.inherited_by 为直接继承它、要玩家先处理的版本，启动器自己落下、没人用的依赖版本目录不算，
    /// 没有时为空数组）。前端没有统一说法，显示后端原文。
    pub const MODPACK_BASE_OCCUPIED: &str = "modpack_base_occupied";
    /// 启动器写在实例里的 JSON 文件读不懂（detail.path）。
    pub const JSON_FILE_INVALID: &str = "json_file_invalid";
    /// 系统时钟早于 1970 年。
    pub const SYSTEM_CLOCK: &str = "system_clock";
    /// 请求远端内容源（资讯）失败，detail.url 为请求地址。
    pub const NETWORK_FAILED: &str = "network_failed";
    /// 远端内容源返回的内容解析不了，detail.url 为请求地址。
    pub const FEED_INVALID: &str = "feed_invalid";
    /// 只读远端整合包的清单时读不下去（服务器不支持范围读取、不是可读的 zip、缺清单），detail.url、detail.reason。
    pub const REMOTE_PACK_UNREADABLE: &str = "remote_pack_unreadable";
    /// 游戏目录不能用，detail.path 与 detail.problem（empty / not_absolute / contains_bang / unavailable）。
    pub const INVALID_GAME_DIRECTORY: &str = "invalid_game_directory";
    /// 游戏目录被更新版本的启动器用过，记下的数据格式比这个版本认得的新，读不了里面的实例。
    /// detail：`{ path, found, supported, written_by, written_by_channel }`，path 是游戏目录；found、supported 是
    /// 记号里的与这一版的数据格式号；written_by 是形状核过的版本号，记号里没写或形状不对时为 null；
    /// written_by_channel 是它所属的通道（dev / beta / stable），written_by 为 null 时也为 null。
    pub const GAME_DIR_DATA_TOO_NEW: &str = "game_dir_data_too_new";
    /// 游戏目录里记数据格式的文件读不懂，为了不弄坏里面的实例，没有打开它。detail：`{ path, reason }`，path 是
    /// 游戏目录，reason 是读不懂的原因。
    pub const DATA_FORMAT_UNREADABLE: &str = "data_format_unreadable";
    /// 读不到本机物理内存信息。
    pub const MEMORY_UNAVAILABLE: &str = "memory_unavailable";
    /// 当前环境没有自更新能力，detail.reason 为 debug_build / missing_pubkey / signed_version_not_required / downgrades_allowed / unknown_channel / pubkey_mismatch。
    pub const UPDATER_UNSUPPORTED: &str = "updater_unsupported";
    /// 检查更新失败（连不上更新源、更新源回了 404 以外的非 2xx、清单不合法、清单头没通过核验；几个端点里有的
    /// 这样失败或回 404、其余旧于本机记录时也是它）。detail：
    /// `{ channel, endpoints, attempts, status?, causes? }`，channel 是偏好通道，endpoints 是它的各个清单端点，
    /// attempts 按问的先后列出各端点的 `{ endpoint, status?, network?, message, causes? }`；只问了一个端点时，
    /// 它的状态码与原因链另放在顶层的 status、causes。
    pub const UPDATE_CHECK_FAILED: &str = "update_check_failed";
    /// 还没有检查到可用更新就要求下载，或下载期间再次检查换了版本、已无更新（下好的包随即作废）。
    pub const UPDATE_NOT_AVAILABLE: &str = "update_not_available";
    /// 更新包下载失败。
    pub const UPDATE_DOWNLOAD_FAILED: &str = "update_download_failed";
    /// 更新包签名校验不通过，已丢弃。
    pub const UPDATE_SIGNATURE_INVALID: &str = "update_signature_invalid";
    /// 更新包还没下好就要求安装。
    pub const UPDATE_NOT_READY: &str = "update_not_ready";
    /// 启动安装程序失败。
    pub const UPDATE_INSTALL_FAILED: &str = "update_install_failed";
    /// 已有更新包正在下载或安装，这时不能改更新通道，也不能再开一次下载。
    pub const UPDATE_BUSY: &str = "update_busy";
    /// 检查期间更新通道改了，这次检查的结果作废、没有落下。
    pub const UPDATE_SUPERSEDED: &str = "update_superseded";
    /// 偏好通道的每个更新源都给出了清单，但版本全都旧于本机记下的这个通道见过的最高版本。detail：
    /// `{ channel, offered: [{ endpoint, version }], seen }`，offered 按端点先后，seen 是见过的最高版本。
    pub const UPDATE_SOURCE_STALE: &str = "update_source_stale";
    /// 下载并验过签的更新包认得的数据格式比正在运行的这一版旧（不带格式号的旧包按 0 算），装上读不了现有数据，
    /// 已丢弃。detail：`{ version, channel }`，是被拒的那一版与它所属的通道。
    pub const UPDATE_DATA_TOO_NEW: &str = "update_data_too_new";
    /// 立即切换的目标低于出厂底线或本机见过的版本，或这个构建没有出厂底线。
    pub const UPDATE_BELOW_FLOOR: &str = "update_below_floor";
    /// 立即切换的目标包载荷头没有切换能力位，已丢弃。
    pub const UPDATE_SWITCH_TARGET_UNSUPPORTED: &str = "update_switch_target_unsupported";
    /// 会话表不收这次启动，或开机接回上次的游戏还没做完。detail：`{ reason, version_id, phase }`，reason 为
    /// limit（加载与运行中的局数到了上限）/ loading（另一局正在加载）/ reattaching（等开机接回到了时限）；
    /// version_id 与 phase（loading | running）是挡住它的那一局，reattaching 时两项都为 null。会话 id（task_id）
    /// 与表里某一局重复时不报这个码，报 invalid_argument，detail 为 `{ field: "taskId" }`。
    pub const BUSY: &str = "busy";
    /// 实例正在安装、补全、改名、删除、启动、运行、改动、处理存档、移到其他游戏目录、复制或升级，或正被别的实例当作基底，
    /// 暂时不能做这件事。detail：`{ id, activity, used_by? }`，used_by 只在 activity 为 inherited 时给出。
    pub const INSTANCE_BUSY: &str = "instance_busy";
    /// 有别的实例经 inheritsFrom 依赖它，不能改名或删除。detail：`{ id, dependents }`。
    pub const INSTANCE_HAS_DEPENDENTS: &str = "instance_has_dependents";
    /// 正在清理这个游戏目录里不再使用的库文件与资源文件，期间不能安装、补全、启动、改名、删除、移动、复制或升级
    /// 这个目录里的实例。不带 detail。
    pub const GAME_DIR_CLEANING: &str = "game_dir_cleaning";
    /// 系统没能打开文件夹。detail：`{ path }`。
    pub const OPEN_FAILED: &str = "open_failed";
    /// 写不进系统剪贴板：多是其他程序一直开着剪贴板，或内存不够放下这张图。
    pub const CLIPBOARD_FAILED: &str = "clipboard_failed";
    /// 要改动的 Mod 文件，或更新时要换掉的资源包、光影、数据包正被占用（游戏运行中）。detail：`{ path }`，为被占用的文件。
    pub const MOD_FILE_BUSY: &str = "mod_file_busy";
    /// 本地 jar 不能加进实例（重名、同一个 Mod 已装、不是 jar 等），message 可以直接给玩家看。detail：`{ path }`，
    /// 为被拒的文件。
    pub const LOCAL_MOD_REFUSED: &str = "local_mod_refused";
    /// 本地文件或文件夹不能作为资源包或光影加进实例（不是包、是数据包或整合包、重名等），message 可以直接给玩家看。
    /// detail：`{ path, reason, file_name, folder? }`，path 为被拒的文件。
    pub const LOCAL_PACK_REFUSED: &str = "local_pack_refused";
    /// 游戏或光影 Mod 还没写出设置文件（没运行过），改不了资源包的启用状态或当前光影。detail：`{ kind }`，
    /// 为 resource_pack / shader。
    pub const PACK_SETTINGS_MISSING: &str = "pack_settings_missing";
    /// 这个实例写不成 Modrinth 整合包。detail：`{ id, reason, loader? }`，reason 为 version_unknown /
    /// loader_unsupported / loader_version_unknown / multiple_loaders / incomplete，loader 只在加载器
    /// 不受支持时给出。
    pub const MODPACK_EXPORT_UNSUPPORTED: &str = "modpack_export_unsupported";
    /// 导出的整合包没通过回读校验，产物已删除。detail：`{ path, reason }`。
    pub const MODPACK_EXPORT_CHECK_FAILED: &str = "modpack_export_check_failed";
    /// 改名或删除已经完成（目录、侧栏固定与当前选中都已改好），只是游玩记录没能跟着改。前端照成功处理再
    /// 提示；没改成的记录由门面记着，之后读写游玩记录时补上。detail：`{ id, renamed_to? }` 与原因链。
    pub const PLAY_RECORDS_FAILED: &str = "play_records_failed";
    /// 版本 JSON 或资源索引给出的路径会落到游戏目录之外，已拒绝写入。detail：`{ entry, path }`，原因链里是
    /// 哪一种越界（`..` 段、绝对路径、盘符……）。
    pub const INSTALL_UNSAFE_PATH: &str = "install_unsafe_path";
    /// 加载器安装器自带的库（版本 JSON 里地址留空）缺失或已损坏，只能重装加载器补回。detail：`{ path }`。
    pub const LOADER_LIBRARY_MISSING: &str = "loader_library_missing";
    /// 实例工作目录里没有可保存的设置文件。detail：`{ id, files }`，files 为白名单。
    pub const TEMPLATE_SOURCE_EMPTY: &str = "template_source_empty";
    /// 服务器列表 servers.dat 解析不了，应用游戏设置时什么都没写。detail：`{ path }`，原因在原因链里。
    pub const SERVER_LIST_INVALID: &str = "server_list_invalid";
    /// 要恢复游戏设置的实例没有应用之前留下的备份。detail：`{ id }`。
    pub const GAME_SETTINGS_BACKUP_MISSING: &str = "game_settings_backup_missing";
    /// 要恢复或删除的存档备份不在备份列表里，或文件已经不在盘上。detail：`{ id, world, file }`。
    pub const WORLD_BACKUP_NOT_FOUND: &str = "world_backup_not_found";
    /// 存档备份读不出来、有越界或符号链接条目、或解出来没有可读的 level.dat；现在的存档没有动。
    /// detail：`{ path, reason, entry? }`，entry 为不合格的条目名。
    pub const WORLD_BACKUP_CORRUPT: &str = "world_backup_corrupt";
    /// 存档正被游戏打开（session.lock 被占着）。detail：`{ path }`。
    pub const WORLD_IN_USE: &str = "world_in_use";
    /// 要导入、复制或改名的存档用不了，什么都没写。detail：`{ path, problem, world?, entry?, rule?, reason? }`：
    /// problem 为 archive（压缩包读不了，reason 为原因）、no_world（里面没有 level.dat）、level（level.dat 读不懂，
    /// world 为存档文件夹名、reason 为原因）、entry（有不能照搬的条目，entry 为条目名、rule 为恢复备份同一套规则码）、
    /// gone（选中的存档已经不在，world 为它在来源里的路径）。
    pub const WORLD_UNUSABLE: &str = "world_unusable";
    /// 要备份或导出的存档里有打不进包的项，什么都没写。detail：`{ path, entry, rule }`：path 是存档文件夹，entry 是那一项
    /// 相对它的路径，rule 为 symlink（符号链接或目录联接）、not_unicode（名字不是合法的 Unicode）。存档文件夹自己的名字
    /// 不是合法的 Unicode 时，path 是它所在的文件夹，entry 是存档文件夹名。
    pub const WORLD_ENTRY_UNPACKABLE: &str = "world_entry_unpackable";
    /// 读写数据包的启用状态时，存档的 level.dat 读不懂，或里面没有这份记录（存档没被 1.13 及以后的版本打开过）。
    /// detail：`{ path, reason }`。
    pub const LEVEL_DAT_UNREADABLE: &str = "level_dat_unreadable";
    /// 恢复时原存档已移进回收站，恢复出的副本却没能放到位。detail：`{ path, staged }`，path 是存档原来的
    /// 位置，staged 是恢复出的副本，那是这份备份唯一解出来的拷贝，不会被删掉。
    pub const WORLD_RESTORE_INCOMPLETE: &str = "world_restore_incomplete";
    /// 改名已经完成（目录、引用、游玩记录都已改好），只是存档备份没能跟着挪。前端照成功处理再提示。
    /// detail：`{ id, renamed_to, path }` 与原因链，path 是留在旧名下的备份目录。
    pub const WORLD_BACKUPS_NOT_MOVED: &str = "world_backups_not_moved";
    /// 要改的服务器不在固定列表里。detail：`{ address }`。
    pub const SERVER_NOT_PINNED: &str = "server_not_pinned";
    /// 实例移不了：执行前重新预检遇到的第一个问题。detail：`{ id, blocker }`，blocker 的形状同预检结果里的
    /// 一项（[`move_blocker_json`](super::move_blocker_json)）。
    pub const INSTANCE_MOVE_BLOCKED: &str = "instance_move_blocked";
    /// 跨盘移动时复制出的文件读回比对不上，整次移动已回滚，原件没动。detail：`{ path }`，为对不上的副本。
    pub const INSTANCE_MOVE_VERIFY_FAILED: &str = "instance_move_verify_failed";
    /// 复制被预检拦下。detail：`{ id, blocker }`，blocker 的形状同预检结果里的一项
    /// （[`clone_blocker_json`](super::clone_blocker_json)）。
    pub const INSTANCE_CLONE_BLOCKED: &str = "instance_clone_blocked";
    /// 升级被拦下。detail：`{ id, blocker }`，blocker 的形状同预检结果里的一项
    /// （[`upgrade_blocker_json`](super::upgrade_blocker_json)）。
    pub const INSTANCE_UPGRADE_BLOCKED: &str = "instance_upgrade_blocked";
    /// 回滚升级的前提不满足或记录读不懂。detail：`{ id, reason }`。
    pub const UPGRADE_NOT_REVERTIBLE: &str = "upgrade_not_revertible";
    /// 实例的版本不支持这种直达方式。detail：`{ version_id, mode: "singleplayer" | "multiplayer" }`。
    pub const QUICK_PLAY_UNSUPPORTED: &str = "quick_play_unsupported";
    /// 任务发起时的游戏目录已经不是当前目录（切换目录之后重试）：同名实例在别的目录里是另一个实例，什么都没动。
    /// 写侧栏固定时校验完、写入前切换了目录也报它，什么都没写。detail：`{ expected, current }`，expected 是任务带来的
    /// 发起时目录（写固定时是校验时的目录），current 是此刻的当前目录。
    pub const GAME_DIR_CHANGED: &str = "game_dir_changed";
    /// 实例不能做崩溃排查。detail：`{ id, reason }`，reason 为 no_loader / no_enabled_mods。
    pub const BISECT_UNSUPPORTED: &str = "bisect_unsupported";
    /// 游戏目录所在磁盘放不下排查副本。detail：`{ path, needed, available }`，单位字节。
    pub const BISECT_NO_SPACE: &str = "bisect_no_space";
    /// 已有一次崩溃排查在进行，同一时间只进行一次。detail：`{ task_id, version_id }`。
    pub const BISECT_BUSY: &str = "bisect_busy";
    /// 其他启动器的实例或数据无法解析（instance.cfg、mmc-pack.json、minecraftinstance.json、Modrinth App 的库、
    /// PCL 与 HMCL 的版本设置）。detail：`{ path, reason }`，path 是那份文件或目录。
    pub const FOREIGN_INSTANCE_INVALID: &str = "foreign_instance_invalid";
    /// 其他启动器的实例读得懂但导入不了，或选的文件夹里认不出实例。detail：`{ dir, reason }`。
    pub const FOREIGN_INSTANCE_UNSUPPORTED: &str = "foreign_instance_unsupported";
    /// 实例不是从平台整合包导入的（没有 modpack.json），不能就地更新。detail：`{ id }`。
    pub const MODPACK_SYNC_NOT_PLATFORM: &str = "modpack_sync_not_platform";
    /// 来源平台这一版不支持就地更新（CurseForge）。detail：`{ platform }`。
    pub const MODPACK_SYNC_PLATFORM_UNSUPPORTED: &str = "modpack_sync_platform_unsupported";
    /// 实例没有开着版本隔离：就地更新会改到别的实例共用的文件。detail：`{ id }`。
    pub const MODPACK_SYNC_ISOLATION_OFF: &str = "modpack_sync_isolation_off";
    /// 要写的位置上有目录联接或符号链接，什么都没动。detail：`{ path }`，本机绝对路径。
    pub const MODPACK_SYNC_ALIAS: &str = "modpack_sync_alias";
    /// 整合包要写入存档、截图、日志或实例自己的版本文件，整次拒收。detail：`{ path }`，包里的落点（第三方文字）。
    pub const MODPACK_SYNC_PROTECTED_PATH: &str = "modpack_sync_protected_path";
    /// 实例带着上次没做完的更新（应用日志还在）。detail：`{ id, to_version }`。
    pub const MODPACK_SYNC_PENDING: &str = "modpack_sync_pending";
    /// 开工时重算的计划与确认时的不同，或有没确认的理由。detail：`{ digest, unconfirmed }`，digest 是新算的。
    pub const MODPACK_SYNC_PLAN_CHANGED: &str = "modpack_sync_plan_changed";
    /// 平台请求没有完整成功，核对不了，整次不更新。detail：`{ what }`。
    pub const MODPACK_SYNC_UNVERIFIED: &str = "modpack_sync_unverified";
    /// 版本不属于实例跟随的工程。detail：`{ version_id, project_id }`。
    pub const MODPACK_SYNC_VERSION_MISMATCH: &str = "modpack_sync_version_mismatch";
    /// 平台上取不到这个版本。detail：`{ version_id }`。
    pub const MODPACK_SYNC_VERSION_UNAVAILABLE: &str = "modpack_sync_version_unavailable";
    /// 下载的整合包与平台给的校验值不符。detail：`{ expected, actual }`。
    pub const MODPACK_SYNC_PACK_MISMATCH: &str = "modpack_sync_pack_mismatch";
    /// 老实例第一次更新要对着当初导入的那一版补账，那一版已取不回来。detail：`{ version_id }`。
    pub const MODPACK_SYNC_BACKFILL_UNAVAILABLE: &str = "modpack_sync_backfill_unavailable";
    /// 没有可以回到的上一版，或传来的备份不是此刻的回滚目标。无 detail。
    pub const MODPACK_SYNC_NO_BACKUP: &str = "modpack_sync_no_backup";
    /// 上一版已不在平台的版本列表中，没带确认就不回去。detail：`{ version_id }`。
    pub const MODPACK_SYNC_ROLLBACK_UNLISTED: &str = "modpack_sync_rollback_unlisted";
    /// 实例所在的盘放不下暂存与备份。detail：`{ needed, available }`，字节。
    pub const MODPACK_SYNC_DISK_SPACE: &str = "modpack_sync_disk_space";
    /// 要收尾的实例没有未完成的更新。detail：`{ id }`。
    pub const MODPACK_SYNC_NOTHING_PENDING: &str = "modpack_sync_nothing_pending";
    /// 要改用整合包版本的配置有一个对不上此刻可改用的文件，或取不到整合包当前版本的内容。无 detail。
    pub const MODPACK_SYNC_ADOPT_UNAVAILABLE: &str = "modpack_sync_adopt_unavailable";
    /// 此构建不含插件系统（测试版与正式版的官方构建）。
    pub const PLUGIN_UNAVAILABLE: &str = "plugin_unavailable";
    /// 插件系统未开启。
    pub const PLUGIN_SYSTEM_DISABLED: &str = "plugin_system_disabled";
    /// 插件运行时已被维护者的远程开关整体停用。
    pub const PLUGIN_RUNTIME_OFF: &str = "plugin_runtime_off";
    /// 旁加载、界面校验与插件日志要先开开发者模式。
    pub const PLUGIN_DEVELOPER_MODE_REQUIRED: &str = "plugin_developer_mode_required";
    /// 没装这个插件。detail：`{ id }`。
    pub const PLUGIN_NOT_FOUND: &str = "plugin_not_found";
    /// 插件已停用。detail：`{ id, reason }`，reason 是停用原因（crashed、revoked_defect 等），用户自己关的为 null。
    pub const PLUGIN_DISABLED: &str = "plugin_disabled";
    /// 插件没有获得这项权限。detail：`{ id, permission }`，permission 是权限键。
    pub const PLUGIN_PERMISSION_DENIED: &str = "plugin_permission_denied";
    /// 插件包不合规（结构、大小、清单）。detail：`{ reason }`。
    pub const PLUGIN_PACKAGE_INVALID: &str = "plugin_package_invalid";
    /// 插件包、索引或吊销列表的签名验不过。detail：`{ reason }`。
    pub const PLUGIN_SIGNATURE_INVALID: &str = "plugin_signature_invalid";
    /// 同一插件换了发布者密钥，拒装。detail：`{ id }`。
    pub const PLUGIN_PUBLISHER_CHANGED: &str = "plugin_publisher_changed";
    /// 插件要更高的接口级别、本构建不认的实验接口或不认识的贡献种类。detail：`{ reason }`。
    pub const PLUGIN_NEEDS_NEWER_LAUNCHER: &str = "plugin_needs_newer_launcher";
    /// 插件已被撤回。detail：`{ id, malicious }`。
    pub const PLUGIN_REVOKED: &str = "plugin_revoked";
    /// 插件调用失败。detail：`{ id, failure }`，failure 为 timeout / memory / exception / crashed / cancelled。
    pub const PLUGIN_CALL_FAILED: &str = "plugin_call_failed";
    /// 插件给出的界面无效。detail：`{ id, reason }`。
    pub const PLUGIN_INVALID_VIEW: &str = "plugin_invalid_view";
    /// 取不到插件索引且没有缓存。detail：`{ reason }`。
    pub const PLUGIN_INDEX_UNAVAILABLE: &str = "plugin_index_unavailable";
    /// 整合包的这一版引用了平台上已经不可用的文件。detail：`{ platform, project_id, file_id, state }`，
    /// state 为 malware / withdrawn / unusable / missing。
    pub const PACK_FILE_UNAVAILABLE: &str = "pack_file_unavailable";
    /// 整合包平台链接无效或暂不支持。detail：`{ url, reason }`，reason 为
    /// not_url / not_https / unknown_host / not_modpack / unrecognized / bad_pack_hash / signed_subscription。
    pub const PACK_LINK_INVALID: &str = "pack_link_invalid";
    /// 平台链接片段里的包哈希前缀与实际下载到的整合包不符。detail：`{ expected, actual }`。
    pub const PACK_HASH_MISMATCH: &str = "pack_hash_mismatch";
    /// 远程开关暂停了对应范围的整合包跟随或更新。detail：`{ scope, platform }`，scope 为 auto / apply / source，
    /// platform 仅按平台停用时非空。
    pub const PACK_UPDATES_SUSPENDED: &str = "pack_updates_suspended";
    /// 开启自动更新时确认的预览内容与此刻重新计算的不一致。detail：`{ id }`。
    pub const PACK_PREVIEW_STALE: &str = "pack_preview_stale";
    /// 目标整合包工程、版本或文件命中吊销列表。detail：`{ id, scope }`，scope 为 project / version / file。
    pub const PACK_REVOKED: &str = "pack_revoked";
    /// 自托管签名整合包订阅链接无效（缺少公钥片段、协议不合法、路径以 `/` 结尾等）。detail：`{ reason }`。
    pub const SIGNED_LINK_INVALID: &str = "signed_link_invalid";
    /// 拉取自托管签名整合包清单或签名失败（网络不通、超时或非 2xx）。detail：`{ url, reason }`。
    pub const SIGNED_MANIFEST_UNREACHABLE: &str = "signed_manifest_unreachable";
    /// 自托管签名整合包清单不合规（缺字段、路径不合法或超限）。detail：`{ reason }`。
    pub const SIGNED_MANIFEST_INVALID: &str = "signed_manifest_invalid";
    /// 清单声明了当前版本不认识的能力，需要更新落樱。detail：`{ capabilities }`。
    pub const SIGNED_NEEDS_NEWER_LAUNCHER: &str = "signed_needs_newer_launcher";
    /// 清单签名验证失败或可信注释与清单字段不一致。
    pub const SIGNED_SIGNATURE_INVALID: &str = "signed_signature_invalid";
    /// 清单不是由当前固定签名者或已背书的换钥目标签发。detail：`{ key_id }`。
    pub const SIGNED_UNKNOWN_SIGNER: &str = "signed_unknown_signer";
    /// 签名整合包的当前签名公钥已命中吊销列表，禁止同步与启动。
    pub const SIGNED_SIGNER_REVOKED: &str = "signed_signer_revoked";
    /// 确认订阅或重新订阅时，远端清单与预览摘要已不一致。
    pub const SIGNED_PREVIEW_STALE: &str = "signed_preview_stale";
    /// 请求或跳转目标命中未允许的主机、协议、凭据或局域网地址守卫。detail：`{ reason }`。
    pub const SIGNED_HOST_REFUSED: &str = "signed_host_refused";
    /// 目标实例未订阅自托管签名整合包。detail：`{ id }`。
    pub const SIGNED_NOT_SUBSCRIBED: &str = "signed_not_subscribed";
    /// 所选内容里有作者不允许第三方分发的 CurseForge 文件，而「自动下载受限的 CurseForge 文件」关着。
    /// detail：`{ count }`。
    pub const SIGNED_RESTRICTED_FILES_DISABLED: &str = "signed_restricted_files_disabled";
    /// 清单使用 HTTPS，所选内容里却有文件只给了不加密的 http 下载地址。detail：`{ path }`。
    pub const SIGNED_HTTP_ONLY_DOWNLOADS: &str = "signed_http_only_downloads";
    /// 解开服主发布私钥的口令不正确。detail 不含口令原文。
    pub const PUBLISHER_PASSPHRASE_WRONG: &str = "publisher_passphrase_wrong";
    /// 尚未导出并核验发布密钥备份文件，禁止发布。
    pub const PUBLISHER_BACKUP_REQUIRED: &str = "publisher_backup_required";
    /// 发布密钥备份文件无法解析或格式不合法。detail：`{ reason }`。
    pub const PUBLISHER_BACKUP_INVALID: &str = "publisher_backup_invalid";
    /// 备份文件中的公钥与当前托管清单或本机记录的签名者不匹配。
    pub const PUBLISHER_KEY_MISMATCH: &str = "publisher_key_mismatch";
    /// 本机已有该整合包标识的发布密钥，不能重复生成。detail：`{ pack_id }`。
    pub const PUBLISHER_EXISTS: &str = "publisher_exists";
    /// 发布纪元已到公开格式的上限，无法再换钥。
    pub const PUBLISHER_EPOCH_EXHAUSTED: &str = "publisher_epoch_exhausted";
    /// 发布密钥运算本身出错：生成时的随机数与 scrypt、签名，或解开私钥时口令与格式之外的失败。detail：`{ reason }`。
    pub const PUBLISHER_KEY_FAILED: &str = "publisher_key_failed";
    /// 本机保存的发布私钥（`signer.key`）已损坏，发布时无法解析。detail：`{ reason }`。
    pub const PUBLISHER_SIGNER_CORRUPT: &str = "publisher_signer_corrupt";
    /// 发布目标目录已存在且不为空。detail：`{ path }`。
    pub const PUBLISH_DESTINATION_NOT_EMPTY: &str = "publish_destination_not_empty";
}

/// 序列化给前端的命令错误。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommandError {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl CommandError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    /// 附带结构化细节（应为 JSON 对象）。
    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn cancelled() -> Self {
        Self::new(code::CANCELLED, "已取消")
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(code::INVALID_ARGUMENT, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(code::INTERNAL, message)
    }

    pub fn is_cancelled(&self) -> bool {
        self.code == code::CANCELLED
    }
}

impl CommandError {
    /// 门面错误到命令错误的映射，不记日志。借用的错误也走这里（例如启动器资讯退避期内多次重报、由各次结果
    /// 共享的同一次失败），与拿走所有权的 `From<CoreError>` 得到同一个形状。
    pub(crate) fn describe(err: &CoreError) -> Self {
        if err.is_cancelled() {
            return Self::cancelled();
        }
        let causes = source_chain(err);
        let mut detail = core_detail(err);
        if let Some(failure) = petalfall_base::http::network_failure(err) {
            detail.insert("network".to_owned(), json!(failure.code()));
        }
        if !causes.is_empty() {
            detail.insert("causes".to_owned(), json!(causes));
        }
        Self {
            code: core_code(err),
            message: err.to_string(),
            detail: (!detail.is_empty()).then_some(Value::Object(detail)),
        }
    }
}

impl From<CoreError> for CommandError {
    fn from(err: CoreError) -> Self {
        if err.is_cancelled() {
            return Self::cancelled();
        }
        let error = Self::describe(&err);
        // 命令边界是错误离开后端的最后一站，在这里留一条日志，排查时与前端提示对得上。
        tracing::warn!(code = error.code, message = %error.message, causes = ?source_chain(&err), "命令失败");
        error
    }
}

/// 各下层 crate 的错误先并入门面错误再映射，保证同一种失败无论从哪条路径来都得到同一个码。
macro_rules! via_core_error {
    ($($source:ty),+ $(,)?) => {
        $(
            impl From<$source> for CommandError {
                fn from(err: $source) -> Self {
                    CoreError::from(err).into()
                }
            }
        )+
    };
}

via_core_error!(
    AuthError,
    BaseError,
    DownloadError,
    InstallError,
    InstanceError,
    JavaError,
    LaunchError,
    ModPlatformError,
    VersionError,
);

/// 插件错误：读写与底层失败走门面错误的映射，与别处同一种失败同一个码；其余各取插件码，detail 带前端分支要的字段。
impl From<PluginError> for CommandError {
    fn from(err: PluginError) -> Self {
        let message = err.to_string();
        let causes = source_chain(&err);
        let (code, mut detail) = match err {
            PluginError::Base(base) => return base.into(),
            PluginError::Io { path, source } => return BaseError::Io { path, source }.into(),
            PluginError::Unavailable => (code::PLUGIN_UNAVAILABLE, Map::new()),
            PluginError::SystemDisabled => (code::PLUGIN_SYSTEM_DISABLED, Map::new()),
            PluginError::RuntimeSwitchedOff => (code::PLUGIN_RUNTIME_OFF, Map::new()),
            PluginError::DeveloperModeRequired => {
                (code::PLUGIN_DEVELOPER_MODE_REQUIRED, Map::new())
            }
            PluginError::NotFound { id } => (code::PLUGIN_NOT_FOUND, fields([("id", json!(id))])),
            PluginError::Disabled { id, reason } => (
                code::PLUGIN_DISABLED,
                fields([("id", json!(id)), ("reason", json!(reason))]),
            ),
            PluginError::PermissionDenied { id, permission } => (
                code::PLUGIN_PERMISSION_DENIED,
                fields([("id", json!(id)), ("permission", json!(permission))]),
            ),
            PluginError::PackageInvalid { reason } => (
                code::PLUGIN_PACKAGE_INVALID,
                fields([("reason", json!(reason))]),
            ),
            PluginError::SignatureInvalid(sign) => (
                code::PLUGIN_SIGNATURE_INVALID,
                fields([("reason", json!(sign.to_string()))]),
            ),
            PluginError::PublisherChanged { id } => {
                (code::PLUGIN_PUBLISHER_CHANGED, fields([("id", json!(id))]))
            }
            PluginError::NeedsNewerLauncher { reason } => (
                code::PLUGIN_NEEDS_NEWER_LAUNCHER,
                fields([("reason", json!(reason))]),
            ),
            PluginError::Revoked { id, malicious } => (
                code::PLUGIN_REVOKED,
                fields([("id", json!(id)), ("malicious", json!(malicious))]),
            ),
            PluginError::CallFailed { id, failure, .. } => (
                code::PLUGIN_CALL_FAILED,
                fields([("id", json!(id)), ("failure", json!(failure))]),
            ),
            PluginError::InvalidView { id, reason } => (
                code::PLUGIN_INVALID_VIEW,
                fields([("id", json!(id)), ("reason", json!(reason))]),
            ),
            PluginError::IndexUnavailable { reason } => (
                code::PLUGIN_INDEX_UNAVAILABLE,
                fields([("reason", json!(reason))]),
            ),
            PluginError::PreviewExpired => (
                code::INVALID_ARGUMENT,
                fields([("reason", json!("plugin_preview_expired"))]),
            ),
            PluginError::Changed { id } => (
                code::INVALID_ARGUMENT,
                fields([("reason", json!("plugin_changed")), ("id", json!(id))]),
            ),
            PluginError::InvalidArgument(_) => (code::INVALID_ARGUMENT, Map::new()),
        };
        if !causes.is_empty() {
            detail.insert("causes".to_owned(), json!(causes));
        }
        let error = Self {
            code,
            message,
            detail: (!detail.is_empty()).then_some(Value::Object(detail)),
        };
        tracing::warn!(code = error.code, message = %error.message, causes = ?causes, "命令失败");
        error
    }
}

fn fields<const N: usize>(pairs: [(&str, Value); N]) -> Map<String, Value> {
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// 一个移动拦截项的 JSON：`{ kind, ... }`。预检结果的 blockers 与 instance_move_blocked 的 detail 共用这一种形状，
/// 前端按 kind 分支取文案。
pub(crate) fn move_blocker_json(blocker: &MoveBlocker) -> Value {
    match blocker {
        MoveBlocker::SameDirectory => json!({ "kind": "same_directory" }),
        MoveBlocker::TargetInsideSource => json!({ "kind": "target_inside_source" }),
        MoveBlocker::NameTaken => json!({ "kind": "name_taken" }),
        MoveBlocker::HasDependents(ids) => json!({ "kind": "has_dependents", "dependents": ids }),
        MoveBlocker::Links(paths) => json!({
            "kind": "links",
            "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        }),
        MoveBlocker::BaseConflict(conflicts) => json!({
            "kind": "base_conflict",
            "bases": conflicts.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            "conflicts": conflicts.iter().map(base_conflict_json).collect::<Vec<_>>(),
        }),
        MoveBlocker::InsufficientSpace { needed, available } => json!({
            "kind": "insufficient_space",
            "needed": needed,
            "available": available,
        }),
        MoveBlocker::Pending => json!({ "kind": "pending" }),
        MoveBlocker::SourceChanged => json!({ "kind": "source_changed" }),
        MoveBlocker::DataTooNew {
            path,
            found,
            supported,
            written_by,
        } => with_kind(
            "data_too_new",
            data_too_new_fields(path, *found, *supported, written_by.as_deref()),
        ),
        MoveBlocker::DataFormatUnreadable { path, reason } => with_kind(
            "data_format_unreadable",
            data_format_unreadable_fields(path, reason),
        ),
    }
}

/// 复制与升级共用的「实例需要先修复」。`reason` 也是种类加参数：版本 JSON 用不了时同实例列表的 broken_reason，否则
/// `{ kind: "incomplete", incomplete }`，`incomplete` 同实例列表的那一项；句子由界面按语言写。
fn not_ready_json(reason: &NotReadyReason) -> Value {
    let reason = match reason {
        NotReadyReason::Broken(broken) => json!(BrokenReasonDto::from(broken)),
        NotReadyReason::Incomplete(marker) => {
            json!({ "kind": "incomplete", "incomplete": incomplete_dto(marker) })
        }
    };
    json!({ "kind": "not_ready", "reason": reason })
}

/// 一个复制拦截项的 JSON：`{ kind, ... }`。预检结果的 blockers 与 instance_clone_blocked 的 detail 共用这一种
/// 形状，前端按 kind 分支取文案。
pub(crate) fn clone_blocker_json(blocker: &CloneBlocker) -> Value {
    match blocker {
        CloneBlocker::NotReady { reason } => not_ready_json(reason),
        CloneBlocker::Links(paths) => json!({
            "kind": "links",
            "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        }),
        CloneBlocker::InsufficientSpace { needed, available } => json!({
            "kind": "insufficient_space",
            "needed": needed,
            "available": available,
        }),
    }
}

/// 一个升级拦截项的 JSON：`{ kind, ... }`。预检结果的 blockers 与 instance_upgrade_blocked 的 detail 共用这一种
/// 形状，前端按 kind 分支取文案。
pub(crate) fn upgrade_blocker_json(blocker: &UpgradeBlocker) -> Value {
    match blocker {
        UpgradeBlocker::NotReady { reason } => not_ready_json(reason),
        UpgradeBlocker::NotIsolated => json!({ "kind": "not_isolated" }),
        UpgradeBlocker::HasDependents(ids) => {
            json!({ "kind": "has_dependents", "dependents": ids })
        }
        UpgradeBlocker::ExternalLoader { name } => {
            json!({ "kind": "external_loader", "name": name })
        }
        UpgradeBlocker::CurrentUnknown { reason } => {
            let reason = match reason {
                CurrentUnknownReason::Broken(broken) => json!(BrokenReasonDto::from(broken)),
                CurrentUnknownReason::LoaderVersion { loader } => {
                    json!({ "kind": "loader_version", "loader": loader })
                }
                CurrentUnknownReason::GameVersion => json!({ "kind": "game_version" }),
            };
            json!({ "kind": "current_unknown", "reason": reason })
        }
        UpgradeBlocker::SameAsCurrent => json!({ "kind": "same_as_current" }),
    }
}

/// base_conflict 里的一处：挡路的目录、为什么挡、目标的实例库列不列它、谁靠它运行，前端据此说清怎么处理。
fn base_conflict_json(conflict: &BaseConflict) -> Value {
    let reason = match conflict.reason {
        BaseConflictReason::Differs => "differs",
        BaseConflictReason::MissingJson => "missing_json",
        BaseConflictReason::UnreadableJson => "unreadable_json",
    };
    json!({
        "id": conflict.id,
        "path": conflict.dir.display().to_string(),
        "reason": reason,
        "listed": conflict.listed,
        "dependents": conflict.dependents,
    })
}

/// 以 `reason` 作标签的原因枚举：种类与参数平铺进 detail。
fn insert_reason(detail: &mut Map<String, Value>, reason: &impl Serialize) {
    match json!(reason) {
        Value::Object(fields) => detail.extend(fields),
        other => unreachable!("带标签的枚举序列化出来不是对象：{other}"),
    }
}

/// 实例名不满足哪条规则。Java 读不了时带上是哪个字符，界面的说法要点出它。
fn insert_name_rule(detail: &mut Map<String, Value>, name: &str, rule: NameViolation) {
    detail.insert("name".to_owned(), json!(name));
    detail.insert("rule".to_owned(), json!(rule.code()));
    if let NameViolation::UnreadableByJava(ch) = rule {
        detail.insert("char".to_owned(), json!(ch));
    }
}

/// 两种数据格式拦截项与同名错误的 detail 只差一个 `kind`，字段由同一个函数给出。
fn with_kind(kind: &str, mut fields: Map<String, Value>) -> Value {
    fields.insert("kind".to_owned(), json!(kind));
    Value::Object(fields)
}

/// 游戏目录被更新的落樱用过：game_dir_data_too_new 的 detail 与移动拦截项 data_too_new 共用这几个字段，前端用同一个
/// 解析函数读两处。记号可能出自别人的机器：只交出形状核过的版本号与它的通道，记号里没写或形状不对时两项都是 null。
fn data_too_new_fields(
    path: &Path,
    found: u32,
    supported: u32,
    written_by: Option<&str>,
) -> Map<String, Value> {
    let trusted = written_by.and_then(petalfall_core::data_format::trusted_written_by);
    let mut fields = Map::new();
    fields.insert("path".to_owned(), json!(path.display().to_string()));
    fields.insert("found".to_owned(), json!(found));
    fields.insert("supported".to_owned(), json!(supported));
    fields.insert(
        "written_by".to_owned(),
        json!(trusted.as_ref().map(|t| t.version.to_string())),
    );
    fields.insert(
        "written_by_channel".to_owned(),
        json!(trusted.as_ref().map(|t| t.channel.as_str())),
    );
    fields
}

/// 游戏目录的数据格式记号读不懂：data_format_unreadable 的 detail 与移动拦截项 data_format_unreadable 共用。
fn data_format_unreadable_fields(path: &Path, reason: &StampProblem) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("path".to_owned(), json!(path.display().to_string()));
    fields.insert("reason".to_owned(), json!(reason));
    fields
}

/// `source()` 链上每一层的描述（不含顶层，顶层已在 `message` 里）。
pub(crate) fn source_chain(err: &dyn StdError) -> Vec<String> {
    let mut causes = Vec::new();
    let mut current = err.source();
    while let Some(cause) = current {
        causes.push(cause.to_string());
        current = cause.source();
    }
    causes
}

fn core_code(err: &CoreError) -> &'static str {
    match err {
        CoreError::Base(e) => base_code(e),
        CoreError::Version(_) => code::VERSION_JSON_INVALID,
        CoreError::Download(e) | CoreError::Install(InstallError::Download(e))
            if e.credential_rejection() == Some(CredentialRealm::CurseForge) =>
        {
            code::CURSEFORGE_KEY_REJECTED
        }
        CoreError::Download(_) => code::DOWNLOAD_FAILED,
        CoreError::Install(e) => install_code(e),
        CoreError::Instance(e) => instance_code(e),
        CoreError::Java(_) => code::JAVA_FAILED,
        CoreError::Auth(e) => auth_code(e),
        CoreError::Launch(LaunchError::QuickPlayUnsupported { .. }) => code::QUICK_PLAY_UNSUPPORTED,
        CoreError::Launch(_) => code::LAUNCH_FAILED,
        CoreError::ModPlatform(e) => mod_platform_code(e),
        CoreError::ConfigIo { .. } => code::CONFIG_IO,
        CoreError::ConfigParse { .. } => code::CONFIG_INVALID,
        CoreError::ConfigSerialize(_) => code::CONFIG_SERIALIZE,
        CoreError::VersionNotInstalled { .. } => code::VERSION_NOT_INSTALLED,
        CoreError::LocalModRefused { .. } => code::LOCAL_MOD_REFUSED,
        CoreError::LocalPackRefused { .. } => code::LOCAL_PACK_REFUSED,
        CoreError::PackSettingsMissing { .. } => code::PACK_SETTINGS_MISSING,
        CoreError::ModVersionNotFound { .. } => code::MOD_VERSION_NOT_FOUND,
        CoreError::NoJava { .. } => code::JAVA_MISSING,
        CoreError::PrecheckFailed(_) => code::PRECHECK_FAILED,
        CoreError::TaskJoin(_) => code::INTERNAL,
        CoreError::PhaseOrder(_) => code::INTERNAL,
        CoreError::PlatformUnsupported => code::PLATFORM_UNSUPPORTED,
        CoreError::InvalidProjectId { .. } => code::INVALID_ARGUMENT,
        CoreError::InvalidResourceTarget(_) => code::INVALID_ARGUMENT,
        CoreError::ProxyIncomplete => code::INVALID_ARGUMENT,
        CoreError::WorldNotFound { .. } => code::WORLD_NOT_FOUND,
        CoreError::WorldNameUnencodable { .. } => code::WORLD_NAME_UNENCODABLE,
        CoreError::WorldBackupNotFound { .. } => code::WORLD_BACKUP_NOT_FOUND,
        CoreError::UnsafeFileName { .. } => code::UNSAFE_FILE_NAME,
        CoreError::ModFileUnsupported { .. } => code::MOD_FILE_UNSUPPORTED,
        CoreError::FileDistributionBlocked { .. } => code::DISTRIBUTION_BLOCKED,
        CoreError::ClaimFolderInvalid { .. } => code::IO,
        CoreError::Modpack(e) => modpack_code(e),
        CoreError::InstanceNameInvalid { .. } => code::INSTANCE_NAME_INVALID,
        CoreError::BaseVersionOccupied { .. } => code::MODPACK_BASE_OCCUPIED,
        CoreError::JsonFileInvalid { .. } => code::JSON_FILE_INVALID,
        CoreError::RecordFormatUnknown { .. } => code::INSTANCE_FAILED,
        CoreError::JsonSerialize(_) => code::INTERNAL,
        CoreError::SystemClock(_) => code::SYSTEM_CLOCK,
        CoreError::Fetch { .. } => code::NETWORK_FAILED,
        CoreError::FeedParse { .. } | CoreError::FeedTooLarge { .. } => code::FEED_INVALID,
        CoreError::RemotePack { .. } => code::REMOTE_PACK_UNREADABLE,
        CoreError::InvalidServerAddress { .. } => code::INVALID_ARGUMENT,
        CoreError::ServerNotPinned { .. } => code::SERVER_NOT_PINNED,
        CoreError::InvalidGameDirectory { .. } => code::INVALID_GAME_DIRECTORY,
        // 数据目录的关卡只在构造门面、启动外壳时把关，拒绝时在窗口出现之前就弹框退出了，没有命令能收到它；
        // 真走到命令边界只能是程序缺陷。
        CoreError::DataRootRefused(_) => code::INTERNAL,
        CoreError::GameDirDataTooNew { .. } => code::GAME_DIR_DATA_TOO_NEW,
        CoreError::DataFormatUnreadable { .. } => code::DATA_FORMAT_UNREADABLE,
        CoreError::NotRepairable { .. } => code::INSTANCE_FAILED,
        CoreError::InstanceMoveBlocked { .. } => code::INSTANCE_MOVE_BLOCKED,
        CoreError::InstanceCloneBlocked { .. } => code::INSTANCE_CLONE_BLOCKED,
        CoreError::InstanceUpgradeBlocked { .. } => code::INSTANCE_UPGRADE_BLOCKED,
        CoreError::UpgradeNotRevertible { .. } => code::UPGRADE_NOT_REVERTIBLE,
        // 退回失败时原文已带上原错误与退回错误，前端按默认分支原样展示；不拆独立码，但绝不能沿用
        // cause 的码（例如 cancelled 会被当成已取消，hash_mismatch 会被统一说法盖掉退回失败）。
        CoreError::UpgradeRevertFailed { .. } => code::INSTANCE_FAILED,
        CoreError::InstanceMoveVerifyFailed { .. } => code::INSTANCE_MOVE_VERIFY_FAILED,
        CoreError::MemoryUnavailable => code::MEMORY_UNAVAILABLE,
        CoreError::JavaPathInvalid { .. } => code::JAVA_PATH_INVALID,
        CoreError::JavaRuntimeIncomplete { .. } => code::JAVA_RUNTIME_INCOMPLETE,
        // 写注册表失败本质是一次读写失败；它只在启动链路里转成警告，到了命令边界与其余读写失败同码。
        CoreError::GpuPreferenceWrite { .. } => code::IO,
        CoreError::TemplateSourceEmpty { .. } => code::TEMPLATE_SOURCE_EMPTY,
        CoreError::ServerListInvalid { .. } => code::SERVER_LIST_INVALID,
        // 界面只列出与来源不共用设置的实例，选中的目标与来源共用设置说明传进来的目标不成立。
        CoreError::GameSettingsTargetShared { .. } => code::INVALID_ARGUMENT,
        CoreError::GameSettingsBackupMissing { .. } => code::GAME_SETTINGS_BACKUP_MISSING,
        // 降级被拒说明这次传入的 offlineFallback 不成立，按参数错误报；拒绝原因放在 detail 里供前端分支。
        CoreError::OfflineFallbackRefused { .. } => code::INVALID_ARGUMENT,
        CoreError::ModpackExportUnsupported { .. } => code::MODPACK_EXPORT_UNSUPPORTED,
        // 重新编码失败不是玩家选错了图，是启动器自己的问题；其余都是传进来的那张图用不了。
        CoreError::CoverImage(CoverImageError::Encode(_)) => code::INTERNAL,
        CoreError::CoverImage(_) => code::INVALID_ARGUMENT,
        // 与卡面图片同一个道理：重新编码失败是启动器自己的问题，其余都是玩家选的那张图用不了。
        CoreError::SkinFile(SkinFileError::Encode { .. }) => code::INTERNAL,
        CoreError::SkinFile(_) => code::INVALID_ARGUMENT,
        // 传进来的账户不能换皮肤，按参数错误报；原因放在 detail 里供前端分支。
        CoreError::SkinChangeRefused { .. } => code::INVALID_ARGUMENT,
        CoreError::NotHiddenVersion { .. } => code::INVALID_ARGUMENT,
        CoreError::BisectUnsupported { .. } => code::BISECT_UNSUPPORTED,
        CoreError::BisectNoSpace { .. } => code::BISECT_NO_SPACE,
        CoreError::ForeignInstanceInvalid { .. } => code::FOREIGN_INSTANCE_INVALID,
        CoreError::ForeignInstanceUnsupported { .. } => code::FOREIGN_INSTANCE_UNSUPPORTED,
        CoreError::PackSync(e) => pack_sync_code(e),
        CoreError::PackFileUnavailable { .. } => code::PACK_FILE_UNAVAILABLE,
        CoreError::PackLinkInvalid { .. } => code::PACK_LINK_INVALID,
        CoreError::PackHashMismatch { .. } => code::PACK_HASH_MISMATCH,
        CoreError::PackUpdatesSuspended { .. } => code::PACK_UPDATES_SUSPENDED,
        CoreError::PackPreviewStale { .. } => code::PACK_PREVIEW_STALE,
        CoreError::PackRevoked { .. } => code::PACK_REVOKED,
        CoreError::SignedSync(e) => signed_sync_code(e),
    }
}

/// 自托管签名整合包失败按码分流；隔离关闭复用默认档既有错误码，不另起重复码。
fn signed_sync_code(err: &SignedSyncError) -> &'static str {
    match err {
        SignedSyncError::LinkInvalid(_) => code::SIGNED_LINK_INVALID,
        SignedSyncError::Unreachable { .. } => code::SIGNED_MANIFEST_UNREACHABLE,
        SignedSyncError::Manifest(SyncManifestError::Unsupported { .. }) => {
            code::SIGNED_NEEDS_NEWER_LAUNCHER
        }
        SignedSyncError::Manifest(
            SyncManifestError::Signature(_) | SyncManifestError::CommentMismatch(_),
        ) => code::SIGNED_SIGNATURE_INVALID,
        SignedSyncError::Manifest(SyncManifestError::Invalid(_)) | SignedSyncError::Publish(_) => {
            code::SIGNED_MANIFEST_INVALID
        }
        SignedSyncError::UnknownSigner { .. } => code::SIGNED_UNKNOWN_SIGNER,
        SignedSyncError::SignerRevoked => code::SIGNED_SIGNER_REVOKED,
        SignedSyncError::PreviewStale => code::SIGNED_PREVIEW_STALE,
        SignedSyncError::HostRefused(_) => code::SIGNED_HOST_REFUSED,
        SignedSyncError::PassphraseWrong => code::PUBLISHER_PASSPHRASE_WRONG,
        SignedSyncError::BackupRequired => code::PUBLISHER_BACKUP_REQUIRED,
        SignedSyncError::BackupInvalid(_) => code::PUBLISHER_BACKUP_INVALID,
        SignedSyncError::BackupPathMissing => code::INVALID_ARGUMENT,
        SignedSyncError::PublisherExists(_) => code::PUBLISHER_EXISTS,
        SignedSyncError::EpochExhausted => code::PUBLISHER_EPOCH_EXHAUSTED,
        SignedSyncError::ClockOutOfRange => code::SYSTEM_CLOCK,
        SignedSyncError::KeyOperationFailed(_) => code::PUBLISHER_KEY_FAILED,
        SignedSyncError::SignerCorrupt(_) => code::PUBLISHER_SIGNER_CORRUPT,
        SignedSyncError::DestinationNotEmpty(_) => code::PUBLISH_DESTINATION_NOT_EMPTY,
        SignedSyncError::KeyMismatch => code::PUBLISHER_KEY_MISMATCH,
        SignedSyncError::NotSubscribed(_) => code::SIGNED_NOT_SUBSCRIBED,
        SignedSyncError::IsolationOff => code::MODPACK_SYNC_ISOLATION_OFF,
        SignedSyncError::RestrictedFilesDisabled { .. } => code::SIGNED_RESTRICTED_FILES_DISABLED,
        SignedSyncError::HttpOnlyDownloads { .. } => code::SIGNED_HTTP_ONLY_DOWNLOADS,
    }
}

/// 自托管签名整合包失败的结构化 detail；口令绝不进入 detail。
fn signed_sync_detail(err: &SignedSyncError, detail: &mut Map<String, Value>) {
    match err {
        SignedSyncError::LinkInvalid(reason)
        | SignedSyncError::HostRefused(reason)
        | SignedSyncError::BackupInvalid(reason)
        | SignedSyncError::KeyOperationFailed(reason)
        | SignedSyncError::SignerCorrupt(reason) => {
            detail.insert("reason".to_owned(), json!(reason));
        }
        SignedSyncError::Unreachable { url, reason } => {
            detail.insert("url".to_owned(), json!(url));
            detail.insert("reason".to_owned(), json!(reason));
        }
        SignedSyncError::Manifest(SyncManifestError::Unsupported { capabilities }) => {
            detail.insert("capabilities".to_owned(), json!(capabilities));
        }
        SignedSyncError::Manifest(
            SyncManifestError::Invalid(reason) | SyncManifestError::CommentMismatch(reason),
        ) => {
            detail.insert("reason".to_owned(), json!(reason));
        }
        SignedSyncError::Manifest(SyncManifestError::Signature(_)) => {}
        SignedSyncError::Publish(refusal) => insert_reason(detail, refusal),
        SignedSyncError::UnknownSigner { key_id } => {
            detail.insert("key_id".to_owned(), json!(key_id));
        }
        SignedSyncError::DestinationNotEmpty(path) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        SignedSyncError::NotSubscribed(id) => {
            detail.insert("id".to_owned(), json!(id));
        }
        SignedSyncError::PublisherExists(pack_id) => {
            detail.insert("pack_id".to_owned(), json!(pack_id));
        }
        SignedSyncError::RestrictedFilesDisabled { count } => {
            detail.insert("count".to_owned(), json!(count));
        }
        SignedSyncError::HttpOnlyDownloads { path } => {
            detail.insert("path".to_owned(), json!(path));
        }
        SignedSyncError::SignerRevoked
        | SignedSyncError::PreviewStale
        | SignedSyncError::PassphraseWrong
        | SignedSyncError::BackupRequired
        | SignedSyncError::BackupPathMissing
        | SignedSyncError::EpochExhausted
        | SignedSyncError::ClockOutOfRange
        | SignedSyncError::KeyMismatch
        | SignedSyncError::IsolationOff => {}
    }
}

/// 就地更新的失败各自成码，前端按码给出路（重新导入、前往设置、重读状态）；跟随级别取值不对是调用方传错了参数。
fn pack_sync_code(err: &SyncError) -> &'static str {
    match err {
        SyncError::NotPlatformPack { .. } => code::MODPACK_SYNC_NOT_PLATFORM,
        SyncError::PlatformUnsupported { .. } => code::MODPACK_SYNC_PLATFORM_UNSUPPORTED,
        SyncError::IsolationOff { .. } => code::MODPACK_SYNC_ISOLATION_OFF,
        SyncError::AliasInPath { .. } => code::MODPACK_SYNC_ALIAS,
        SyncError::ProtectedPath { .. } => code::MODPACK_SYNC_PROTECTED_PATH,
        SyncError::ApplyPending { .. } => code::MODPACK_SYNC_PENDING,
        SyncError::PlanChanged { .. } => code::MODPACK_SYNC_PLAN_CHANGED,
        SyncError::Unverified { .. } => code::MODPACK_SYNC_UNVERIFIED,
        SyncError::VersionNotInProject { .. } => code::MODPACK_SYNC_VERSION_MISMATCH,
        SyncError::VersionUnavailable { .. } => code::MODPACK_SYNC_VERSION_UNAVAILABLE,
        SyncError::PackHashMismatch { .. } => code::MODPACK_SYNC_PACK_MISMATCH,
        SyncError::BackfillUnavailable { .. } => code::MODPACK_SYNC_BACKFILL_UNAVAILABLE,
        SyncError::NoRollbackTarget => code::MODPACK_SYNC_NO_BACKUP,
        SyncError::RollbackTargetUnlisted { .. } => code::MODPACK_SYNC_ROLLBACK_UNLISTED,
        SyncError::DiskSpace { .. } => code::MODPACK_SYNC_DISK_SPACE,
        SyncError::NothingPending { .. } => code::MODPACK_SYNC_NOTHING_PENDING,
        SyncError::LevelUnsupported { .. } => code::INVALID_ARGUMENT,
        SyncError::AdoptUnavailable => code::MODPACK_SYNC_ADOPT_UNAVAILABLE,
    }
}

/// 就地更新失败的 detail。原文不嵌整合包给出的文字，要点名的路径与版本只在这里给。
fn pack_sync_detail(err: &SyncError, detail: &mut Map<String, Value>) {
    match err {
        SyncError::NotPlatformPack { id }
        | SyncError::IsolationOff { id }
        | SyncError::NothingPending { id } => {
            detail.insert("id".to_owned(), json!(id));
        }
        SyncError::PlatformUnsupported { platform } => {
            detail.insert("platform".to_owned(), json!(platform));
        }
        SyncError::AliasInPath { path } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        SyncError::ProtectedPath { path } => {
            detail.insert("path".to_owned(), json!(path));
        }
        SyncError::ApplyPending { id, to_version } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("to_version".to_owned(), json!(to_version));
        }
        SyncError::PlanChanged {
            digest,
            unconfirmed,
        } => {
            detail.insert("digest".to_owned(), json!(digest));
            detail.insert("unconfirmed".to_owned(), json!(unconfirmed));
        }
        SyncError::Unverified { what } => {
            detail.insert("what".to_owned(), json!(what));
        }
        SyncError::VersionNotInProject {
            version_id,
            project_id,
        } => {
            detail.insert("version_id".to_owned(), json!(version_id));
            detail.insert("project_id".to_owned(), json!(project_id));
        }
        SyncError::VersionUnavailable { version_id }
        | SyncError::BackfillUnavailable { version_id }
        | SyncError::RollbackTargetUnlisted { version_id } => {
            detail.insert("version_id".to_owned(), json!(version_id));
        }
        SyncError::PackHashMismatch { expected, actual } => {
            detail.insert("expected".to_owned(), json!(expected));
            detail.insert("actual".to_owned(), json!(actual));
        }
        SyncError::DiskSpace { needed, available } => {
            detail.insert("needed".to_owned(), json!(needed));
            detail.insert("available".to_owned(), json!(available));
        }
        SyncError::LevelUnsupported { level } => {
            detail.insert("field".to_owned(), json!("level"));
            detail.insert("value".to_owned(), json!(level));
        }
        SyncError::NoRollbackTarget | SyncError::AdoptUnavailable => {}
    }
}

/// 实例 id、名称、设置与侧栏固定的问题是调用方传错了参数，不论从哪个命令冒上来都报 invalid_argument：
/// 崩溃诊断、启动日志、Mod 与历史这些命令不经实例领域自己的映射。
///
/// 存档备份的几种失败前端要分别处理（备份坏了、存档里有打不进包的项、存档开着、恢复只做了一半），各自成码；备份索引读不懂与
/// 实例里别的启动器 JSON 读不懂是同一类问题，沿用 json_file_invalid。
fn instance_code(err: &InstanceError) -> &'static str {
    match err {
        InstanceError::InvalidId { .. }
        | InstanceError::InvalidName { .. }
        | InstanceError::InvalidSettings { .. }
        | InstanceError::InvalidPins { .. }
        | InstanceError::InvalidBackupArgument { .. } => code::INVALID_ARGUMENT,
        InstanceError::BackupArchive { .. }
        | InstanceError::BackupEntryUnsafe { .. }
        | InstanceError::BackupLevelUnreadable { .. } => code::WORLD_BACKUP_CORRUPT,
        InstanceError::BackupIndexInvalid { .. } => code::JSON_FILE_INVALID,
        InstanceError::WorldInUse { .. } => code::WORLD_IN_USE,
        InstanceError::WorldUnusable { .. } => code::WORLD_UNUSABLE,
        InstanceError::WorldEntryUnpackable { .. } => code::WORLD_ENTRY_UNPACKABLE,
        InstanceError::LevelDat { .. } => code::LEVEL_DAT_UNREADABLE,
        InstanceError::RestoreNotPlaced { .. } => code::WORLD_RESTORE_INCOMPLETE,
        InstanceError::Cancelled => code::CANCELLED,
        _ => code::INSTANCE_FAILED,
    }
}

fn modpack_code(err: &ModpackError) -> &'static str {
    match err {
        ModpackError::UnsupportedExtension { .. } => code::MODPACK_UNSUPPORTED_EXTENSION,
        ModpackError::ManifestMissing { .. } => code::MODPACK_MANIFEST_MISSING,
        ModpackError::ManifestInvalid { .. } | ModpackError::DuplicatePath { .. } => {
            code::MODPACK_MANIFEST_INVALID
        }
        ModpackError::Corrupt { .. } => code::MODPACK_CORRUPT,
        ModpackError::UnsupportedCompression { .. } => code::MODPACK_UNSUPPORTED_COMPRESSION,
        ModpackError::NotOptional { .. } => code::INVALID_ARGUMENT,
        ModpackError::UnsafePath { .. }
        | ModpackError::InstanceFileCollision { .. }
        | ModpackError::SymlinkEntry { .. } => code::MODPACK_UNSAFE_PATH,
        ModpackError::Io { .. } => code::IO,
        ModpackError::Cancelled => code::CANCELLED,
        ModpackError::ExportCheckFailed { .. } => code::MODPACK_EXPORT_CHECK_FAILED,
    }
}

fn base_code(err: &BaseError) -> &'static str {
    match err {
        BaseError::Io { .. } => code::IO,
        BaseError::HashMismatch { .. } => code::HASH_MISMATCH,
        BaseError::MissingLocalAppData => code::DATA_DIR_MISSING,
        BaseError::InvalidProxy { .. } => code::INVALID_ARGUMENT,
        BaseError::HttpClientBuild(_)
        | BaseError::UrlParse { .. }
        | BaseError::UrlMissingHost(_)
        | BaseError::HashTaskJoin(_) => code::BASE,
    }
}

fn install_code(err: &InstallError) -> &'static str {
    match err {
        InstallError::LoaderVersionNotFound { .. } => code::LOADER_VERSION_NOT_FOUND,
        InstallError::Download(_) => code::DOWNLOAD_FAILED,
        InstallError::UnsafePath { .. } => code::INSTALL_UNSAFE_PATH,
        InstallError::LoaderLibraryMissing { .. } | InstallError::LoaderOutputDirMissing { .. } => {
            code::LOADER_LIBRARY_MISSING
        }
        _ => code::INSTALL_FAILED,
    }
}

fn mod_platform_code(err: &ModPlatformError) -> &'static str {
    match err {
        ModPlatformError::CurseForgeKeyMissing => code::CURSEFORGE_KEY_MISSING,
        ModPlatformError::ModStateConflict { .. } => code::MOD_STATE_CONFLICT,
        _ => code::MOD_PLATFORM_FAILED,
    }
}

/// 账户错误码：取 petalfall-auth 错误枚举的变体名，前端按它决定登录弹窗的失败态与文案。
pub fn auth_code(err: &AuthError) -> &'static str {
    match err {
        AuthError::Base(_) => "Base",
        AuthError::Http { .. } => "Http",
        AuthError::Parse { .. } => "Parse",
        AuthError::Response { .. } => "Response",
        AuthError::DeviceCodeExpired => "DeviceCodeExpired",
        AuthError::AuthorizationDeclined => "AuthorizationDeclined",
        AuthError::OAuth { .. } => "OAuth",
        AuthError::XstsBanned => "XstsBanned",
        AuthError::XstsNoXboxAccount => "XstsNoXboxAccount",
        AuthError::XstsRegionUnavailable => "XstsRegionUnavailable",
        AuthError::XstsAdultVerificationRequired(_) => "XstsAdultVerificationRequired",
        AuthError::XstsChildAccount => "XstsChildAccount",
        AuthError::XstsUnknown(_) => "XstsUnknown",
        AuthError::MinecraftProfileNotFound => "MinecraftProfileNotFound",
        AuthError::ReloginRequired => "ReloginRequired",
        AuthError::ServiceUnavailable { .. } => "ServiceUnavailable",
        AuthError::AppNotApproved => "AppNotApproved",
        AuthError::MsaClientIdMissing => "MsaClientIdMissing",
        AuthError::InvalidUsername(_) => "InvalidUsername",
        AuthError::Yggdrasil { .. } => "Yggdrasil",
        AuthError::AccountNotFound(_) => "AccountNotFound",
        AuthError::CredentialSerialize(_) => "CredentialSerialize",
        AuthError::CredentialDeserialize(_) => "CredentialDeserialize",
        AuthError::Dpapi { .. } => "Dpapi",
        // 取消在 From<CoreError> 里已先行转成 cancelled，这里与之保持一致。
        AuthError::Cancelled => code::CANCELLED,
        AuthError::YggdrasilNoProfile => "YggdrasilNoProfile",
        AuthError::NotYggdrasilServer { .. } => "NotYggdrasilServer",
        AuthError::OfflineStoreSerialize(_) => "OfflineStoreSerialize",
        AuthError::OfflineStoreDeserialize { .. } => "OfflineStoreDeserialize",
        AuthError::RateLimited { .. } => "RateLimited",
        AuthError::TextureRejected { .. } => "TextureRejected",
        AuthError::TextureUploadNotAllowed { .. } => "TextureUploadNotAllowed",
    }
}

/// XSTS 拒绝时微软返回的 XErr 码。固定码的变体在 petalfall-auth 里按码分出，这里还原成数值。
fn xerr(err: &AuthError) -> Option<i64> {
    match err {
        AuthError::XstsBanned => Some(2_148_916_227),
        AuthError::XstsNoXboxAccount => Some(2_148_916_233),
        AuthError::XstsRegionUnavailable => Some(2_148_916_235),
        AuthError::XstsAdultVerificationRequired(code) | AuthError::XstsUnknown(code) => {
            Some(*code)
        }
        AuthError::XstsChildAccount => Some(2_148_916_238),
        _ => None,
    }
}

/// 错误链上被拒绝的那次下载：平台、那一跳的地址与状态码。组合错误（多源耗尽、分片回退）里包着的也找出来。
fn credential_rejected(err: &DownloadError) -> Option<(CredentialRealm, &str, u16)> {
    match err {
        DownloadError::CredentialRejected { realm, url, status } => {
            Some((*realm, url.as_str(), *status))
        }
        DownloadError::AllSourcesExhausted { last, .. } => credential_rejected(last),
        DownloadError::ChunkedFallbackFailed {
            chunked, fallback, ..
        } => credential_rejected(fallback).or_else(|| credential_rejected(chunked)),
        _ => None,
    }
}

fn core_detail(err: &CoreError) -> Map<String, Value> {
    let mut detail = Map::new();
    match err {
        CoreError::Download(e) | CoreError::Install(InstallError::Download(e)) => {
            if let Some((realm, url, status)) = credential_rejected(e) {
                detail.insert("realm".to_owned(), json!(realm.code()));
                detail.insert("url".to_owned(), json!(url));
                detail.insert("status".to_owned(), json!(status));
            }
        }
        CoreError::Auth(auth) => {
            if let Some(code) = xerr(auth) {
                detail.insert("xerr".to_owned(), json!(code));
            }
            match auth {
                AuthError::OAuth { error, description } => {
                    detail.insert("error".to_owned(), json!(error));
                    detail.insert("description".to_owned(), json!(description));
                }
                AuthError::Yggdrasil {
                    error,
                    error_message,
                } => {
                    detail.insert("error".to_owned(), json!(error));
                    detail.insert("error_message".to_owned(), json!(error_message));
                }
                AuthError::AccountNotFound(uuid) => {
                    detail.insert("uuid".to_owned(), json!(uuid));
                }
                AuthError::NotYggdrasilServer { url, .. } => {
                    detail.insert("url".to_owned(), json!(url));
                }
                AuthError::OfflineStoreDeserialize { path, .. } => {
                    detail.insert("path".to_owned(), json!(path.display().to_string()));
                }
                // 原因链上没有 reqwest 错误，因而不会带 detail.network：服务故障不是本机连不上网，
                // 不该触发前端的连通性探测。
                AuthError::ServiceUnavailable { step, status } => {
                    detail.insert("step".to_owned(), json!(step));
                    detail.insert("status".to_owned(), json!(status));
                }
                // 同样没有 reqwest 错误：限流是服务器在拒绝，不是本机连不上网。
                AuthError::RateLimited { step, retry_after } => {
                    detail.insert("step".to_owned(), json!(step));
                    detail.insert("retry_after".to_owned(), json!(retry_after));
                }
                AuthError::TextureRejected {
                    status,
                    error,
                    message,
                } => {
                    detail.insert("status".to_owned(), json!(status));
                    detail.insert("error".to_owned(), json!(error));
                    detail.insert("error_message".to_owned(), json!(message));
                }
                AuthError::TextureUploadNotAllowed { texture } => {
                    detail.insert("texture".to_owned(), json!(texture));
                }
                _ => {}
            }
        }
        CoreError::OfflineFallbackRefused { account, reason } => {
            detail.insert("field".to_owned(), json!("offlineFallback"));
            detail.insert("reason".to_owned(), json!(reason.as_str()));
            detail.insert("account".to_owned(), json!(account));
        }
        CoreError::VersionNotInstalled { id } => {
            detail.insert("id".to_owned(), json!(id));
        }
        CoreError::Instance(InstanceError::InvalidId { id }) => {
            detail.insert("field".to_owned(), json!("id"));
            detail.insert("reason".to_owned(), json!("unsafe_id"));
            detail.insert("id".to_owned(), json!(id));
        }
        CoreError::Instance(InstanceError::InvalidName { name, violation }) => {
            detail.insert("field".to_owned(), json!("name"));
            insert_name_rule(&mut detail, name, *violation);
        }
        CoreError::Instance(InstanceError::InvalidSettings { field, reason }) => {
            detail.insert("field".to_owned(), json!(field));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::Instance(InstanceError::InvalidBackupArgument { field, reason }) => {
            detail.insert("field".to_owned(), json!(field));
            detail.insert("reason".to_owned(), json!(reason.code()));
        }
        CoreError::ProxyIncomplete => {
            detail.insert("reason".to_owned(), json!("proxy_incomplete"));
        }
        CoreError::Base(BaseError::InvalidProxy { url, .. }) => {
            detail.insert("reason".to_owned(), json!("bad_proxy_address"));
            detail.insert("url".to_owned(), json!(url));
        }
        CoreError::Instance(InstanceError::InvalidPins { reason, id }) => {
            detail.insert("field".to_owned(), json!("pins"));
            detail.insert("reason".to_owned(), json!(reason.code()));
            detail.insert("id".to_owned(), json!(id));
        }
        CoreError::NoJava { major } => {
            detail.insert("major".to_owned(), json!(major));
        }
        CoreError::ModVersionNotFound {
            platform,
            project_id,
            version_id,
        } => {
            detail.insert("platform".to_owned(), json!(platform));
            detail.insert("project_id".to_owned(), json!(project_id));
            detail.insert("version_id".to_owned(), json!(version_id));
        }
        CoreError::InvalidProjectId {
            platform,
            project_id,
        } => {
            detail.insert("platform".to_owned(), json!(platform));
            detail.insert("project_id".to_owned(), json!(project_id));
        }
        CoreError::WorldNotFound { version_id, world } => {
            detail.insert("version_id".to_owned(), json!(version_id));
            detail.insert("world".to_owned(), json!(world));
        }
        CoreError::WorldNameUnencodable {
            version_id,
            world,
            ch,
        } => {
            detail.insert("version_id".to_owned(), json!(version_id));
            detail.insert("world".to_owned(), json!(world));
            detail.insert("char".to_owned(), json!(ch.to_string()));
        }
        CoreError::WorldBackupNotFound {
            version_id,
            world,
            file,
        } => {
            detail.insert("id".to_owned(), json!(version_id));
            detail.insert("world".to_owned(), json!(world));
            detail.insert("file".to_owned(), json!(file));
        }
        CoreError::Instance(
            InstanceError::BackupArchive { path, reason }
            | InstanceError::BackupLevelUnreadable { path, reason }
            | InstanceError::LevelDat { path, reason },
        ) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::Instance(InstanceError::BackupEntryUnsafe {
            path,
            entry,
            reason,
        }) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("entry".to_owned(), json!(entry));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::Instance(
            InstanceError::BackupIndexInvalid { path, .. } | InstanceError::WorldInUse { path },
        ) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::Instance(InstanceError::WorldUnusable { path, problem }) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("problem".to_owned(), json!(problem.code()));
            match problem {
                WorldProblem::Archive(reason) => {
                    detail.insert("reason".to_owned(), json!(reason));
                }
                WorldProblem::NoWorld => {}
                WorldProblem::Level { world, cause } => {
                    detail.insert("world".to_owned(), json!(world));
                    detail.insert("reason".to_owned(), json!(cause));
                }
                WorldProblem::Entry { entry, rule } => {
                    detail.insert("entry".to_owned(), json!(entry));
                    detail.insert("rule".to_owned(), json!(rule));
                }
                WorldProblem::Gone(world) => {
                    detail.insert("world".to_owned(), json!(world));
                }
            }
        }
        CoreError::Instance(InstanceError::WorldEntryUnpackable { path, entry, rule }) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("entry".to_owned(), json!(entry));
            detail.insert("rule".to_owned(), json!(rule));
        }
        CoreError::Instance(InstanceError::RestoreNotPlaced { world_dir, staged }) => {
            detail.insert("path".to_owned(), json!(world_dir.display().to_string()));
            detail.insert("staged".to_owned(), json!(staged.display().to_string()));
        }
        CoreError::UnsafeFileName {
            platform,
            file_name,
        }
        | CoreError::ModFileUnsupported {
            platform,
            file_name,
        } => {
            detail.insert("platform".to_owned(), json!(platform));
            detail.insert("file_name".to_owned(), json!(file_name));
        }
        CoreError::FileDistributionBlocked { files } => {
            let files: Vec<BlockedFileDto> = files.iter().map(BlockedFileDto::from).collect();
            detail.insert("files".to_owned(), json!(files));
        }
        CoreError::ClaimFolderInvalid { path, .. } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::InstanceNameInvalid { name, rule } => insert_name_rule(&mut detail, name, *rule),
        CoreError::BaseVersionOccupied {
            id, inherited_by, ..
        } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("inherited_by".to_owned(), json!(inherited_by));
        }
        CoreError::JsonFileInvalid { path, .. } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::Modpack(modpack) => match modpack {
            ModpackError::UnsupportedExtension { path }
            | ModpackError::ManifestMissing { path }
            | ModpackError::Corrupt { path, .. }
            | ModpackError::Io { path, .. } => {
                detail.insert("path".to_owned(), json!(path.display().to_string()));
            }
            ModpackError::ManifestInvalid { document, reason } => {
                detail.insert("document".to_owned(), json!(document));
                detail.insert("reason".to_owned(), json!(reason));
            }
            ModpackError::UnsafePath { path, .. }
            | ModpackError::InstanceFileCollision { path, .. }
            | ModpackError::SymlinkEntry { path }
            | ModpackError::DuplicatePath { path }
            | ModpackError::NotOptional { path } => {
                detail.insert("path".to_owned(), json!(path));
            }
            ModpackError::UnsupportedCompression {
                path,
                entry,
                method,
            } => {
                detail.insert("path".to_owned(), json!(path.display().to_string()));
                detail.insert("entry".to_owned(), json!(entry));
                detail.insert("method".to_owned(), json!(method));
            }
            ModpackError::ExportCheckFailed { path, reason } => {
                detail.insert("path".to_owned(), json!(path.display().to_string()));
                detail.insert("reason".to_owned(), json!(reason));
            }
            ModpackError::Cancelled => {}
        },
        CoreError::ModpackExportUnsupported { id, reason, loader } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("reason".to_owned(), json!(reason));
            if let Some(loader) = loader {
                detail.insert("loader".to_owned(), json!(loader));
            }
        }
        CoreError::ConfigIo { path, .. } | CoreError::ConfigParse { path, .. } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::Base(BaseError::Io { path, .. })
        | CoreError::GpuPreferenceWrite { path, .. } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::LocalModRefused { path, reason } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            insert_reason(&mut detail, reason);
        }
        CoreError::LocalPackRefused { path, reason } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            insert_reason(&mut detail, reason);
        }
        CoreError::PackSettingsMissing { kind } => {
            detail.insert("kind".to_owned(), json!(pack_kind_name(*kind)));
        }
        CoreError::Fetch { url, .. }
        | CoreError::FeedParse { url, .. }
        | CoreError::FeedTooLarge { url, .. } => {
            detail.insert("url".to_owned(), json!(url));
        }
        CoreError::RemotePack { url, reason } => {
            detail.insert("url".to_owned(), json!(url));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::InvalidServerAddress { address, reason } => {
            detail.insert("address".to_owned(), json!(address));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::ServerNotPinned { address } => {
            detail.insert("address".to_owned(), json!(address));
        }
        CoreError::Launch(LaunchError::QuickPlayUnsupported { version, mode }) => {
            detail.insert("version_id".to_owned(), json!(version));
            detail.insert("mode".to_owned(), json!(mode.as_str()));
        }
        CoreError::InvalidGameDirectory { path, problem } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("problem".to_owned(), json!(problem.code()));
        }
        CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            written_by,
        } => {
            detail.extend(data_too_new_fields(
                path,
                *found,
                *supported,
                written_by.as_deref(),
            ));
        }
        CoreError::DataFormatUnreadable { path, reason } => {
            detail.extend(data_format_unreadable_fields(path, reason));
        }
        CoreError::NotRepairable { id, reason } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert(
                "reason".to_owned(),
                json!(RepairRefusalDto::from(reason.as_ref())),
            );
        }
        CoreError::InstanceMoveBlocked { id, blocker } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("blocker".to_owned(), move_blocker_json(blocker));
        }
        CoreError::InstanceCloneBlocked { id, blocker } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("blocker".to_owned(), clone_blocker_json(blocker));
        }
        CoreError::InstanceUpgradeBlocked { id, blocker } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("blocker".to_owned(), upgrade_blocker_json(blocker));
        }
        CoreError::UpgradeNotRevertible { id, reason } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::UpgradeRevertFailed { id, revert, .. } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert(
                "revert".to_owned(),
                json!(petalfall_base::error_with_causes(revert.as_ref())),
            );
        }
        CoreError::InstanceMoveVerifyFailed { path } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::Install(InstallError::UnsafePath { entry, path, .. }) => {
            detail.insert("entry".to_owned(), json!(entry));
            detail.insert("path".to_owned(), json!(path));
        }
        CoreError::Install(
            InstallError::LoaderLibraryMissing { path }
            | InstallError::LoaderOutputDirMissing { path },
        ) => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        // OptiFine 装不上的几种原因同归 install_failed，界面按 reason 写出是哪一种。
        CoreError::Install(InstallError::OptiFineBuildNotFound {
            mc_version,
            edition,
        }) => {
            detail.insert("reason".to_owned(), json!("optifine_build_not_found"));
            detail.insert("mc_version".to_owned(), json!(mc_version));
            detail.insert("edition".to_owned(), json!(edition));
        }
        CoreError::Install(InstallError::OptiFineLoaderUnsupported { loader }) => {
            detail.insert("reason".to_owned(), json!("optifine_loader_unsupported"));
            detail.insert("loader".to_owned(), json!(loader));
        }
        CoreError::Install(InstallError::OptiFineForgeIncompatible {
            edition,
            forge_version,
        }) => {
            detail.insert("reason".to_owned(), json!("optifine_forge_incompatible"));
            detail.insert("edition".to_owned(), json!(edition));
            detail.insert("forge_version".to_owned(), json!(forge_version));
        }
        CoreError::Install(InstallError::OptiFineJarMismatch {
            expected, found, ..
        }) => {
            detail.insert("reason".to_owned(), json!("optifine_jar_mismatch"));
            detail.insert("expected".to_owned(), json!(expected));
            detail.insert("found".to_owned(), json!(found));
        }
        CoreError::Install(InstallError::OptiFinePatchFailed { status, .. }) => {
            detail.insert("reason".to_owned(), json!("optifine_patch_failed"));
            detail.insert("exit_code".to_owned(), json!(status));
        }
        // 版本清单、加载器列表、版本 JSON 这类元数据没取到。列版本时也会报，那时没有在安装什么，
        // 界面的译文不能照 install_failed 的通用说法写成「安装未完成」。
        CoreError::Install(
            InstallError::Http { .. }
            | InstallError::NoResponse { .. }
            | InstallError::ResponseTooLarge { .. }
            | InstallError::AllSourcesFailed { .. },
        ) => {
            detail.insert("stage".to_owned(), json!("metadata"));
        }
        CoreError::JavaPathInvalid { path, reason, .. } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("reason".to_owned(), json!(reason.code()));
        }
        CoreError::JavaRuntimeIncomplete { path, missing } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("missing".to_owned(), json!(missing));
        }
        CoreError::TemplateSourceEmpty { id } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("files".to_owned(), json!(TEMPLATE_FILES));
        }
        CoreError::ServerListInvalid { path, .. } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
        }
        CoreError::GameSettingsTargetShared { id }
        | CoreError::GameSettingsBackupMissing { id } => {
            detail.insert("id".to_owned(), json!(id));
        }
        CoreError::CoverImage(image) => {
            if !matches!(image, CoverImageError::Encode(_)) {
                detail.insert("field".to_owned(), json!("path"));
            }
            detail.insert("reason".to_owned(), json!(image.code()));
        }
        CoreError::SkinFile(file) => {
            if !matches!(file, SkinFileError::Encode { .. }) {
                detail.insert("field".to_owned(), json!("path"));
            }
            detail.insert("reason".to_owned(), json!(file.code()));
            if let SkinFileError::BadSize { width, height, .. } = file {
                detail.insert("width".to_owned(), json!(width));
                detail.insert("height".to_owned(), json!(height));
            }
        }
        CoreError::SkinChangeRefused { uuid, reason } => {
            detail.insert("field".to_owned(), json!("accountUuid"));
            detail.insert("reason".to_owned(), json!(reason.as_str()));
            detail.insert("uuid".to_owned(), json!(uuid));
        }
        CoreError::NotHiddenVersion { id } => {
            detail.insert("field".to_owned(), json!("id"));
            detail.insert("reason".to_owned(), json!("not_hidden_version"));
            detail.insert("id".to_owned(), json!(id));
        }
        CoreError::BisectUnsupported { version_id, reason } => {
            detail.insert("id".to_owned(), json!(version_id));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::BisectNoSpace {
            path,
            needed,
            available,
        } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("needed".to_owned(), json!(needed));
            detail.insert("available".to_owned(), json!(available));
        }
        CoreError::ForeignInstanceInvalid { path, reason } => {
            detail.insert("path".to_owned(), json!(path.display().to_string()));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::ForeignInstanceUnsupported { dir, reason } => {
            detail.insert("dir".to_owned(), json!(dir.display().to_string()));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::PackSync(sync) => pack_sync_detail(sync, &mut detail),
        CoreError::PackFileUnavailable {
            platform,
            project_id,
            file_id,
            state,
        } => {
            detail.insert("platform".to_owned(), json!(platform));
            detail.insert("project_id".to_owned(), json!(project_id));
            detail.insert("file_id".to_owned(), json!(file_id));
            detail.insert("state".to_owned(), json!(state));
        }
        CoreError::PackLinkInvalid { url, reason } => {
            detail.insert("url".to_owned(), json!(url));
            detail.insert("reason".to_owned(), json!(reason));
        }
        CoreError::PackHashMismatch { expected, actual } => {
            detail.insert("expected".to_owned(), json!(expected));
            detail.insert("actual".to_owned(), json!(actual));
        }
        CoreError::PackUpdatesSuspended { scope, platform } => {
            detail.insert("scope".to_owned(), json!(scope));
            detail.insert("platform".to_owned(), json!(platform));
        }
        CoreError::PackPreviewStale { id } => {
            detail.insert("id".to_owned(), json!(id));
        }
        CoreError::PackRevoked { id, scope } => {
            detail.insert("id".to_owned(), json!(id));
            detail.insert("scope".to_owned(), json!(scope));
        }
        CoreError::SignedSync(signed) => signed_sync_detail(signed, &mut detail),
        _ => {}
    }
    detail
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_core::data_format::JsonKind;
    use petalfall_core::{
        BrokenReason, DraftKind, IncompleteKind, IncompleteMarker, OfflineFallbackRefusal,
        Readable, SkinChangeRefusal,
    };
    use std::path::PathBuf;

    #[test]
    fn serializes_as_object_and_omits_absent_detail() {
        let err = CommandError::invalid_argument("未知加载器 rift");
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            json!({ "code": "invalid_argument", "message": "未知加载器 rift" })
        );
    }

    #[test]
    fn cancellation_from_any_layer_maps_to_cancelled() {
        let from_install: CommandError = InstallError::Download(DownloadError::Cancelled).into();
        assert_eq!(from_install.code, code::CANCELLED);
        assert!(from_install.detail.is_none());

        let from_java: CommandError = JavaError::Cancelled.into();
        assert!(from_java.is_cancelled());

        // 借用转换同样先认取消，不把取消报成下载失败
        let borrowed = CommandError::describe(&CoreError::from(InstallError::Download(
            DownloadError::Cancelled,
        )));
        assert_eq!(borrowed, CommandError::cancelled());
    }

    #[test]
    fn auth_errors_use_variant_names_and_carry_xerr() {
        let err: CommandError = AuthError::XstsChildAccount.into();
        assert_eq!(err.code, "XstsChildAccount");
        assert_eq!(
            err.detail.as_ref().unwrap()["xerr"],
            json!(2_148_916_238_i64)
        );

        let unknown: CommandError = AuthError::XstsUnknown(2_148_916_299).into();
        assert_eq!(unknown.code, "XstsUnknown");
        assert_eq!(unknown.detail.unwrap()["xerr"], json!(2_148_916_299_i64));

        let expired: CommandError = AuthError::DeviceCodeExpired.into();
        assert_eq!(expired.code, "DeviceCodeExpired");
        assert!(expired.detail.is_none(), "无 XErr、无原因链时不带 detail");

        let oauth: CommandError = AuthError::OAuth {
            error: "invalid_client".into(),
            description: "AADSTS700016".into(),
        }
        .into();
        assert_eq!(oauth.code, "OAuth");
        assert_eq!(oauth.detail.unwrap()["description"], json!("AADSTS700016"));
    }

    #[test]
    fn new_auth_variants_map_to_variant_names_with_parameters() {
        let cancelled: CommandError = AuthError::Cancelled.into();
        assert_eq!(cancelled.code, code::CANCELLED);
        assert_eq!(auth_code(&AuthError::Cancelled), code::CANCELLED);

        let no_profile: CommandError = AuthError::YggdrasilNoProfile.into();
        assert_eq!(no_profile.code, "YggdrasilNoProfile");

        let not_server: CommandError = AuthError::NotYggdrasilServer {
            url: "https://example.com/".into(),
            detail: "缺少 meta".into(),
        }
        .into();
        assert_eq!(not_server.code, "NotYggdrasilServer");
        assert_eq!(
            not_server.detail.unwrap()["url"],
            json!("https://example.com/")
        );

        let broken: CommandError = AuthError::OfflineStoreDeserialize {
            path: PathBuf::from("C:/data/offline_accounts.json"),
            source: serde_json::from_str::<Value>("{").unwrap_err(),
        }
        .into();
        assert_eq!(broken.code, "OfflineStoreDeserialize");
        let detail = broken.detail.unwrap();
        assert_eq!(detail["path"], json!("C:/data/offline_accounts.json"));
        assert_eq!(detail["causes"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn login_outage_and_unapproved_app_map_to_their_own_codes() {
        let outage: CommandError = AuthError::ServiceUnavailable {
            step: "XSTS 授权",
            status: 503,
        }
        .into();
        assert_eq!(outage.code, "ServiceUnavailable");
        assert_eq!(outage.message, "登录服务暂时不可用（XSTS 授权：HTTP 503）");
        let detail = outage.detail.unwrap();
        assert_eq!(detail, json!({ "step": "XSTS 授权", "status": 503 }));
        // 不是本机网络问题：不带 network，前端不去探测连通性。
        assert!(detail.get("network").is_none());

        let throttled: CommandError = AuthError::ServiceUnavailable {
            step: "获取游戏档案",
            status: 429,
        }
        .into();
        assert_eq!(throttled.detail.unwrap()["status"], json!(429));

        let unapproved: CommandError = AuthError::AppNotApproved.into();
        assert_eq!(unapproved.code, "AppNotApproved");
        assert!(unapproved.detail.is_none());
        assert!(unapproved.message.contains("Invalid app registration"));

        let missing: CommandError = AuthError::MsaClientIdMissing.into();
        assert_eq!(missing.code, "MsaClientIdMissing");
        assert!(missing.detail.is_none());
    }

    #[test]
    fn refused_offline_fallback_is_an_invalid_argument_naming_the_reason() {
        for (reason, wire) in [
            (OfflineFallbackRefusal::OfflineAccount, "offline_account"),
            (OfflineFallbackRefusal::ReloginRequired, "relogin_required"),
            (OfflineFallbackRefusal::NoRecentFailure, "no_recent_failure"),
        ] {
            let err: CommandError = CoreError::OfflineFallbackRefused {
                account: "PetalPlayer".into(),
                reason,
            }
            .into();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
            assert!(err
                .message
                .starts_with("PetalPlayer 无法以离线方式进单人："));
            assert_eq!(
                err.detail.unwrap(),
                json!({ "field": "offlineFallback", "reason": wire, "account": "PetalPlayer" })
            );
        }
    }

    #[test]
    fn core_variants_map_to_stable_codes_with_parameters() {
        let no_java: CommandError = CoreError::NoJava { major: 21 }.into();
        assert_eq!(no_java.code, code::JAVA_MISSING);
        assert_eq!(no_java.detail.unwrap()["major"], json!(21));

        let missing: CommandError = CoreError::VersionNotInstalled {
            id: "1.20.1-Forge".into(),
        }
        .into();
        assert_eq!(missing.code, code::VERSION_NOT_INSTALLED);
        assert_eq!(missing.detail.unwrap()["id"], json!("1.20.1-Forge"));

        let loader: CommandError = InstallError::LoaderVersionNotFound {
            loader: "NeoForge",
            game_version: "1.21".into(),
        }
        .into();
        assert_eq!(loader.code, code::LOADER_VERSION_NOT_FOUND);
    }

    #[test]
    fn discover_errors_map_to_codes_with_parameters() {
        let world: CommandError = CoreError::WorldNotFound {
            version_id: "生存".into(),
            world: "新的世界".into(),
        }
        .into();
        assert_eq!(world.code, code::WORLD_NOT_FOUND);
        let detail = world.detail.unwrap();
        assert_eq!(detail["version_id"], json!("生存"));
        assert_eq!(detail["world"], json!("新的世界"));

        let unencodable: CommandError = CoreError::WorldNameUnencodable {
            version_id: "生存".into(),
            world: "㐂の森".into(),
            ch: '㐂',
        }
        .into();
        assert_eq!(unencodable.code, code::WORLD_NAME_UNENCODABLE);
        assert!(
            unencodable.message.contains("「㐂」"),
            "{}",
            unencodable.message
        );
        let detail = unencodable.detail.unwrap();
        assert_eq!(detail["version_id"], json!("生存"));
        assert_eq!(detail["world"], json!("㐂の森"));
        assert_eq!(detail["char"], json!("㐂"));

        let blocked: CommandError = CoreError::FileDistributionBlocked {
            files: vec![
                petalfall_core::BlockedFile {
                    project_id: 900_001,
                    file_id: 5_000_001,
                    file_name: "a.jar".into(),
                    web_url: "https://www.curseforge.com/minecraft/mc-mods/a/files/5000001".into(),
                    destination: "mods/a.jar".into(),
                    sha1: Some("0f4a890d07402280686a518579fa9fa02309e315".into()),
                    fingerprint: 0,
                    size: Some(1024),
                },
                petalfall_core::BlockedFile {
                    project_id: 900_002,
                    file_id: 5_000_002,
                    file_name: "b.jar".into(),
                    web_url: "https://www.curseforge.com/minecraft/texture-packs/b/files/5000002"
                        .into(),
                    destination: "resourcepacks/b.jar".into(),
                    sha1: None,
                    fingerprint: 4_294_967_295,
                    size: None,
                },
            ],
        }
        .into();
        assert_eq!(blocked.code, code::DISTRIBUTION_BLOCKED);
        assert_eq!(
            blocked.message,
            "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：a.jar、b.jar"
        );
        assert_eq!(
            blocked.detail.unwrap()["files"],
            json!([
                {
                    "project_id": 900_001, "file_id": 5_000_001, "file_name": "a.jar",
                    "web_url": "https://www.curseforge.com/minecraft/mc-mods/a/files/5000001",
                    "destination": "mods/a.jar",
                    "sha1": "0f4a890d07402280686a518579fa9fa02309e315",
                    "fingerprint": 0, "size": 1024
                },
                {
                    "project_id": 900_002, "file_id": 5_000_002, "file_name": "b.jar",
                    "web_url": "https://www.curseforge.com/minecraft/texture-packs/b/files/5000002",
                    "destination": "resourcepacks/b.jar",
                    "sha1": null, "fingerprint": 4_294_967_295_u64, "size": null
                }
            ])
        );

        let unsafe_name: CommandError = CoreError::UnsafeFileName {
            platform: "Modrinth",
            file_name: "../x.jar".into(),
        }
        .into();
        assert_eq!(unsafe_name.code, code::UNSAFE_FILE_NAME);
        assert_eq!(unsafe_name.detail.unwrap()["file_name"], json!("../x.jar"));

        let not_jar: CommandError = CoreError::ModFileUnsupported {
            platform: "CurseForge",
            file_name: "voxelmap-1.12.2.litemod".into(),
        }
        .into();
        assert_eq!(not_jar.code, code::MOD_FILE_UNSUPPORTED);
        assert_eq!(
            not_jar.message,
            "CurseForge 返回的文件 voxelmap-1.12.2.litemod 不是 .jar，已拒绝安装。当前版本只支持 .jar 格式的 Mod"
        );
        let detail = not_jar.detail.unwrap();
        assert_eq!(detail["platform"], json!("CurseForge"));
        assert_eq!(detail["file_name"], json!("voxelmap-1.12.2.litemod"));

        let target: CommandError =
            CoreError::InvalidResourceTarget("数据包要指明存档".into()).into();
        assert_eq!(target.code, code::INVALID_ARGUMENT);

        let project: CommandError = CoreError::InvalidProjectId {
            platform: "CurseForge",
            project_id: "jei".into(),
        }
        .into();
        assert_eq!(project.code, code::INVALID_ARGUMENT);
        assert_eq!(project.detail.unwrap()["project_id"], json!("jei"));
    }

    /// 前端认得「Mod 文件不是 .jar」这个码：ipc 里声明了同一个码，任务失败原因给了它的说法。两边各写一份，改了一边这里就失败。
    #[test]
    fn front_end_knows_the_mod_file_unsupported_code() {
        let ipc = include_str!("../../../src/ipc/mods.ts");
        assert!(
            ipc.contains(&format!(
                "export const MOD_FILE_UNSUPPORTED_ERROR_CODE = \"{}\";",
                code::MOD_FILE_UNSUPPORTED
            )),
            "app/src/ipc/mods.ts 里的错误码与后端不一致"
        );
        let tasks = include_str!("../../../src/copy/tasks.ts");
        assert!(
            tasks.contains(&format!("case \"{}\":", code::MOD_FILE_UNSUPPORTED)),
            "app/src/copy/tasks.ts 的任务失败原因里没有这个码的说法"
        );
    }

    #[test]
    fn modpack_errors_map_to_codes_with_parameters() {
        let name: CommandError = CoreError::InstanceNameInvalid {
            name: "CON".into(),
            rule: petalfall_core::NameViolation::ReservedByWindows,
        }
        .into();
        assert_eq!(name.code, code::INSTANCE_NAME_INVALID);
        let detail = name.detail.unwrap();
        assert_eq!(detail["name"], json!("CON"));
        assert_eq!(detail["rule"], json!("reserved"));

        let unsafe_path: CommandError = CoreError::from(ModpackError::UnsafePath {
            path: "overrides/../evil.txt".into(),
            source: petalfall_core::PathValidationError::ParentTraversal,
        })
        .into();
        assert_eq!(unsafe_path.code, code::MODPACK_UNSAFE_PATH);
        let detail = unsafe_path.detail.unwrap();
        assert_eq!(detail["path"], json!("overrides/../evil.txt"));
        assert_eq!(detail["causes"], json!(["路径含父目录组件 '..'"]));

        // 前端对这个错误码没有统一说法，界面上显示的就是这句原文：出路要写在里面。
        let collision: CommandError = CoreError::from(ModpackError::InstanceFileCollision {
            path: "overrides/周末包.json".into(),
            instance: "周末包".into(),
        })
        .into();
        assert_eq!(collision.code, code::MODPACK_UNSAFE_PATH);
        assert_eq!(
            collision.message,
            "整合包中的 overrides/周末包.json 与实例「周末包」自身的版本文件（版本 JSON、主 jar 或 natives 目录）冲突。请更换实例名后重新导入"
        );
        assert_eq!(
            collision.detail.unwrap()["path"],
            json!("overrides/周末包.json")
        );

        // 同样没有统一说法、显示原文的一条：是哪个版本、它是什么、该怎么办都要在这句里。
        let occupied: CommandError = CoreError::BaseVersionOccupied {
            id: "1.20.1".into(),
            wanted: "原版 1.20.1".into(),
            found: "已安装 Forge".into(),
            inherited_by: Vec::new(),
            claimed: true,
        }
        .into();
        assert_eq!(occupied.code, code::MODPACK_BASE_OCCUPIED);
        assert_eq!(
            occupied.message,
            "游戏目录中已存在名为「1.20.1」的版本，该版本已安装 Forge，不是此整合包需要的原版 1.20.1。导入将替换该版本的文件。请先重命名该版本再导入"
        );
        let detail = occupied.detail.unwrap();
        assert_eq!(detail["id"], json!("1.20.1"));
        assert_eq!(detail["inherited_by"], json!([]));
        assert_eq!(detail.as_object().unwrap().len(), 2);

        // 有别的版本直接继承着它时它改不了名，原文里的出路换成先把继承它的版本移走或删掉，detail 带上是哪些。
        let inherited: CommandError = CoreError::BaseVersionOccupied {
            id: "fabric-loader-0.15.0-1.20.1".into(),
            wanted: "加载器 Fabric 0.15.0".into(),
            found: "已安装 Quilt".into(),
            inherited_by: vec!["叠加一".into(), "叠加二".into()],
            claimed: false,
        }
        .into();
        assert_eq!(inherited.code, code::MODPACK_BASE_OCCUPIED);
        assert_eq!(
            inherited.message,
            "游戏目录中已存在名为「fabric-loader-0.15.0-1.20.1」的版本，该版本已安装 Quilt，不是此整合包需要的加载器 Fabric 0.15.0。该版本被「叠加一」、「叠加二」继承，导入将替换该版本的文件。如需导入此整合包，请先移走或删除继承它的版本"
        );
        let detail = inherited.detail.unwrap();
        assert_eq!(detail["id"], json!("fabric-loader-0.15.0-1.20.1"));
        assert_eq!(detail["inherited_by"], json!(["叠加一", "叠加二"]));
        // 目录是玩家的还是启动器落下的只写进原文，detail 里没有这一项。
        assert_eq!(detail.as_object().unwrap().len(), 2);

        let invalid: CommandError = CoreError::from(ModpackError::ManifestInvalid {
            document: "manifest.json",
            reason: "加载器 rift-1.0 不支持".into(),
        })
        .into();
        assert_eq!(invalid.code, code::MODPACK_MANIFEST_INVALID);
        assert_eq!(invalid.detail.unwrap()["document"], json!("manifest.json"));

        let duplicate: CommandError = CoreError::from(ModpackError::DuplicatePath {
            path: "mods/a.jar".into(),
        })
        .into();
        assert_eq!(duplicate.code, code::MODPACK_MANIFEST_INVALID);

        let link: CommandError = CoreError::from(ModpackError::SymlinkEntry {
            path: "overrides/config".into(),
        })
        .into();
        assert_eq!(link.code, code::MODPACK_UNSAFE_PATH);

        let missing: CommandError = CoreError::from(ModpackError::ManifestMissing {
            path: PathBuf::from("D:/a.zip"),
        })
        .into();
        assert_eq!(missing.code, code::MODPACK_MANIFEST_MISSING);
        assert_eq!(missing.detail.unwrap()["path"], json!("D:/a.zip"));

        let cancelled: CommandError = CoreError::from(ModpackError::Cancelled).into();
        assert!(cancelled.is_cancelled());

        let compression: CommandError = CoreError::from(ModpackError::UnsupportedCompression {
            path: PathBuf::from("D:/包.zip"),
            entry: "overrides/mods/模组.jar".into(),
            method: 93,
        })
        .into();
        assert_eq!(compression.code, code::MODPACK_UNSUPPORTED_COMPRESSION);
        assert_eq!(
            compression.detail,
            Some(json!({ "path": "D:/包.zip", "entry": "overrides/mods/模组.jar", "method": 93 }))
        );

        let not_optional: CommandError = CoreError::from(ModpackError::NotOptional {
            path: "mods/core.jar".into(),
        })
        .into();
        assert_eq!(not_optional.code, code::INVALID_ARGUMENT);
        assert_eq!(
            not_optional.detail,
            Some(json!({ "path": "mods/core.jar" }))
        );

        let folder: CommandError = CoreError::ClaimFolderInvalid {
            path: PathBuf::from("C:/Users/Player/Downloads"),
            reason: "所选文件夹不存在".into(),
        }
        .into();
        assert_eq!(folder.code, code::IO);
        assert_eq!(folder.message, "所选文件夹不存在");
        assert_eq!(
            folder.detail,
            Some(json!({ "path": "C:/Users/Player/Downloads" }))
        );
    }

    /// CurseForge 拒绝下载密钥：不论直接冒上来、包在多源耗尽或分片回退里、还是从安装器的下载里来，码都是
    /// curseforge_key_rejected，detail 带平台、被拒那一跳的地址与状态码；没带密钥的 401 仍是普通下载失败。
    #[test]
    fn rejected_download_keys_map_to_their_own_code() {
        let cdn = "https://mediafilez.forgecdn.net/files/3040/523/jei.jar";
        let rejected = || DownloadError::CredentialRejected {
            realm: CredentialRealm::CurseForge,
            url: cdn.into(),
            status: 401,
        };
        let expected = json!({ "realm": "curseforge", "url": cdn, "status": 401 });
        for (label, err) in [
            ("直接", CoreError::Download(rejected())),
            (
                "多源耗尽",
                CoreError::Download(DownloadError::AllSourcesExhausted {
                    url: "https://edge.forgecdn.net/files/3040/523/jei.jar".into(),
                    last: Box::new(rejected()),
                }),
            ),
            (
                "分片回退",
                CoreError::Download(DownloadError::ChunkedFallbackFailed {
                    url: cdn.into(),
                    chunked: Box::new(DownloadError::Status {
                        url: cdn.into(),
                        status: 404,
                    }),
                    fallback: Box::new(rejected()),
                }),
            ),
            (
                "安装器",
                CoreError::Install(InstallError::Download(rejected())),
            ),
        ] {
            let mapped = CommandError::describe(&err);
            assert_eq!(mapped.code, code::CURSEFORGE_KEY_REJECTED, "{label}");
            assert_eq!(mapped.message, err.to_string(), "{label}");
            let detail = mapped.detail.unwrap();
            for key in ["realm", "url", "status"] {
                assert_eq!(detail[key], expected[key], "{label}：{key}");
            }
        }
        assert_eq!(
            CommandError::describe(&CoreError::Download(rejected())).message,
            format!("CurseForge 拒绝了下载密钥（HTTP 401）：{cdn}")
        );

        let plain: CommandError = DownloadError::Status {
            url: cdn.into(),
            status: 401,
        }
        .into();
        assert_eq!(plain.code, code::DOWNLOAD_FAILED);
        assert!(plain.detail.is_none_or(|d| d.get("realm").is_none()));

        for other in [
            DownloadError::InvalidCredential {
                realm: CredentialRealm::CurseForge,
            },
            DownloadError::TooManyRedirects { url: cdn.into() },
        ] {
            let mapped: CommandError = other.into();
            assert_eq!(mapped.code, code::DOWNLOAD_FAILED);
        }
    }

    #[test]
    fn modpack_export_errors_map_to_codes_with_parameters() {
        let unsupported: CommandError = CoreError::ModpackExportUnsupported {
            id: "光影版".into(),
            reason: petalfall_core::ExportBlock::LoaderUnsupported,
            loader: Some("OptiFine".into()),
        }
        .into();
        assert_eq!(unsupported.code, code::MODPACK_EXPORT_UNSUPPORTED);
        assert_eq!(
            unsupported.message,
            "整合包格式不支持 OptiFine，只支持 Fabric、Quilt、Forge、NeoForge"
        );
        assert_eq!(
            unsupported.detail,
            Some(json!({ "id": "光影版", "reason": "loader_unsupported", "loader": "OptiFine" }))
        );

        for (reason, wire) in [
            (
                petalfall_core::ExportBlock::VersionUnknown,
                "version_unknown",
            ),
            (
                petalfall_core::ExportBlock::LoaderVersionUnknown,
                "loader_version_unknown",
            ),
            (
                petalfall_core::ExportBlock::MultipleLoaders,
                "multiple_loaders",
            ),
            (petalfall_core::ExportBlock::Incomplete, "incomplete"),
        ] {
            let err: CommandError = CoreError::ModpackExportUnsupported {
                id: "生存".into(),
                reason,
                loader: None,
            }
            .into();
            assert_eq!(err.code, code::MODPACK_EXPORT_UNSUPPORTED);
            assert_eq!(
                err.detail,
                Some(json!({ "id": "生存", "reason": wire })),
                "{wire}"
            );
        }

        let check: CommandError = CoreError::from(ModpackError::ExportCheckFailed {
            path: PathBuf::from("D:/导出/樱花林.part.mrpack"),
            reason: "清单中有 2 个文件，应为 3 个".into(),
        })
        .into();
        assert_eq!(check.code, code::MODPACK_EXPORT_CHECK_FAILED);
        assert_eq!(
            check.message,
            "导出的整合包未通过回读校验：清单中有 2 个文件，应为 3 个"
        );
        assert_eq!(
            check.detail,
            Some(json!({
                "path": "D:/导出/樱花林.part.mrpack",
                "reason": "清单中有 2 个文件，应为 3 个"
            }))
        );
    }

    #[test]
    fn foreign_launcher_errors_map_to_codes_with_parameters() {
        use petalfall_core::{ForeignInvalidReason, ForeignUnsupportedReason};

        let invalid: CommandError = CoreError::ForeignInstanceInvalid {
            path: PathBuf::from("D:/Prism/instances/生存/mmc-pack.json"),
            reason: ForeignInvalidReason::PackFormat,
        }
        .into();
        assert_eq!(invalid.code, code::FOREIGN_INSTANCE_INVALID);
        assert_eq!(
            invalid.message,
            "无法解析 D:/Prism/instances/生存/mmc-pack.json：只支持格式版本 1"
        );
        assert_eq!(
            invalid.detail,
            Some(json!({
                "path": "D:/Prism/instances/生存/mmc-pack.json",
                "reason": { "kind": "pack_format" }
            }))
        );

        let unsupported: CommandError = CoreError::ForeignInstanceUnsupported {
            dir: PathBuf::from("D:/下载"),
            reason: ForeignUnsupportedReason::Unrecognized,
        }
        .into();
        assert_eq!(unsupported.code, code::FOREIGN_INSTANCE_UNSUPPORTED);
        assert_eq!(
            unsupported.message,
            "无法导入 D:/下载：未识别出其他启动器的实例"
        );
        assert_eq!(
            unsupported.detail,
            Some(json!({ "dir": "D:/下载", "reason": { "kind": "unrecognized" } }))
        );
    }

    #[test]
    fn system_variants_map_to_codes_with_parameters() {
        let dir: CommandError = CoreError::InvalidGameDirectory {
            path: PathBuf::from("D:/a!b/.minecraft"),
            problem: petalfall_core::GameDirProblem::ContainsBang,
        }
        .into();
        assert_eq!(dir.code, code::INVALID_GAME_DIRECTORY);
        let detail = dir.detail.unwrap();
        assert_eq!(detail["problem"], json!("contains_bang"));
        assert_eq!(detail["path"], json!("D:/a!b/.minecraft"));

        let address: CommandError = CoreError::InvalidServerAddress {
            address: "h:0".into(),
            reason: "端口须是 1 到 65535 的整数",
        }
        .into();
        assert_eq!(address.code, code::INVALID_ARGUMENT);
        assert_eq!(address.detail.unwrap()["address"], json!("h:0"));

        let not_pinned: CommandError = CoreError::ServerNotPinned {
            address: "play.example.cn:25566".into(),
        }
        .into();
        assert_eq!(not_pinned.code, "server_not_pinned");
        assert_eq!(not_pinned.message, "服务器「play.example.cn:25566」未固定");
        assert_eq!(
            not_pinned.detail,
            Some(json!({ "address": "play.example.cn:25566" }))
        );

        for (mode, name, message) in [
            (
                petalfall_core::QuickPlayMode::Singleplayer,
                "singleplayer",
                "版本 1.12.2 不支持直接进入存档（1.20 之前的版本没有 Quick Play）",
            ),
            (
                petalfall_core::QuickPlayMode::Multiplayer,
                "multiplayer",
                "版本 1.12.2 不支持直接加入服务器",
            ),
        ] {
            let unsupported: CommandError = LaunchError::QuickPlayUnsupported {
                version: "1.12.2".into(),
                mode,
            }
            .into();
            assert_eq!(unsupported.code, "quick_play_unsupported");
            assert_eq!(unsupported.message, message);
            assert_eq!(
                unsupported.detail,
                Some(json!({ "version_id": "1.12.2", "mode": name }))
            );
        }
        // 启动链路的其余失败仍是 launch_failed。
        let other: CommandError = LaunchError::MissingMainClass {
            version: "x".into(),
        }
        .into();
        assert_eq!(other.code, code::LAUNCH_FAILED);

        let memory: CommandError = CoreError::MemoryUnavailable.into();
        assert_eq!(memory.code, code::MEMORY_UNAVAILABLE);

        let phase: CommandError =
            CoreError::PhaseOrder("步骤 Template 不在这次的步骤表 [Metadata] 里".into()).into();
        assert_eq!(phase.code, code::INTERNAL);
        assert_eq!(
            phase.message,
            "任务的步骤顺序出错（程序缺陷）：步骤 Template 不在这次的步骤表 [Metadata] 里"
        );

        let feed: CommandError = CoreError::FeedParse {
            url: "https://x/news.json".into(),
            source: serde_json::from_str::<serde_json::Value>("{").unwrap_err(),
        }
        .into();
        assert_eq!(feed.code, code::FEED_INVALID);
        assert_eq!(feed.detail.unwrap()["url"], json!("https://x/news.json"));

        let oversized: CommandError = CoreError::FeedTooLarge {
            url: "https://x/releases".into(),
            size: 20_000_000,
            limit: 16_777_216,
        }
        .into();
        assert_eq!(oversized.code, code::FEED_INVALID);
        assert_eq!(
            oversized.detail.unwrap()["url"],
            json!("https://x/releases")
        );

        let pack: CommandError = CoreError::RemotePack {
            url: "https://cdn/pack.mrpack".into(),
            reason: "服务器不支持按范围读取".into(),
        }
        .into();
        assert_eq!(pack.code, code::REMOTE_PACK_UNREADABLE);
        let detail = pack.detail.unwrap();
        assert_eq!(detail["url"], json!("https://cdn/pack.mrpack"));
        assert_eq!(detail["reason"], json!("服务器不支持按范围读取"));

        let template: CommandError = CoreError::TemplateSourceEmpty {
            id: "樱花生存".into(),
        }
        .into();
        assert_eq!(template.code, code::TEMPLATE_SOURCE_EMPTY);
        assert_eq!(
            template.message,
            "实例 樱花生存 的游戏目录中尚无 options.txt 或服务器列表。请启动一次游戏后再保存"
        );
        assert_eq!(
            template.detail.unwrap(),
            json!({
                "id": "樱花生存",
                "files": ["options.txt", "servers.dat", "optionsof.txt", "optionsshaders.txt"],
            })
        );
    }

    /// 联网失败不论从哪个领域冒上来都带 detail.network；与网络无关的错误不带。
    #[tokio::test]
    async fn network_layer_failures_are_marked_in_detail() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_core::Petalfall::open(
            petalfall_core::PetalfallConfig::default(),
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let refused: CommandError = petalfall
            .probe_auth_server(&format!("http://127.0.0.1:{port}/api/yggdrasil/"))
            .await
            .unwrap_err()
            .into();
        assert_eq!(refused.detail.unwrap()["network"], json!("connect"));

        let local: CommandError = BaseError::Io {
            path: PathBuf::from("C:/data/tasks.json"),
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, "磁盘超时"),
        }
        .into();
        assert!(local.detail.unwrap().get("network").is_none());
    }

    /// 实例参数类问题不论从哪个命令冒上来都是 invalid_argument，detail 指出字段与取值：崩溃诊断、启动日志、
    /// Mod 与历史这些命令不经实例领域自己的映射，直接走通用转换。
    #[tokio::test]
    async fn instance_argument_errors_are_invalid_argument_on_every_path() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_core::Petalfall::open(
            petalfall_core::PetalfallConfig::default(),
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap();
        for id in [r"..\outside", "../outside", ".hidden", "a/b"] {
            let crash: CommandError = petalfall.last_crash(id).await.unwrap_err().into();
            let log: CommandError = petalfall.last_launch_log(id).await.unwrap_err().into();
            for err in [crash, log] {
                assert_eq!(err.code, code::INVALID_ARGUMENT, "{id}");
                assert_eq!(
                    err.detail,
                    Some(json!({ "field": "id", "reason": "unsafe_id", "id": id })),
                    "{id}"
                );
            }
        }

        let name: CommandError = InstanceError::InvalidName {
            name: "CON".into(),
            violation: petalfall_core::NameViolation::ReservedByWindows,
        }
        .into();
        assert_eq!(name.code, code::INVALID_ARGUMENT);
        assert_eq!(
            name.detail,
            Some(json!({ "field": "name", "rule": "reserved", "name": "CON" }))
        );

        let unreadable: CommandError = InstanceError::InvalidName {
            name: "空岛\u{1F338}".into(),
            violation: NameViolation::UnreadableByJava('\u{1F338}'),
        }
        .into();
        assert_eq!(
            unreadable.detail,
            Some(json!({
                "field": "name", "rule": "unreadable", "name": "空岛\u{1F338}", "char": "\u{1F338}"
            }))
        );

        let settings: CommandError = InstanceError::InvalidSettings {
            field: "memory_mb",
            reason: "不能小于 512".into(),
        }
        .into();
        assert_eq!(settings.code, code::INVALID_ARGUMENT);
        assert_eq!(
            settings.detail,
            Some(json!({ "field": "memory_mb", "reason": "不能小于 512" }))
        );

        let pins: CommandError = InstanceError::InvalidPins {
            reason: petalfall_core::PinsViolation::NotFound,
            id: Some("ghost".into()),
        }
        .into();
        assert_eq!(pins.code, code::INVALID_ARGUMENT);
        assert_eq!(
            pins.detail,
            Some(json!({ "field": "pins", "reason": "not_found", "id": "ghost" }))
        );
        let too_many: CommandError = InstanceError::InvalidPins {
            reason: petalfall_core::PinsViolation::TooMany,
            id: None,
        }
        .into();
        assert_eq!(
            too_many.detail,
            Some(json!({ "field": "pins", "reason": "too_many", "id": null }))
        );

        // 数据本身的问题仍是 instance_failed：不是调用方传错了参数。
        let broken: CommandError = InstanceError::Broken {
            id: "1.21".into(),
            reason: "缺少版本 JSON".into(),
        }
        .into();
        assert_eq!(broken.code, code::INSTANCE_FAILED);
    }

    /// 安装批次把单文件失败收成计数错误，原因链上挂的那条连不上时同样带 detail.network。
    #[tokio::test]
    async fn install_batch_failures_caused_by_the_network_are_marked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/a.jar",
            listener.local_addr().unwrap().port()
        );
        drop(listener);
        let refused = petalfall_base::http::build_client()
            .unwrap()
            .get(&url)
            .send()
            .await
            .unwrap_err();
        let batch = |cause: DownloadError| InstallError::BatchIncomplete {
            stage: "库",
            total: 40,
            failed: 3,
            cause: Box::new(cause),
        };

        let offline: CommandError = batch(DownloadError::AllSourcesExhausted {
            url: url.clone(),
            last: Box::new(DownloadError::Request {
                url: url.clone(),
                source: refused,
                remote: None,
            }),
        })
        .into();
        assert_eq!(offline.code, code::INSTALL_FAILED);
        assert_eq!(offline.message, "库 阶段有 3/40 个文件下载失败");
        let detail = offline.detail.unwrap();
        assert_eq!(detail["network"], json!("connect"));
        assert_eq!(
            detail["causes"][0],
            json!(format!("所有下载源均失败: {url}"))
        );

        let rejected: CommandError = batch(DownloadError::Status {
            url: url.clone(),
            status: 404,
        })
        .into();
        assert_eq!(rejected.code, code::INSTALL_FAILED);
        let detail = rejected.detail.unwrap();
        assert!(detail.get("network").is_none(), "{detail}");
        assert_eq!(detail["causes"], json!([format!("HTTP 状态码 404: {url}")]));
    }

    /// 补全时版本 JSON 的库路径越界：前端拿到 install_unsafe_path，detail 指认条目、原始路径与越界原因，
    /// 临时目录里一个文件都不落。整条链路只碰临时目录（游戏目录与数据目录都指向它）。
    #[tokio::test]
    async fn unsafe_library_paths_reach_the_frontend_as_install_unsafe_path() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let version_dir = game.join("versions").join("evil");
        std::fs::create_dir_all(&version_dir).unwrap();
        let version = json!({
            "id": "evil",
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [{
                "name": "com.example:evil:1.0",
                "downloads": {"artifact": {
                    "path": "../../escaped.jar", "sha1": "0".repeat(40), "size": 1,
                    "url": "https://example.com/escaped.jar"
                }}
            }]
        });
        std::fs::write(version_dir.join("evil.json"), version.to_string()).unwrap();
        let config = petalfall_core::PetalfallConfig {
            game_directory: Some(game),
            ..petalfall_core::PetalfallConfig::default()
        };
        let petalfall = petalfall_core::Petalfall::open(
            config,
            dir.path().join("data"),
            dir.path().join("data").join("config.json"),
        )
        .unwrap();

        let (plan, _) = petalfall.begin_repair("evil").await.unwrap();
        let err: CommandError = petalfall
            .repair_instance("evil", &plan, None)
            .await
            .unwrap_err()
            .into();

        assert_eq!(err.code, code::INSTALL_UNSAFE_PATH);
        assert_eq!(
            err.message,
            "库 com.example:evil:1.0：路径「../../escaped.jar」将落到游戏目录之外，已拒绝写入"
        );
        assert_eq!(
            err.detail,
            Some(json!({
                "entry": "库 com.example:evil:1.0",
                "path": "../../escaped.jar",
                "causes": ["含 . 或 .. 段"]
            }))
        );
        assert!(!dir.path().join("escaped.jar").exists());
    }

    #[test]
    fn missing_loader_libraries_map_to_loader_library_missing() {
        let path = PathBuf::from(
            "C:/mc/libraries/net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar",
        );
        let missing: CommandError =
            InstallError::LoaderLibraryMissing { path: path.clone() }.into();
        assert_eq!(missing.code, code::LOADER_LIBRARY_MISSING);
        // 门面定补全方案时按启动失败码的名字认未完成标记里的这个码，两边是同一个字符串。
        assert_eq!(
            missing.code,
            petalfall_core::FailureCode::LoaderLibraryMissing.as_str()
        );
        assert_eq!(
            missing.message,
            "加载器自带的库 forge-1.16.5-36.2.39.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器"
        );
        assert_eq!(
            missing.detail,
            Some(json!({ "path": path.display().to_string() }))
        );

        // 安装器生成的反混淆目录缺失归同一个码，正文说的是目录。
        let dir = PathBuf::from("C:/mc/libraries/net/minecraft/client/1.21.1-20240808.144430");
        let missing: CommandError =
            InstallError::LoaderOutputDirMissing { path: dir.clone() }.into();
        assert_eq!(missing.code, code::LOADER_LIBRARY_MISSING);
        assert_eq!(
            missing.message,
            "加载器生成的目录 1.21.1-20240808.144430 缺失或为空。该目录只能由加载器安装器生成，需要重新安装加载器"
        );
        assert_eq!(
            missing.detail,
            Some(json!({ "path": dir.display().to_string() }))
        );
    }

    /// OptiFine 装不上的几种原因同归 install_failed，detail.reason 分出是哪一种，并带上句子要写的版本与退出码。
    #[test]
    fn optifine_install_failures_carry_their_reason() {
        let detail_of = |err: InstallError| {
            let mapped: CommandError = err.into();
            assert_eq!(mapped.code, code::INSTALL_FAILED);
            let mut detail = mapped.detail.unwrap();
            detail.as_object_mut().unwrap().remove("causes");
            detail
        };

        assert_eq!(
            detail_of(InstallError::OptiFineBuildNotFound {
                mc_version: "1.20.1".into(),
                edition: "HD_U_I6".into(),
            }),
            json!({ "reason": "optifine_build_not_found", "mc_version": "1.20.1", "edition": "HD_U_I6" })
        );
        assert_eq!(
            detail_of(InstallError::OptiFineLoaderUnsupported { loader: "Fabric" }),
            json!({ "reason": "optifine_loader_unsupported", "loader": "Fabric" })
        );
        assert_eq!(
            detail_of(InstallError::OptiFineForgeIncompatible {
                edition: "HD_U_I6".into(),
                forge_version: "47.1.0".into(),
            }),
            json!({ "reason": "optifine_forge_incompatible", "edition": "HD_U_I6", "forge_version": "47.1.0" })
        );
        assert_eq!(
            detail_of(InstallError::OptiFineJarMismatch {
                path: PathBuf::from("C:/mc/versions/光影/mods/OptiFine_1.20.1_HD_U_I6.jar"),
                expected: "OptiFine_1.20.1_HD_U_I6".into(),
                found: None,
            }),
            json!({ "reason": "optifine_jar_mismatch", "expected": "OptiFine_1.20.1_HD_U_I6", "found": null })
        );
        let patch = detail_of(InstallError::OptiFinePatchFailed {
            status: Some(1),
            output: Default::default(),
        });
        assert_eq!(
            patch,
            json!({ "reason": "optifine_patch_failed", "exit_code": 1 })
        );
    }

    /// 存档备份的失败各自成码，detail 带前端分支与「打开文件夹」要的路径；取消从实例层冒上来也是 cancelled。
    #[test]
    fn world_backup_errors_map_to_codes_with_parameters() {
        let missing: CommandError = CoreError::WorldBackupNotFound {
            version_id: "生存".into(),
            world: "新的世界".into(),
            file: "1761900000000-auto.zip".into(),
        }
        .into();
        assert_eq!(missing.code, code::WORLD_BACKUP_NOT_FOUND);
        assert_eq!(
            missing.detail,
            Some(json!({ "id": "生存", "world": "新的世界", "file": "1761900000000-auto.zip" }))
        );

        let zip = PathBuf::from("D:/g/.petalfall/backups/instances/a/w/1-manual.zip");
        let archive: CommandError = InstanceError::BackupArchive {
            path: zip.clone(),
            reason: "中央目录读不出".into(),
        }
        .into();
        assert_eq!(archive.code, code::WORLD_BACKUP_CORRUPT);
        let detail = archive.detail.unwrap();
        assert_eq!(detail["path"], json!(zip.display().to_string()));
        assert_eq!(detail["reason"], json!("中央目录读不出"));
        assert!(detail.get("entry").is_none());

        let traversal: CommandError = InstanceError::BackupEntryUnsafe {
            path: zip.clone(),
            entry: "w/../../evil.txt".into(),
            reason: "parent_traversal",
        }
        .into();
        assert_eq!(traversal.code, code::WORLD_BACKUP_CORRUPT);
        let detail = traversal.detail.unwrap();
        assert_eq!(detail["entry"], json!("w/../../evil.txt"));
        assert_eq!(detail["reason"], json!("parent_traversal"));
        assert_eq!(detail["path"], json!(zip.display().to_string()));

        let level: CommandError = InstanceError::BackupLevelUnreadable {
            path: PathBuf::from("D:/g/saves/w.petalfall-restore/level.dat"),
            reason: "不是 gzip".into(),
        }
        .into();
        assert_eq!(level.code, code::WORLD_BACKUP_CORRUPT);
        assert_eq!(level.detail.unwrap()["reason"], json!("不是 gzip"));

        // 备份与导出时存档里有打不进包的项：不是备份坏了，单独成码，带出是哪一项
        let unpackable: CommandError = InstanceError::WorldEntryUnpackable {
            path: PathBuf::from("D:/g/saves/w"),
            entry: "data/x\u{FFFD}y".into(),
            rule: "not_unicode",
        }
        .into();
        assert_eq!(unpackable.code, code::WORLD_ENTRY_UNPACKABLE);
        assert_eq!(
            unpackable.message,
            "D:/g/saves/w 中的条目「data/x\u{FFFD}y」的名称不是合法的 Unicode，无法打包"
        );
        assert_eq!(
            unpackable.detail,
            Some(
                json!({ "path": "D:/g/saves/w", "entry": "data/x\u{FFFD}y", "rule": "not_unicode" })
            )
        );

        let index: CommandError = InstanceError::BackupIndexInvalid {
            path: PathBuf::from("D:/g/.petalfall/backups/shared/w/index.json"),
            reason: "expected value at line 1".into(),
        }
        .into();
        assert_eq!(index.code, code::JSON_FILE_INVALID);
        assert_eq!(
            index.detail.unwrap()["path"],
            json!("D:/g/.petalfall/backups/shared/w/index.json")
        );

        let in_use: CommandError = InstanceError::WorldInUse {
            path: PathBuf::from("D:/g/saves/w"),
        }
        .into();
        assert_eq!(in_use.code, code::WORLD_IN_USE);
        assert_eq!(in_use.detail.unwrap()["path"], json!("D:/g/saves/w"));

        let incomplete: CommandError = InstanceError::RestoreNotPlaced {
            world_dir: PathBuf::from("D:/g/saves/w"),
            staged: PathBuf::from("D:/g/saves/w.petalfall-restore"),
        }
        .into();
        assert_eq!(incomplete.code, code::WORLD_RESTORE_INCOMPLETE);
        let detail = incomplete.detail.unwrap();
        assert_eq!(detail["path"], json!("D:/g/saves/w"));
        assert_eq!(detail["staged"], json!("D:/g/saves/w.petalfall-restore"));

        for (reason, name, message) in [
            (
                petalfall_core::BackupArgumentProblem::DestParentMissing,
                "dest_parent_missing",
                "导出位置所在的文件夹不存在",
            ),
            (
                petalfall_core::BackupArgumentProblem::DestInsideWorld,
                "dest_inside_world",
                "不能导出到此存档自身的文件夹中",
            ),
        ] {
            let dest: CommandError = InstanceError::InvalidBackupArgument {
                field: "dest",
                reason,
            }
            .into();
            assert_eq!(dest.code, code::INVALID_ARGUMENT);
            assert_eq!(dest.message, message);
            assert_eq!(
                dest.detail,
                Some(json!({ "field": "dest", "reason": name }))
            );
        }

        let cancelled: CommandError = InstanceError::Cancelled.into();
        assert_eq!(cancelled, CommandError::cancelled());
    }

    /// 导入、复制、改名时存档用不了：一个码，detail 的 problem 指出是哪一种，带上前端写句子要的参数。
    #[test]
    fn unusable_worlds_say_which_problem() {
        let zip = PathBuf::from("D:/下载/地图.zip");
        let unusable = |problem| -> CommandError {
            InstanceError::WorldUnusable {
                path: zip.clone(),
                problem,
            }
            .into()
        };
        let none = unusable(WorldProblem::NoWorld);
        assert_eq!(none.code, code::WORLD_UNUSABLE);
        assert_eq!(
            none.message,
            "D:/下载/地图.zip 中未找到存档（没有 level.dat）"
        );
        assert_eq!(
            none.detail,
            Some(json!({ "path": "D:/下载/地图.zip", "problem": "no_world" }))
        );
        let entry = unusable(WorldProblem::Entry {
            entry: "Sky/../../x".into(),
            rule: "parent_traversal",
        });
        assert_eq!(
            entry.detail,
            Some(json!({
                "path": "D:/下载/地图.zip",
                "problem": "entry",
                "entry": "Sky/../../x",
                "rule": "parent_traversal"
            }))
        );
        let level = unusable(WorldProblem::Level {
            world: "Sky".into(),
            cause: "不是 gzip 压缩的 NBT 文件".into(),
        });
        assert_eq!(level.detail.as_ref().unwrap()["world"], json!("Sky"));
        assert_eq!(
            level.detail.unwrap()["reason"],
            json!("不是 gzip 压缩的 NBT 文件")
        );
        let gone = unusable(WorldProblem::Gone("pack/Sky".into()));
        assert_eq!(gone.detail.unwrap()["world"], json!("pack/Sky"));

        let name: CommandError = InstanceError::InvalidBackupArgument {
            field: "level_name",
            reason: petalfall_core::BackupArgumentProblem::LevelNameTooLong,
        }
        .into();
        assert_eq!(name.code, code::INVALID_ARGUMENT);
        assert_eq!(
            name.detail,
            Some(json!({ "field": "level_name", "reason": "too_long" }))
        );
    }

    /// 代理没填全、代理地址拼不成，以及插件预览过期、插件刚被改过：都是用户重填或重试就能过的，带上是哪一种。
    #[test]
    fn user_fixable_argument_errors_say_which_kind() {
        use petalfall_base::proxy::{ManualProxy, ProxyProtocol};

        let bad_proxy: CommandError = ManualProxy::new(ProxyProtocol::Http, "bad host", 8080)
            .unwrap_err()
            .into();
        assert_eq!(bad_proxy.code, code::INVALID_ARGUMENT);
        let detail = bad_proxy.detail.unwrap();
        assert_eq!(detail["reason"], json!("bad_proxy_address"));
        assert_eq!(detail["url"], json!("http://bad host:8080"));

        let incomplete: CommandError = CoreError::ProxyIncomplete.into();
        assert_eq!(incomplete.message, "指定代理时请同时填写主机与端口");
        assert_eq!(
            incomplete.detail,
            Some(json!({ "reason": "proxy_incomplete" }))
        );

        let expired: CommandError = PluginError::PreviewExpired.into();
        assert_eq!(expired.code, code::INVALID_ARGUMENT);
        assert_eq!(expired.message, "参数无效：安装预览已过期，请重新选择插件");
        assert_eq!(
            expired.detail,
            Some(json!({ "reason": "plugin_preview_expired" }))
        );

        let changed: CommandError = PluginError::Changed {
            id: "clock-plus".into(),
        }
        .into();
        assert_eq!(changed.code, code::INVALID_ARGUMENT);
        assert_eq!(
            changed.message,
            "参数无效：插件 clock-plus 刚刚有变化，请重试"
        );
        assert_eq!(
            changed.detail,
            Some(json!({ "reason": "plugin_changed", "id": "clock-plus" }))
        );
    }

    #[test]
    fn manual_java_errors_map_to_codes_with_reason_and_missing_files() {
        for (reason, name) in [
            (petalfall_core::JavaPathProblem::NotAbsolute, "not_absolute"),
            (
                petalfall_core::JavaPathProblem::NotJavaExecutable,
                "not_java_executable",
            ),
            (petalfall_core::JavaPathProblem::NotFound, "not_found"),
            (petalfall_core::JavaPathProblem::ProbeFailed, "probe_failed"),
            (
                petalfall_core::JavaPathProblem::ProbeTimeout,
                "probe_timeout",
            ),
        ] {
            let err: CommandError = CoreError::JavaPathInvalid {
                path: PathBuf::from("D:/jdk/bin/java.exe"),
                reason,
                source: None,
            }
            .into();
            assert_eq!(err.code, code::JAVA_PATH_INVALID);
            assert_eq!(
                err.detail,
                Some(json!({ "path": "D:/jdk/bin/java.exe", "reason": name })),
                "{name}"
            );
        }

        // 识别超时：原错误进原因链。
        let timeout: CommandError = CoreError::JavaPathInvalid {
            path: PathBuf::from("D:/jdk/bin/java.exe"),
            reason: petalfall_core::JavaPathProblem::ProbeTimeout,
            source: Some(JavaError::JavaProbeTimeout {
                path: PathBuf::from("D:/jdk/bin/java.exe"),
                timeout_secs: 10,
            }),
        }
        .into();
        assert_eq!(
            timeout.message,
            "此 Java 在 10 秒内未返回版本信息，已放弃：D:/jdk/bin/java.exe"
        );
        let detail = timeout.detail.unwrap();
        assert_eq!(detail["reason"], json!("probe_timeout"));
        assert_eq!(detail["causes"].as_array().unwrap().len(), 1);

        let incomplete: CommandError = CoreError::JavaRuntimeIncomplete {
            path: PathBuf::from("D:/jdk/bin/java.exe"),
            missing: vec!["release".into(), "lib/modules".into()],
        }
        .into();
        assert_eq!(incomplete.code, code::JAVA_RUNTIME_INCOMPLETE);
        assert_eq!(
            incomplete.message,
            "此 Java 缺少 release、lib/modules，可能未完整安装：D:/jdk/bin/java.exe"
        );
        assert_eq!(
            incomplete.detail,
            Some(json!({ "path": "D:/jdk/bin/java.exe", "missing": ["release", "lib/modules"] }))
        );

        // 启动链路等别处的识别超时仍是 java_failed。
        let elsewhere: CommandError = JavaError::JavaProbeTimeout {
            path: PathBuf::from("D:/jdk/bin/java.exe"),
            timeout_secs: 10,
        }
        .into();
        assert_eq!(elsewhere.code, code::JAVA_FAILED);
    }

    #[test]
    fn gpu_preference_write_maps_to_io_with_the_program_path() {
        let err: CommandError = CoreError::GpuPreferenceWrite {
            path: PathBuf::from("D:/jdk-17/bin/java.exe"),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
        }
        .into();
        assert_eq!(err.code, code::IO);
        assert_eq!(
            err.detail,
            Some(json!({ "path": "D:/jdk-17/bin/java.exe", "causes": ["拒绝访问"] }))
        );
    }

    #[test]
    fn io_errors_keep_path_and_cause_chain() {
        let err: CommandError = BaseError::Io {
            path: PathBuf::from("C:/data/tasks.json"),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
        }
        .into();
        assert_eq!(err.code, code::IO);
        let detail = err.detail.unwrap();
        assert_eq!(detail["path"], json!("C:/data/tasks.json"));
        assert_eq!(detail["causes"], json!(["拒绝访问"]));
    }

    /// 卡面图片用不了是传进来的路径有问题：invalid_argument、detail.field 为 path、detail.reason 为原因码。
    /// 重新编码失败是启动器自己的问题，报 internal，不指向参数。
    #[test]
    fn cover_image_errors_point_at_the_path_except_encoding() {
        let path = PathBuf::from("D:/图片/photo.png");
        let image_error = || image::ImageError::IoError(std::io::Error::other("磁盘出错"));
        for (err, reason, causes) in [
            (
                CoverImageError::Unreadable {
                    path: path.clone(),
                    source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
                },
                "unreadable",
                Some(json!(["拒绝访问"])),
            ),
            (
                CoverImageError::TooLarge {
                    path: path.clone(),
                    size: 20 * 1024 * 1024 + 1,
                    limit: 20 * 1024 * 1024,
                },
                "too_large",
                None,
            ),
            (
                CoverImageError::UnsupportedFormat { path: path.clone() },
                "unsupported_format",
                None,
            ),
            (
                CoverImageError::Decode {
                    path: path.clone(),
                    source: image_error(),
                },
                "decode_failed",
                Some(json!(["磁盘出错"])),
            ),
        ] {
            let message = err.to_string();
            let mapped: CommandError = CoreError::CoverImage(err).into();
            assert_eq!(mapped.code, code::INVALID_ARGUMENT, "{reason}");
            assert_eq!(mapped.message, message);
            let mut expected = json!({ "field": "path", "reason": reason });
            if let Some(causes) = causes {
                expected["causes"] = causes;
            }
            assert_eq!(mapped.detail, Some(expected));
        }

        let mapped: CommandError =
            CoreError::CoverImage(CoverImageError::Encode(image_error())).into();
        assert_eq!(mapped.code, code::INTERNAL);
        assert_eq!(mapped.message, "卡面图片重新编码失败");
        assert_eq!(
            mapped.detail,
            Some(json!({ "reason": "encode_failed", "causes": ["磁盘出错"] }))
        );
    }

    /// 皮肤图片用不了同卡面图片：invalid_argument、detail.field 为 path、detail.reason 为原因码，尺寸不对另带
    /// 宽高；重新编码失败报 internal，不指向参数。
    #[test]
    fn skin_file_errors_point_at_the_path_except_encoding() {
        let path = PathBuf::from("D:/图片/skin.png");
        let image_error = || image::ImageError::IoError(std::io::Error::other("磁盘出错"));
        for (err, expected) in [
            (
                SkinFileError::Unreadable {
                    path: path.clone(),
                    source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
                },
                json!({ "field": "path", "reason": "unreadable", "causes": ["拒绝访问"] }),
            ),
            (
                SkinFileError::TooLarge {
                    path: path.clone(),
                    size: 1024 * 1024 + 1,
                },
                json!({ "field": "path", "reason": "too_large" }),
            ),
            (
                SkinFileError::UnsupportedFormat {
                    path: path.clone(),
                    kind: DraftKind::Skin,
                },
                json!({ "field": "path", "reason": "unsupported_format" }),
            ),
            (
                SkinFileError::BadSize {
                    path: path.clone(),
                    kind: DraftKind::Skin,
                    width: 128,
                    height: 64,
                },
                json!({ "field": "path", "reason": "bad_size", "width": 128, "height": 64 }),
            ),
            (
                SkinFileError::Decode {
                    path: path.clone(),
                    source: image_error(),
                },
                json!({ "field": "path", "reason": "decode_failed", "causes": ["磁盘出错"] }),
            ),
        ] {
            let message = err.to_string();
            let mapped: CommandError = CoreError::SkinFile(err).into();
            assert_eq!(mapped.code, code::INVALID_ARGUMENT, "{expected}");
            assert_eq!(mapped.message, message);
            assert_eq!(mapped.detail, Some(expected));
        }

        let mapped: CommandError = CoreError::SkinFile(SkinFileError::Encode {
            kind: DraftKind::Skin,
            source: image_error(),
        })
        .into();
        assert_eq!(mapped.code, code::INTERNAL);
        assert_eq!(mapped.message, "皮肤图片重新编码失败");
        assert_eq!(
            mapped.detail,
            Some(json!({ "reason": "encode_failed", "causes": ["磁盘出错"] }))
        );
    }

    /// 离线、已失效与类型对不上的账户换皮肤或披风被门面拒绝：invalid_argument，detail 指向 accountUuid 并带原因码与
    /// 账户。
    #[test]
    fn refused_skin_change_points_at_the_account() {
        let uuid = "0123456789abcdef0123456789abcdef";
        for (reason, wire, message) in [
            (
                SkinChangeRefusal::OfflineAccount,
                "offline",
                "离线账户不能更换皮肤或披风",
            ),
            (
                SkinChangeRefusal::Expired,
                "expired",
                "账户登录已失效，请重新登录后再更换皮肤或披风",
            ),
            (
                SkinChangeRefusal::UnsupportedAccount,
                "unsupported_account",
                "正版账户只能在已拥有的披风中切换，外置登录账户只能上传或清除披风",
            ),
        ] {
            let err: CommandError = CoreError::SkinChangeRefused {
                uuid: uuid.into(),
                reason,
            }
            .into();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
            assert_eq!(err.message, message);
            assert_eq!(
                err.detail,
                Some(json!({ "field": "accountUuid", "reason": wire, "uuid": uuid }))
            );
        }
    }

    /// 换皮肤的三种账户错误取变体名，detail 带前端分支要的参数；限流不是本机连不上网，不带 network。
    #[test]
    fn skin_write_errors_map_to_variant_names_with_parameters() {
        let limited: CommandError = AuthError::RateLimited {
            step: "更换皮肤",
            retry_after: Some(90),
        }
        .into();
        assert_eq!(limited.code, "RateLimited");
        assert_eq!(
            limited.message,
            "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试"
        );
        assert_eq!(
            limited.detail,
            Some(json!({ "step": "更换皮肤", "retry_after": 90 }))
        );

        let unannounced: CommandError = AuthError::RateLimited {
            step: "恢复默认皮肤",
            retry_after: None,
        }
        .into();
        assert_eq!(
            unannounced.detail,
            Some(json!({ "step": "恢复默认皮肤", "retry_after": null }))
        );

        let rejected: CommandError = AuthError::TextureRejected {
            status: 400,
            error: Some("IllegalArgumentException".into()),
            message: "Content is not an image".into(),
        }
        .into();
        assert_eq!(rejected.code, "TextureRejected");
        assert_eq!(
            rejected.message,
            "皮肤服务拒绝了这次更换（HTTP 400）：Content is not an image"
        );
        assert_eq!(
            rejected.detail,
            Some(json!({
                "status": 400,
                "error": "IllegalArgumentException",
                "error_message": "Content is not an image"
            }))
        );

        let bare: CommandError = AuthError::TextureRejected {
            status: 403,
            error: None,
            message: "Forbidden".into(),
        }
        .into();
        assert_eq!(
            bare.detail,
            Some(json!({ "status": 403, "error": null, "error_message": "Forbidden" }))
        );

        let not_allowed: CommandError =
            AuthError::TextureUploadNotAllowed { texture: "skin" }.into();
        assert_eq!(not_allowed.code, "TextureUploadNotAllowed");
        assert_eq!(
            not_allowed.message,
            format!(
                "验证服务器不允许从{}上传皮肤",
                petalfall_base::brand::APP_NAME
            )
        );
        assert_eq!(not_allowed.detail, Some(json!({ "texture": "skin" })));
    }

    /// 移动的两种数据格式拦截项带目标游戏目录；data_too_new 的 written_by 只给形状核过的版本号与它的通道，记号里
    /// 没写或形状不对时两项都是 null。执行时被拦下，detail.blocker 与预检里的一项同形。
    #[test]
    fn data_format_move_blockers_carry_the_target_and_a_trusted_writer() {
        let path = PathBuf::from(r"D:\新家\.minecraft");
        for (raw, version, channel) in [
            (Some("1.1.0-dev.57"), json!("1.1.0-dev.57"), json!("dev")),
            (Some("1.0.0-beta.5"), json!("1.0.0-beta.5"), json!("beta")),
            (Some("1.0.0"), json!("1.0.0"), json!("stable")),
            (Some("1.0.0-rc.1"), Value::Null, Value::Null),
            (Some("01.0.0"), Value::Null, Value::Null),
            (
                Some("1.0.0 https://example.invalid/"),
                Value::Null,
                Value::Null,
            ),
            (None, Value::Null, Value::Null),
        ] {
            let blocker = MoveBlocker::DataTooNew {
                path: path.clone(),
                found: 3,
                supported: 2,
                written_by: raw.map(str::to_owned),
            };
            assert_eq!(
                move_blocker_json(&blocker),
                json!({
                    "kind": "data_too_new",
                    "path": r"D:\新家\.minecraft",
                    "found": 3,
                    "supported": 2,
                    "written_by": version,
                    "written_by_channel": channel,
                }),
                "written_by {raw:?}"
            );
        }

        let unreadable = MoveBlocker::DataFormatUnreadable {
            path: path.clone(),
            reason: StampProblem::NotJson {
                error: "expected value at line 1 column 1".into(),
            },
        };
        let unreadable_json = json!({
            "kind": "data_format_unreadable",
            "path": r"D:\新家\.minecraft",
            "reason": { "kind": "not_json", "error": "expected value at line 1 column 1" },
        });
        assert_eq!(move_blocker_json(&unreadable), unreadable_json);

        let blocked: CommandError = CoreError::InstanceMoveBlocked {
            id: "生存".into(),
            blocker: unreadable,
        }
        .into();
        assert_eq!(blocked.code, code::INSTANCE_MOVE_BLOCKED);
        assert_eq!(
            blocked.detail,
            Some(json!({ "id": "生存", "blocker": unreadable_json }))
        );
    }

    /// 复制与升级的拦截项按 kind 给出各自的字段，被拦下的错误把同一份形状放进 detail；回滚前提不满足带着 id 与原因。
    #[test]
    fn clone_and_upgrade_errors_carry_their_blockers() {
        let parse = || BrokenReason::Parse {
            message: "不是合法 UTF-8: invalid utf-8".into(),
            cause: "invalid utf-8".into(),
        };
        let parse_json = json!({
            "kind": "parse",
            "message": "不是合法 UTF-8: invalid utf-8",
            "cause": "invalid utf-8"
        });
        let interrupted = IncompleteMarker::pending(IncompleteKind::Repair, 1_700_000_000_000);
        let clone_cases = [
            (
                CloneBlocker::NotReady {
                    reason: NotReadyReason::Broken(parse()),
                },
                json!({ "kind": "not_ready", "reason": parse_json }),
            ),
            (
                CloneBlocker::NotReady {
                    reason: NotReadyReason::Incomplete(Box::new(Readable::Read(interrupted))),
                },
                json!({
                    "kind": "not_ready",
                    "reason": {
                        "kind": "incomplete",
                        "incomplete": {
                            "kind": "repair",
                            "outcome": "pending",
                            "started_at": 1_700_000_000_000_u64,
                            "spec": null,
                            "error": null
                        }
                    }
                }),
            ),
            (
                CloneBlocker::Links(vec![PathBuf::from("saves/链接")]),
                json!({ "kind": "links", "paths": ["saves/链接"] }),
            ),
            (
                CloneBlocker::InsufficientSpace {
                    needed: 300,
                    available: 100,
                },
                json!({ "kind": "insufficient_space", "needed": 300, "available": 100 }),
            ),
        ];
        for (blocker, expected) in clone_cases {
            assert_eq!(clone_blocker_json(&blocker), expected);
            let err: CommandError = CoreError::InstanceCloneBlocked {
                id: "生存".into(),
                blocker,
            }
            .into();
            assert_eq!(err.code, code::INSTANCE_CLONE_BLOCKED);
            assert_eq!(
                err.detail,
                Some(json!({ "id": "生存", "blocker": expected }))
            );
        }

        let upgrade_cases = [
            (
                UpgradeBlocker::NotReady {
                    reason: NotReadyReason::Broken(BrokenReason::MissingJson),
                },
                json!({ "kind": "not_ready", "reason": { "kind": "missing_json" } }),
            ),
            (
                UpgradeBlocker::NotIsolated,
                json!({ "kind": "not_isolated" }),
            ),
            (
                UpgradeBlocker::HasDependents(vec!["樱花".into()]),
                json!({ "kind": "has_dependents", "dependents": ["樱花"] }),
            ),
            (
                UpgradeBlocker::ExternalLoader {
                    name: "OptiFine".into(),
                },
                json!({ "kind": "external_loader", "name": "OptiFine" }),
            ),
            (
                UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::Broken(parse()),
                },
                json!({ "kind": "current_unknown", "reason": parse_json }),
            ),
            (
                UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::LoaderVersion {
                        loader: "Forge".into(),
                    },
                },
                json!({
                    "kind": "current_unknown",
                    "reason": { "kind": "loader_version", "loader": "Forge" }
                }),
            ),
            (
                UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::GameVersion,
                },
                json!({ "kind": "current_unknown", "reason": { "kind": "game_version" } }),
            ),
            (
                UpgradeBlocker::SameAsCurrent,
                json!({ "kind": "same_as_current" }),
            ),
        ];
        for (blocker, expected) in upgrade_cases {
            assert_eq!(upgrade_blocker_json(&blocker), expected);
            let err: CommandError = CoreError::InstanceUpgradeBlocked {
                id: "生存".into(),
                blocker,
            }
            .into();
            assert_eq!(err.code, code::INSTANCE_UPGRADE_BLOCKED);
            assert_eq!(
                err.detail,
                Some(json!({ "id": "生存", "blocker": expected }))
            );
        }

        let refused: CommandError = CoreError::UpgradeNotRevertible {
            id: "生存".into(),
            reason: "此实例没有可回滚的升级".into(),
        }
        .into();
        assert_eq!(refused.code, code::UPGRADE_NOT_REVERTIBLE);
        assert_eq!(
            refused.message,
            "无法回滚实例「生存」的升级：此实例没有可回滚的升级"
        );
        assert_eq!(
            refused.detail,
            Some(json!({ "id": "生存", "reason": "此实例没有可回滚的升级" }))
        );

        // 升级失败或取消后退回也失败：报 instance_failed（取消时也不报 cancelled），message 与 detail 同时保留两边。
        let revert_io = || {
            Box::new(
                BaseError::Io {
                    path: PathBuf::from("client.jar"),
                    source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "被占用"),
                }
                .into(),
            )
        };
        let both: CommandError = CoreError::UpgradeRevertFailed {
            id: "生存".into(),
            cause: Box::new(
                DownloadError::Status {
                    url: "http://x/installer.jar".into(),
                    status: 503,
                }
                .into(),
            ),
            revert: revert_io(),
            reverted: false,
        }
        .into();
        assert_eq!(both.code, code::INSTANCE_FAILED);
        assert!(!both.is_cancelled());
        assert!(both.message.contains("installer.jar"), "{}", both.message);
        assert!(both.message.contains("client.jar"), "{}", both.message);
        let detail = both.detail.unwrap();
        assert_eq!(detail["id"], json!("生存"));
        assert!(detail["revert"]
            .as_str()
            .is_some_and(|text| text.contains("client.jar") && text.contains("被占用")));
        assert!(detail["causes"].as_array().is_some_and(|causes| causes
            .iter()
            .any(|c| c.as_str().is_some_and(|s| s.contains("installer.jar")))));

        let cancelled_both: CommandError = CoreError::UpgradeRevertFailed {
            id: "生存".into(),
            cause: Box::new(InstanceError::Cancelled.into()),
            revert: revert_io(),
            reverted: false,
        }
        .into();
        assert_eq!(cancelled_both.code, code::INSTANCE_FAILED);
        assert!(!cancelled_both.is_cancelled());
        assert!(cancelled_both.message.contains("已取消"));
        assert!(cancelled_both.message.contains("client.jar"));
    }

    /// 游戏目录的两种数据格式错误，从盘上的记号经关卡一路到命令错误：detail 的 path 是游戏目录而不是记号文件；
    /// game_dir_data_too_new 的 written_by 只给形状核过的版本号与它的通道，记号里没写或形状不对时两项都是 null，
    /// 原文也不进 message。两种 detail 的字段与同名的移动拦截项去掉 kind 之后一致。
    #[tokio::test]
    async fn game_dir_data_format_errors_carry_the_game_dir_and_a_trusted_writer() {
        use petalfall_core::data_format::{GuardMode, DATA_FORMAT};

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_core::Petalfall::open(
            petalfall_core::PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().join("config.json"),
        )
        .unwrap();
        let write_stamp = |dir: &Path, contents: &[u8]| {
            let stamp = dir.join(".petalfall").join("data-format.json");
            std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
            std::fs::write(stamp, contents).unwrap();
        };
        let without_kind = |blocker: &MoveBlocker| {
            let mut fields = move_blocker_json(blocker);
            fields.as_object_mut().unwrap().remove("kind");
            fields
        };

        for (index, (raw, version, channel)) in [
            (Some("1.1.0-dev.57"), json!("1.1.0-dev.57"), json!("dev")),
            (Some("1.0.0-beta.5"), json!("1.0.0-beta.5"), json!("beta")),
            (Some("1.2.0"), json!("1.2.0"), json!("stable")),
            (Some("1.1.0-rc.1"), Value::Null, Value::Null),
            (Some("1.01.0"), Value::Null, Value::Null),
            (
                Some("1.1.0-dev.57 https://example.invalid/"),
                Value::Null,
                Value::Null,
            ),
            (None, Value::Null, Value::Null),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = tmp.path().join(format!("盘{index}")).join(".minecraft");
            let mut stamp = json!({ "data_format": u32::MAX });
            if let Some(raw) = raw {
                stamp["written_by"] = json!(raw);
            }
            write_stamp(&dir, stamp.to_string().as_bytes());

            let err: CommandError = petalfall
                .guard_game_dir_at(&dir, GuardMode::Use)
                .await
                .unwrap_err()
                .into();

            assert_eq!(err.code, code::GAME_DIR_DATA_TOO_NEW, "{raw:?}");
            let detail = json!({
                "path": dir.display().to_string(),
                "found": u32::MAX,
                "supported": DATA_FORMAT,
                "written_by": version,
                "written_by_channel": channel,
            });
            assert_eq!(err.detail.as_ref(), Some(&detail), "{raw:?}");
            if let Some(raw) = raw {
                assert!(!err.message.contains(raw), "{raw:?}：{}", err.message);
            }
            let blocker = MoveBlocker::DataTooNew {
                path: dir.clone(),
                found: u32::MAX,
                supported: DATA_FORMAT,
                written_by: raw.map(str::to_owned),
            };
            assert_eq!(without_kind(&blocker), detail, "{raw:?}");
        }

        let dir = tmp.path().join("坏记号").join(".minecraft");
        write_stamp(&dir, b"[2]");
        let err: CommandError = petalfall
            .guard_game_dir_at(&dir, GuardMode::Use)
            .await
            .unwrap_err()
            .into();
        assert_eq!(err.code, code::DATA_FORMAT_UNREADABLE);
        let detail = json!({
            "path": dir.display().to_string(),
            "reason": { "kind": "not_object", "found": "array" },
        });
        assert_eq!(err.detail.as_ref(), Some(&detail));
        let blocker = MoveBlocker::DataFormatUnreadable {
            path: dir.clone(),
            reason: StampProblem::NotObject {
                found: JsonKind::Array,
            },
        };
        assert_eq!(without_kind(&blocker), detail);
    }

    #[test]
    fn bisect_refusals_carry_their_codes_and_details() {
        use petalfall_core::BisectUnsupportedReason;

        let unsupported: CommandError = CoreError::BisectUnsupported {
            version_id: "1.20.1-fabric".into(),
            reason: BisectUnsupportedReason::NoEnabledMods,
        }
        .into();
        assert_eq!(unsupported.code, code::BISECT_UNSUPPORTED);
        assert_eq!(
            unsupported.message,
            "实例 1.20.1-fabric 无法排查崩溃：没有已启用的 Mod"
        );
        assert_eq!(
            unsupported.detail.unwrap(),
            json!({ "id": "1.20.1-fabric", "reason": "no_enabled_mods" })
        );

        let vanilla: CommandError = CoreError::BisectUnsupported {
            version_id: "1.21.1".into(),
            reason: BisectUnsupportedReason::NoLoader,
        }
        .into();
        assert_eq!(vanilla.message, "实例 1.21.1 无法排查崩溃：未安装加载器");
        assert_eq!(
            vanilla.detail.unwrap(),
            json!({ "id": "1.21.1", "reason": "no_loader" })
        );

        let path = PathBuf::from(r"D:\games\.minecraft");
        let no_space: CommandError = CoreError::BisectNoSpace {
            path: path.clone(),
            needed: 3_758_096_384,
            available: 1_073_741_824,
        }
        .into();
        assert_eq!(no_space.code, code::BISECT_NO_SPACE);
        assert_eq!(
            no_space.message,
            format!(
                "磁盘空间不足：排查需复制约 3584 MB，{} 所在磁盘剩余 1024 MB",
                path.display()
            )
        );
        assert_eq!(
            no_space.detail.unwrap(),
            json!({
                "path": path.display().to_string(),
                "needed": 3_758_096_384_u64,
                "available": 1_073_741_824_u64,
            })
        );
    }

    #[test]
    fn modpack_sync_errors_map_to_their_codes_with_parameters() {
        let alias = PathBuf::from(r"D:\Games\.minecraft\versions\Pack\config");
        let cases: Vec<(SyncError, &str, Option<Value>)> = vec![
            (
                SyncError::NotPlatformPack { id: "Pack".into() },
                code::MODPACK_SYNC_NOT_PLATFORM,
                Some(json!({ "id": "Pack" })),
            ),
            (
                SyncError::PlatformUnsupported {
                    platform: "CurseForge",
                },
                code::MODPACK_SYNC_PLATFORM_UNSUPPORTED,
                Some(json!({ "platform": "CurseForge" })),
            ),
            (
                SyncError::IsolationOff { id: "Pack".into() },
                code::MODPACK_SYNC_ISOLATION_OFF,
                Some(json!({ "id": "Pack" })),
            ),
            (
                SyncError::AliasInPath {
                    path: alias.clone(),
                },
                code::MODPACK_SYNC_ALIAS,
                Some(json!({ "path": alias.display().to_string() })),
            ),
            (
                SyncError::ProtectedPath {
                    path: "saves/world/level.dat".into(),
                },
                code::MODPACK_SYNC_PROTECTED_PATH,
                Some(json!({ "path": "saves/world/level.dat" })),
            ),
            (
                SyncError::ApplyPending {
                    id: "Pack".into(),
                    to_version: "Ver67890".into(),
                },
                code::MODPACK_SYNC_PENDING,
                Some(json!({ "id": "Pack", "to_version": "Ver67890" })),
            ),
            (
                SyncError::PlanChanged {
                    digest: "ab12".into(),
                    unconfirmed: vec!["mass_delete".into()],
                },
                code::MODPACK_SYNC_PLAN_CHANGED,
                Some(json!({ "digest": "ab12", "unconfirmed": ["mass_delete"] })),
            ),
            (
                SyncError::Unverified {
                    what: "整合包文件的来源".into(),
                },
                code::MODPACK_SYNC_UNVERIFIED,
                Some(json!({ "what": "整合包文件的来源" })),
            ),
            (
                SyncError::VersionNotInProject {
                    version_id: "Ver67890".into(),
                    project_id: "Sakura01".into(),
                },
                code::MODPACK_SYNC_VERSION_MISMATCH,
                Some(json!({ "version_id": "Ver67890", "project_id": "Sakura01" })),
            ),
            (
                SyncError::VersionUnavailable {
                    version_id: "Ver67890".into(),
                },
                code::MODPACK_SYNC_VERSION_UNAVAILABLE,
                Some(json!({ "version_id": "Ver67890" })),
            ),
            (
                SyncError::PackHashMismatch {
                    expected: "aa".into(),
                    actual: "bb".into(),
                },
                code::MODPACK_SYNC_PACK_MISMATCH,
                Some(json!({ "expected": "aa", "actual": "bb" })),
            ),
            (
                SyncError::BackfillUnavailable {
                    version_id: "Ver12345".into(),
                },
                code::MODPACK_SYNC_BACKFILL_UNAVAILABLE,
                Some(json!({ "version_id": "Ver12345" })),
            ),
            (
                SyncError::NoRollbackTarget,
                code::MODPACK_SYNC_NO_BACKUP,
                None,
            ),
            (
                SyncError::RollbackTargetUnlisted {
                    version_id: "Ver12345".into(),
                },
                code::MODPACK_SYNC_ROLLBACK_UNLISTED,
                Some(json!({ "version_id": "Ver12345" })),
            ),
            (
                SyncError::DiskSpace {
                    needed: 2048,
                    available: 1024,
                },
                code::MODPACK_SYNC_DISK_SPACE,
                Some(json!({ "needed": 2048, "available": 1024 })),
            ),
            (
                SyncError::NothingPending { id: "Pack".into() },
                code::MODPACK_SYNC_NOTHING_PENDING,
                Some(json!({ "id": "Pack" })),
            ),
            (
                SyncError::LevelUnsupported {
                    level: "auto".into(),
                },
                code::INVALID_ARGUMENT,
                Some(json!({ "field": "level", "value": "auto" })),
            ),
            (
                SyncError::AdoptUnavailable,
                code::MODPACK_SYNC_ADOPT_UNAVAILABLE,
                None,
            ),
        ];
        for (sync, expected_code, expected_detail) in cases {
            let message = sync.to_string();
            let err: CommandError = CoreError::from(sync).into();
            assert_eq!(err.code, expected_code, "{message}");
            assert_eq!(err.message, message);
            assert_eq!(err.detail, expected_detail, "{message}");
        }
    }

    /// 整合包给出的路径与版本只进 detail，不嵌进直接显示给玩家的原文。
    #[test]
    fn modpack_sync_messages_leave_pack_text_out() {
        let protected: CommandError = CoreError::from(SyncError::ProtectedPath {
            path: "saves/恶意/level.dat".into(),
        })
        .into();
        assert!(!protected.message.contains("恶意"));
        let pending: CommandError = CoreError::from(SyncError::ApplyPending {
            id: "Pack".into(),
            to_version: "Ver67890".into(),
        })
        .into();
        assert!(!pending.message.contains("Ver67890"));
        let unlisted: CommandError = CoreError::from(SyncError::RollbackTargetUnlisted {
            version_id: "Ver12345".into(),
        })
        .into();
        assert!(!unlisted.message.contains("Ver12345"));
    }

    #[test]
    fn pack_gate_and_source_errors_map_codes_and_details() {
        let cases = [
            (
                CoreError::PackFileUnavailable {
                    platform: "curseforge",
                    project_id: "925200".into(),
                    file_id: "5512345".into(),
                    state: "withdrawn",
                },
                code::PACK_FILE_UNAVAILABLE,
                json!({
                    "platform": "curseforge",
                    "project_id": "925200",
                    "file_id": "5512345",
                    "state": "withdrawn",
                }),
            ),
            (
                CoreError::PackLinkInvalid {
                    url: "https://example.com/pack".into(),
                    reason: "unknown_host",
                },
                code::PACK_LINK_INVALID,
                json!({
                    "url": "https://example.com/pack",
                    "reason": "unknown_host",
                }),
            ),
            (
                CoreError::PackHashMismatch {
                    expected: "0123456789abcdef0123456789abcdef".into(),
                    actual: "fedcba9876543210fedcba9876543210".into(),
                },
                code::PACK_HASH_MISMATCH,
                json!({
                    "expected": "0123456789abcdef0123456789abcdef",
                    "actual": "fedcba9876543210fedcba9876543210",
                }),
            ),
            (
                CoreError::PackUpdatesSuspended {
                    scope: "auto",
                    platform: None,
                },
                code::PACK_UPDATES_SUSPENDED,
                json!({
                    "scope": "auto",
                    "platform": null,
                }),
            ),
            (
                CoreError::PackUpdatesSuspended {
                    scope: "source",
                    platform: Some(petalfall_core::Platform::CurseForge),
                },
                code::PACK_UPDATES_SUSPENDED,
                json!({
                    "scope": "source",
                    "platform": "curseforge",
                }),
            ),
            (
                CoreError::PackPreviewStale {
                    id: "MyPack".into(),
                },
                code::PACK_PREVIEW_STALE,
                json!({ "id": "MyPack" }),
            ),
            (
                CoreError::PackRevoked {
                    id: "MyPack".into(),
                    scope: "version",
                },
                code::PACK_REVOKED,
                json!({
                    "id": "MyPack",
                    "scope": "version",
                }),
            ),
        ];

        for (core_err, expected_code, expected_detail) in cases {
            let message = core_err.to_string();
            let err: CommandError = core_err.into();
            assert_eq!(err.code, expected_code, "{message}");
            assert_eq!(err.message, message);
            assert_eq!(err.detail, Some(expected_detail), "{message}");
        }
    }

    #[test]
    fn signed_sync_errors_map_all_codes_and_details() {
        use petalfall_base::minisign::SignatureError;
        use petalfall_core::pack_signed::publish::PublishRefusal;

        let cases = [
            (
                SignedSyncError::LinkInvalid("缺少公钥".into()),
                code::SIGNED_LINK_INVALID,
                Some(json!({ "reason": "缺少公钥" })),
            ),
            (
                SignedSyncError::Unreachable {
                    url: "https://pack.example/manifest.json".into(),
                    reason: "HTTP 503".into(),
                },
                code::SIGNED_MANIFEST_UNREACHABLE,
                Some(json!({
                    "url": "https://pack.example/manifest.json",
                    "reason": "HTTP 503",
                })),
            ),
            (
                SignedSyncError::Manifest(SyncManifestError::Invalid("缺少 format".into())),
                code::SIGNED_MANIFEST_INVALID,
                Some(json!({ "reason": "缺少 format" })),
            ),
            (
                SignedSyncError::Publish(PublishRefusal::FileTooLarge {
                    path: "resourcepacks/big.zip".into(),
                    size: 5_000_000_000,
                    max: 4_294_967_296,
                }),
                code::SIGNED_MANIFEST_INVALID,
                Some(json!({
                    "reason": "file_too_large",
                    "path": "resourcepacks/big.zip",
                    "size": 5_000_000_000_u64,
                    "max": 4_294_967_296_u64,
                })),
            ),
            (
                SignedSyncError::Publish(PublishRefusal::FileChanged {
                    path: PathBuf::from("D:/mc/config/a.toml"),
                    expected_size: 1,
                    expected_sha256: "aa".into(),
                    actual_size: 2,
                    actual_sha256: "bb".into(),
                }),
                code::SIGNED_MANIFEST_INVALID,
                Some(json!({ "reason": "file_changed", "path": "D:/mc/config/a.toml" })),
            ),
            (
                SignedSyncError::Manifest(SyncManifestError::Unsupported {
                    capabilities: vec!["sync@2".into()],
                }),
                code::SIGNED_NEEDS_NEWER_LAUNCHER,
                Some(json!({ "capabilities": ["sync@2"] })),
            ),
            (
                SignedSyncError::Manifest(SyncManifestError::CommentMismatch(
                    "serial 不一致".into(),
                )),
                code::SIGNED_SIGNATURE_INVALID,
                Some(json!({ "reason": "serial 不一致" })),
            ),
            (
                SignedSyncError::UnknownSigner {
                    key_id: Some("0123456789abcdef".into()),
                },
                code::SIGNED_UNKNOWN_SIGNER,
                Some(json!({ "key_id": "0123456789abcdef" })),
            ),
            (
                SignedSyncError::SignerRevoked,
                code::SIGNED_SIGNER_REVOKED,
                None,
            ),
            (
                SignedSyncError::PreviewStale,
                code::SIGNED_PREVIEW_STALE,
                None,
            ),
            (
                SignedSyncError::HostRefused("不在允许表内".into()),
                code::SIGNED_HOST_REFUSED,
                Some(json!({ "reason": "不在允许表内" })),
            ),
            (
                SignedSyncError::NotSubscribed("Lotus".into()),
                code::SIGNED_NOT_SUBSCRIBED,
                Some(json!({ "id": "Lotus" })),
            ),
            (
                SignedSyncError::IsolationOff,
                code::MODPACK_SYNC_ISOLATION_OFF,
                None,
            ),
            (
                SignedSyncError::RestrictedFilesDisabled { count: 3 },
                code::SIGNED_RESTRICTED_FILES_DISABLED,
                Some(json!({ "count": 3 })),
            ),
            (
                SignedSyncError::HttpOnlyDownloads {
                    path: "mods/a.jar".into(),
                },
                code::SIGNED_HTTP_ONLY_DOWNLOADS,
                Some(json!({ "path": "mods/a.jar" })),
            ),
            (
                SignedSyncError::PassphraseWrong,
                code::PUBLISHER_PASSPHRASE_WRONG,
                None,
            ),
            (
                SignedSyncError::BackupRequired,
                code::PUBLISHER_BACKUP_REQUIRED,
                None,
            ),
            (
                SignedSyncError::BackupInvalid("不是 JSON".into()),
                code::PUBLISHER_BACKUP_INVALID,
                Some(json!({ "reason": "不是 JSON" })),
            ),
            (
                SignedSyncError::KeyMismatch,
                code::PUBLISHER_KEY_MISMATCH,
                None,
            ),
            (
                SignedSyncError::BackupPathMissing,
                code::INVALID_ARGUMENT,
                None,
            ),
            (
                SignedSyncError::PublisherExists("lotus-survival".into()),
                code::PUBLISHER_EXISTS,
                Some(json!({ "pack_id": "lotus-survival" })),
            ),
            (
                SignedSyncError::EpochExhausted,
                code::PUBLISHER_EPOCH_EXHAUSTED,
                None,
            ),
            (SignedSyncError::ClockOutOfRange, code::SYSTEM_CLOCK, None),
            (
                SignedSyncError::KeyOperationFailed("随机数源不可用".into()),
                code::PUBLISHER_KEY_FAILED,
                Some(json!({ "reason": "随机数源不可用" })),
            ),
            (
                SignedSyncError::SignerCorrupt("缺少私钥数据行".into()),
                code::PUBLISHER_SIGNER_CORRUPT,
                Some(json!({ "reason": "缺少私钥数据行" })),
            ),
            (
                SignedSyncError::DestinationNotEmpty(PathBuf::from("D:/out/pack")),
                code::PUBLISH_DESTINATION_NOT_EMPTY,
                Some(json!({ "path": "D:/out/pack" })),
            ),
        ];

        for (signed, expected_code, expected_detail) in cases {
            let err: CommandError = CoreError::from(signed).into();
            assert_eq!(err.code, expected_code);
            if let Some(expected_obj) = expected_detail {
                let actual = err.detail.expect("应携带 detail");
                for (key, value) in expected_obj.as_object().unwrap() {
                    assert_eq!(&actual[key], value, "码 {expected_code} 字段 {key}");
                }
            } else if let Some(actual) = &err.detail {
                // 仅有 causes 链时允许保留，不应凭空插入额外字段。
                assert!(actual.as_object().unwrap().keys().all(|k| k == "causes"));
            }
        }

        // SignatureError 透传同样归到 signed_signature_invalid。
        let sig_err: CommandError = CoreError::from(SignedSyncError::Manifest(
            SyncManifestError::Signature(SignatureError::Invalid),
        ))
        .into();
        assert_eq!(sig_err.code, code::SIGNED_SIGNATURE_INVALID);
    }
}
