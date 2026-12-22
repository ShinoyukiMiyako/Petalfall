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
    /// 实例的包文件夹与共享池是同一个文件夹，不能单独从实例移除其中的包。detail：`{ instances, kind }`，instances 为
    /// 用着这个文件夹的全部实例，kind 为 resource_pack / shader。
    pub const PACK_FOLDER_IS_POOL: &str = "pack_folder_is_pool";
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
        CoreError::PackFolderIsPool { .. } => code::PACK_FOLDER_IS_POOL,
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
        CoreError::PackFolderIsPool { instances, kind } => {
            detail.insert("instances".to_owned(), json!(instances));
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
        CoreError::Install(InstallError::OptiFineLoaderIncompatible {
            edition,
            loader,
            loader_version,
        }) => {
            detail.insert("reason".to_owned(), json!("optifine_loader_incompatible"));
            detail.insert("edition".to_owned(), json!(edition));
            detail.insert("loader".to_owned(), json!(loader));
            detail.insert("loader_version".to_owned(), json!(loader_version));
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
mod tests;
