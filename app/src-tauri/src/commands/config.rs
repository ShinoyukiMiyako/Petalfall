//! 全局配置：读取、按字段更新，以及游戏目录的并存、切换与检查。

use std::path::{Path, PathBuf};

use petalfall_core::config::{validate_launch_defaults, UiLanguage};
use petalfall_core::data_format::GuardMode;
use petalfall_core::folders::{
    default_game_dir, inspect_game_directory as inspect_dir, probe_dir, validate_game_dir,
};
use petalfall_core::{
    AfterLaunch, CoreError, DownloadSourcePolicy, EnvVar, GameDirProblem, GameDirectoryEntry,
    IsolationPolicy, MemorySettings, NamedDirectory, Petalfall, ProxyMode, Resolution,
    TextureService, WorldBackupSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, State};

use crate::commands::CommandError;
use crate::facade::Facade;

/// `default_java` 取这个值表示按版本自动选择。
pub const DEFAULT_JAVA_AUTO: &str = "auto";

/// 同时下载的文件数的取值范围（设置页滑杆 8-256，步进 8；后端只挡住会让下载池卡死或失控的值）。
const CONCURRENCY_RANGE: std::ops::RangeInclusive<usize> = 1..=256;

/// 下载速度上限的取值范围，字节/秒，与设置页一致：0.1 到 1000 MB/s（MB 按 1024 × 1024 字节）。
const SPEED_LIMIT_RANGE: std::ops::RangeInclusive<u64> = 104_858..=1000 * 1024 * 1024;

/// 最大堆的下限（MB），与设置页内存滑杆的最小值一致。
const MIN_MAX_MEMORY_MB: u32 = 1024;

/// 每个存档保留的自动备份份数。至少 1 份，否则刚备份完就被清掉；上限只挡住失控的值。
const KEEP_PER_WORLD_RANGE: std::ops::RangeInclusive<u32> = 1..=50;

/// 全部备份的总量上限（GB）。至少 1 GB；上限只挡住失控的值。
const MAX_TOTAL_GB_RANGE: std::ops::RangeInclusive<u32> = 1..=1000;

/// 全局配置 DTO。
///
/// 枚举在 petalfall-core 已 derive Serialize 且为 snake_case，直接内嵌即得稳定的 JSON 表示，
/// 且与 `update_config` 的入参同名。
#[derive(Debug, Serialize)]
pub struct ConfigDto {
    /// 当前游戏目录（`.minecraft`）绝对路径。
    pub game_dir: String,
    /// 数据目录下的默认游戏目录，「用回默认位置」用它。
    pub default_game_dir: String,
    /// 数据目录绝对路径。
    pub data_dir: String,
    /// 文件下载源策略。
    pub download_source: DownloadSourcePolicy,
    /// 版本列表源策略。
    pub version_list_source: DownloadSourcePolicy,
    /// 批量下载文件级并发上限。
    pub download_concurrency: usize,
    /// 是否限制下载速度。
    pub limit_download_speed: bool,
    /// 下载速度上限，字节/秒。关着限速时也照样回传，界面打开时显示上次填的值。
    pub download_speed_limit: u64,
    /// 内存分配设置（含是否自动分配）。
    pub memory: MemorySettings,
    /// 全局版本隔离档位。
    pub isolation_policy: IsolationPolicy,
    /// 是否填了自定义的微软登录 client_id（不回传 id 本身）。没填时用运行期环境变量或构建时内嵌的值。
    pub has_client_id: bool,
    /// 微软登录能不能用：配置、环境变量、构建时内嵌三处至少有一个 client_id。
    pub microsoft_login_available: bool,
    /// 找不到匹配 Java 时是否自动下载。
    pub auto_download_java: bool,
    /// 全局默认 Java：`"auto"` 或 java 可执行文件绝对路径。
    pub default_java: String,
    /// 默认窗口尺寸，未指定时为 null。
    pub default_resolution: Option<Resolution>,
    pub default_fullscreen: bool,
    pub global_jvm_args: Vec<String>,
    pub global_env_vars: Vec<EnvVar>,
    pub shared_screenshots: bool,
    /// 游戏启动后启动器窗口的去留。
    pub after_launch: AfterLaunch,
    /// 是否自动检查启动器更新。
    pub check_updates: bool,
    /// 自定义缓存目录；未设置时为 null。
    pub cache_directory: Option<String>,
    /// 主页当前选中的实例 id；未选择时为 null。
    pub selected_version: Option<String>,
    /// 用户跳过的启动器版本。
    pub skipped_update_version: Option<String>,
    /// 自动检查已提示过的启动器版本。
    pub notified_update_version: Option<String>,
    /// 生效的界面语言（选过的，或没选过时按系统显示语言推出）：`"zh-CN"`、`"en-US"` 或 `"zh-TW"`。
    pub language: UiLanguage,
    /// 手动添加的 java 可执行文件路径（java.exe），只经 add_java_path / remove_java_path 修改。
    pub extra_java_paths: Vec<String>,
    /// 启动前是否把这次用的 Java 设为 Windows 图形设置里的「高性能」。
    pub prefer_dedicated_gpu: bool,
    /// 启动前是否跳过游戏的首次无障碍引导。
    pub skip_accessibility_onboarding: bool,
    /// 新建实例与导入整合包时是否沿用默认设置（数据目录里的模板）。
    pub new_instance_template: bool,
    /// 存档自动备份：`{ auto, keep_per_world, max_total_gb }`。
    pub world_backup: WorldBackupSettings,
    /// 作者关掉了第三方分发的 CurseForge 文件拿不到下载地址时，是否拼出 CDN 地址直接下载。
    pub download_restricted_curseforge_files: bool,
    /// 手动下载清单打开期间是否定期检查系统的下载文件夹，自动认领清单上的文件。
    pub watch_downloads_for_curseforge_files: bool,
    /// 游戏语言是否跟随系统显示语言。
    pub follow_system_game_language: bool,
    /// 联网代理档位：`system`、`none`、`http`、`socks5`。
    pub proxy_mode: ProxyMode,
    /// 指定代理的主机；没填为空串。档位不是指定代理时也照样回传，界面切回来时不必重填。
    pub proxy_host: String,
    /// 指定代理的端口；没填为 null。
    pub proxy_port: Option<u16>,
}

pub(crate) fn config_dto(petalfall: &Petalfall) -> ConfigDto {
    let config = petalfall.config();
    ConfigDto {
        game_dir: petalfall.game_dir().display().to_string(),
        default_game_dir: default_game_dir(petalfall.data_dir()).display().to_string(),
        data_dir: petalfall.data_dir().display().to_string(),
        download_source: config.download_source,
        version_list_source: config.version_list_source,
        download_concurrency: config.download_concurrency,
        limit_download_speed: config.limit_download_speed,
        download_speed_limit: config.download_speed_limit,
        memory: config.memory,
        isolation_policy: config.isolation_policy,
        has_client_id: config.msa_client_id.is_some(),
        microsoft_login_available: petalfall.microsoft_login_available(),
        auto_download_java: config.auto_download_java,
        default_java: match &config.default_java {
            Some(path) => path.display().to_string(),
            None => DEFAULT_JAVA_AUTO.to_owned(),
        },
        default_resolution: config.default_resolution,
        default_fullscreen: config.default_fullscreen,
        global_jvm_args: config.global_jvm_args.clone(),
        global_env_vars: config.global_env_vars.clone(),
        shared_screenshots: config.shared_screenshots,
        after_launch: config.after_launch,
        check_updates: config.check_updates,
        cache_directory: config
            .cache_directory
            .as_ref()
            .map(|dir| dir.display().to_string()),
        selected_version: config.selected_version.clone(),
        skipped_update_version: config.skipped_update_version.clone(),
        notified_update_version: config.notified_update_version.clone(),
        language: petalfall.ui_language(),
        extra_java_paths: config
            .extra_java_paths
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        prefer_dedicated_gpu: config.prefer_dedicated_gpu,
        skip_accessibility_onboarding: config.skip_accessibility_onboarding,
        new_instance_template: config.new_instance_template,
        world_backup: config.world_backup,
        download_restricted_curseforge_files: config.download_restricted_curseforge_files,
        watch_downloads_for_curseforge_files: config.watch_downloads_for_curseforge_files,
        follow_system_game_language: config.follow_system_game_language,
        proxy_mode: config.proxy_mode,
        proxy_host: config.proxy_host.clone().unwrap_or_default(),
        proxy_port: config.proxy_port,
    }
}

/// 只在内存里读，持读锁的时间只有一次结构体拷贝。
pub(crate) async fn read_config(facade: &Facade) -> ConfigDto {
    config_dto(&*facade.read().await)
}

/// 读取全局配置。
#[tauri::command]
pub async fn get_config(facade: State<'_, Facade>) -> Result<ConfigDto, CommandError> {
    Ok(read_config(&facade).await)
}

/// 本次生效的界面语言（选过的，或没选过时按系统显示语言推出）。前端在加载任何文案之前读一次；只读内存，不会被
/// 任何长任务挡住。
#[tauri::command]
pub async fn get_ui_language(facade: State<'_, Facade>) -> Result<UiLanguage, CommandError> {
    Ok(facade.read().await.ui_language())
}

/// 内存设置入参：三个字段都必须给出。缺 `auto` 时若按默认值补上，界面上关掉的自动分配会被
/// 悄悄打开，所以不复用配置文件那套带默认值的反序列化。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryInput {
    pub max_mb: u32,
    pub min_mb: Option<u32>,
    pub auto: bool,
}

/// 存档自动备份入参：三项都必须给出，理由与 [`MemoryInput`] 相同（缺 `auto` 时按默认值补上，界面上关掉的
/// 自动备份会被悄悄打开）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldBackupInput {
    pub auto: bool,
    pub keep_per_world: u32,
    pub max_total_gb: u32,
}

/// 解析好的配置修改；`None` 的字段不动。
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ConfigPatch {
    download_source: Option<DownloadSourcePolicy>,
    version_list_source: Option<DownloadSourcePolicy>,
    download_concurrency: Option<usize>,
    limit_download_speed: Option<bool>,
    download_speed_limit: Option<u64>,
    memory: Option<MemorySettings>,
    isolation_policy: Option<IsolationPolicy>,
    auto_download_java: Option<bool>,
    cache_directory: Option<PathBuf>,
    /// `Some(None)` 是清掉填过的 client_id。
    client_id: Option<Option<String>>,
    selected_version: Option<String>,
    after_launch: Option<AfterLaunch>,
    check_updates: Option<bool>,
    default_java: Option<Option<PathBuf>>,
    default_resolution: Option<Option<Resolution>>,
    default_fullscreen: Option<bool>,
    global_jvm_args: Option<Vec<String>>,
    global_env_vars: Option<Vec<EnvVar>>,
    shared_screenshots: Option<bool>,
    skipped_update_version: Option<String>,
    notified_update_version: Option<String>,
    language: Option<UiLanguage>,
    prefer_dedicated_gpu: Option<bool>,
    skip_accessibility_onboarding: Option<bool>,
    new_instance_template: Option<bool>,
    world_backup: Option<WorldBackupSettings>,
    download_restricted_curseforge_files: Option<bool>,
    watch_downloads_for_curseforge_files: Option<bool>,
    follow_system_game_language: Option<bool>,
    proxy_mode: Option<ProxyMode>,
    /// `Some(None)` 是清掉填过的主机（入参为空串）。
    proxy_host: Option<Option<String>>,
    proxy_port: Option<u16>,
}

/// 未解析的配置修改，字段与 `update_config` 的入参一一对应。
#[derive(Debug, Default)]
pub(crate) struct RawConfigPatch {
    pub download_source: Option<String>,
    pub version_list_source: Option<String>,
    pub download_concurrency: Option<usize>,
    pub limit_download_speed: Option<bool>,
    pub download_speed_limit: Option<u64>,
    pub memory: Option<MemoryInput>,
    pub isolation_policy: Option<String>,
    pub auto_download_java: Option<bool>,
    pub cache_directory: Option<String>,
    pub client_id: Option<String>,
    pub clear_client_id: Option<bool>,
    pub selected_version: Option<String>,
    pub after_launch: Option<String>,
    pub check_updates: Option<bool>,
    pub default_java: Option<String>,
    pub default_resolution: Option<Resolution>,
    pub clear_default_resolution: Option<bool>,
    pub default_fullscreen: Option<bool>,
    pub global_jvm_args: Option<Vec<String>>,
    pub global_env_vars: Option<Vec<EnvVar>>,
    pub shared_screenshots: Option<bool>,
    pub skipped_update_version: Option<String>,
    pub notified_update_version: Option<String>,
    pub language: Option<String>,
    pub prefer_dedicated_gpu: Option<bool>,
    pub skip_accessibility_onboarding: Option<bool>,
    pub new_instance_template: Option<bool>,
    pub world_backup: Option<WorldBackupInput>,
    pub download_restricted_curseforge_files: Option<bool>,
    pub watch_downloads_for_curseforge_files: Option<bool>,
    pub follow_system_game_language: Option<bool>,
    pub proxy_mode: Option<String>,
    pub proxy_host: Option<String>,
    /// 收成比 u16 宽的整数：越界的端口要报 invalid_argument，不能在反序列化那一层就以别的错误失败。
    pub proxy_port: Option<u32>,
}

/// 更新全局配置：字段全可选，未提供者不动。先把全部参数校验完再拿写锁：有一个非法就整体拒绝，
/// 不会改了一半才报错，也不落盘。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_config(
    download_source: Option<String>,
    version_list_source: Option<String>,
    download_concurrency: Option<usize>,
    limit_download_speed: Option<bool>,
    download_speed_limit: Option<u64>,
    memory: Option<MemoryInput>,
    isolation_policy: Option<String>,
    auto_download_java: Option<bool>,
    cache_directory: Option<String>,
    client_id: Option<String>,
    clear_client_id: Option<bool>,
    selected_version: Option<String>,
    after_launch: Option<String>,
    check_updates: Option<bool>,
    default_java: Option<String>,
    default_resolution: Option<Resolution>,
    clear_default_resolution: Option<bool>,
    default_fullscreen: Option<bool>,
    global_jvm_args: Option<Vec<String>>,
    global_env_vars: Option<Vec<EnvVar>>,
    shared_screenshots: Option<bool>,
    skipped_update_version: Option<String>,
    notified_update_version: Option<String>,
    language: Option<String>,
    prefer_dedicated_gpu: Option<bool>,
    skip_accessibility_onboarding: Option<bool>,
    new_instance_template: Option<bool>,
    world_backup: Option<WorldBackupInput>,
    download_restricted_curseforge_files: Option<bool>,
    watch_downloads_for_curseforge_files: Option<bool>,
    follow_system_game_language: Option<bool>,
    proxy_mode: Option<String>,
    proxy_host: Option<String>,
    proxy_port: Option<u32>,
    facade: State<'_, Facade>,
    textures: State<'_, TextureService>,
) -> Result<(), CommandError> {
    let raw = RawConfigPatch {
        download_source,
        version_list_source,
        download_concurrency,
        limit_download_speed,
        download_speed_limit,
        memory,
        isolation_policy,
        auto_download_java,
        cache_directory,
        client_id,
        clear_client_id,
        selected_version,
        after_launch,
        check_updates,
        default_java,
        default_resolution,
        clear_default_resolution,
        default_fullscreen,
        global_jvm_args,
        global_env_vars,
        shared_screenshots,
        skipped_update_version,
        notified_update_version,
        language,
        prefer_dedicated_gpu,
        skip_accessibility_onboarding,
        new_instance_template,
        world_backup,
        download_restricted_curseforge_files,
        watch_downloads_for_curseforge_files,
        follow_system_game_language,
        proxy_mode,
        proxy_host,
        proxy_port,
    };
    update_config_and_textures(&facade, &textures, raw).await
}

/// 同 [`update_config_with`]；改了代理设置时让托管的材质服务换用门面的新客户端，它是启动时按门面当时的客户端建的，
/// 不会跟着门面换。拿着读锁换：之后再改代理的命令要等它放开，换上的不会是被后来者取代的那个客户端。
async fn update_config_and_textures(
    facade: &Facade,
    textures: &TextureService,
    raw: RawConfigPatch,
) -> Result<(), CommandError> {
    let proxy = raw.proxy_mode.is_some() || raw.proxy_host.is_some() || raw.proxy_port.is_some();
    update_config_with(facade, raw).await?;
    if proxy {
        facade.read().await.refresh_texture_client(textures);
    }
    Ok(())
}

pub(crate) async fn update_config_with(
    facade: &Facade,
    raw: RawConfigPatch,
) -> Result<(), CommandError> {
    let patch = parse_patch(raw).await?;
    facade
        .update(|petalfall| apply_patch(petalfall, patch))
        .await
}

async fn parse_patch(raw: RawConfigPatch) -> Result<ConfigPatch, CommandError> {
    let default_java = match raw.default_java {
        Some(value) => Some(parse_default_java(&value).await?),
        None => None,
    };
    // Tauri 的可选入参不能区分 null 与省略，沿用 clearClientId 的显式清除约定。
    let default_resolution = match (raw.default_resolution, raw.clear_default_resolution) {
        (Some(_), Some(true)) => {
            return Err(CommandError::invalid_argument(
                "defaultResolution 与 clearDefaultResolution 不能同时提供",
            ));
        }
        (None, Some(true)) => Some(None),
        (resolution, _) => resolution.map(Some),
    };
    validate_launch_defaults(
        raw.default_resolution,
        raw.global_jvm_args.as_deref().unwrap_or_default(),
        raw.global_env_vars.as_deref().unwrap_or_default(),
    )
    .map_err(|err| {
        CommandError::invalid_argument(&err.reason)
            .with_detail(json!({ "field": err.field, "reason": err.reason }))
    })?;
    Ok(ConfigPatch {
        download_source: raw
            .download_source
            .as_deref()
            .map(parse_download_source_policy)
            .transpose()?,
        version_list_source: raw
            .version_list_source
            .as_deref()
            .map(parse_download_source_policy)
            .transpose()?,
        download_concurrency: raw
            .download_concurrency
            .map(validate_concurrency)
            .transpose()?,
        limit_download_speed: raw.limit_download_speed,
        download_speed_limit: raw
            .download_speed_limit
            .map(validate_speed_limit)
            .transpose()?,
        memory: raw.memory.map(validate_memory).transpose()?,
        isolation_policy: raw
            .isolation_policy
            .as_deref()
            .map(parse_isolation_policy)
            .transpose()?,
        auto_download_java: raw.auto_download_java,
        cache_directory: raw.cache_directory.map(PathBuf::from),
        client_id: parse_client_id(raw.client_id, raw.clear_client_id)?,
        selected_version: raw.selected_version,
        after_launch: raw
            .after_launch
            .as_deref()
            .map(parse_after_launch)
            .transpose()?,
        check_updates: raw.check_updates,
        default_java,
        default_resolution,
        default_fullscreen: raw.default_fullscreen,
        global_jvm_args: raw.global_jvm_args,
        global_env_vars: raw.global_env_vars,
        shared_screenshots: raw.shared_screenshots,
        skipped_update_version: raw.skipped_update_version,
        notified_update_version: raw.notified_update_version,
        language: raw.language.as_deref().map(parse_language).transpose()?,
        prefer_dedicated_gpu: raw.prefer_dedicated_gpu,
        skip_accessibility_onboarding: raw.skip_accessibility_onboarding,
        new_instance_template: raw.new_instance_template,
        world_backup: raw.world_backup.map(validate_world_backup).transpose()?,
        download_restricted_curseforge_files: raw.download_restricted_curseforge_files,
        watch_downloads_for_curseforge_files: raw.watch_downloads_for_curseforge_files,
        follow_system_game_language: raw.follow_system_game_language,
        proxy_mode: raw
            .proxy_mode
            .as_deref()
            .map(parse_proxy_mode)
            .transpose()?,
        proxy_host: raw
            .proxy_host
            .as_deref()
            .map(parse_proxy_host)
            .transpose()?,
        proxy_port: raw.proxy_port.map(validate_proxy_port).transpose()?,
    })
}

fn apply_patch(petalfall: &mut Petalfall, patch: ConfigPatch) -> Result<(), CommandError> {
    if let Some(policy) = patch.download_source {
        petalfall.set_download_source(policy);
    }
    if let Some(policy) = patch.version_list_source {
        petalfall.set_version_list_source(policy);
    }
    if let Some(concurrency) = patch.download_concurrency {
        petalfall.set_download_concurrency(concurrency);
    }
    if patch.limit_download_speed.is_some() || patch.download_speed_limit.is_some() {
        let config = petalfall.config();
        let enabled = patch
            .limit_download_speed
            .unwrap_or(config.limit_download_speed);
        let limit = patch
            .download_speed_limit
            .unwrap_or(config.download_speed_limit);
        petalfall.set_download_speed_limit(enabled, limit);
    }
    if let Some(memory) = patch.memory {
        petalfall.set_memory(memory);
    }
    if let Some(policy) = patch.isolation_policy {
        petalfall.set_isolation_policy(policy);
    }
    if let Some(enabled) = patch.auto_download_java {
        petalfall.set_auto_download_java(enabled);
    }
    if let Some(dir) = patch.cache_directory {
        petalfall.set_cache_directory(Some(dir));
    }
    match patch.client_id {
        Some(Some(id)) => petalfall.set_client_id(id),
        Some(None) => petalfall.clear_client_id(),
        None => {}
    }
    if let Some(id) = patch.selected_version {
        petalfall.set_selected_version(Some(id));
    }
    if let Some(after) = patch.after_launch {
        petalfall.set_after_launch(after);
    }
    if let Some(enabled) = patch.check_updates {
        petalfall.set_check_updates(enabled);
    }
    if let Some(java) = patch.default_java {
        petalfall.set_default_java(java);
    }
    if let Some(resolution) = patch.default_resolution {
        petalfall.set_default_resolution(resolution);
    }
    if let Some(fullscreen) = patch.default_fullscreen {
        petalfall.set_default_fullscreen(fullscreen);
    }
    if let Some(args) = patch.global_jvm_args {
        petalfall.set_global_jvm_args(args);
    }
    if let Some(env) = patch.global_env_vars {
        petalfall.set_global_env_vars(env);
    }
    if let Some(enabled) = patch.shared_screenshots {
        petalfall.set_shared_screenshots(enabled);
    }
    if let Some(version) = patch.skipped_update_version {
        petalfall.set_skipped_update_version(Some(version));
    }
    if let Some(version) = patch.notified_update_version {
        petalfall.set_notified_update_version(Some(version));
    }
    if let Some(language) = patch.language {
        petalfall.set_language(language);
    }
    if let Some(enabled) = patch.prefer_dedicated_gpu {
        petalfall.set_prefer_dedicated_gpu(enabled);
    }
    if let Some(enabled) = patch.skip_accessibility_onboarding {
        petalfall.set_skip_accessibility_onboarding(enabled);
    }
    if let Some(enabled) = patch.new_instance_template {
        petalfall.set_new_instance_template(enabled);
    }
    if let Some(settings) = patch.world_backup {
        petalfall.set_world_backup(settings);
    }
    if let Some(enabled) = patch.download_restricted_curseforge_files {
        petalfall.set_download_restricted_curseforge_files(enabled);
    }
    if let Some(enabled) = patch.watch_downloads_for_curseforge_files {
        petalfall.set_watch_downloads_for_curseforge_files(enabled);
    }
    if let Some(enabled) = patch.follow_system_game_language {
        petalfall.set_follow_system_game_language(enabled);
    }
    if patch.proxy_mode.is_some() || patch.proxy_host.is_some() || patch.proxy_port.is_some() {
        let config = petalfall.config();
        let mode = patch.proxy_mode.unwrap_or(config.proxy_mode);
        let host = patch
            .proxy_host
            .unwrap_or_else(|| config.proxy_host.clone());
        let port = patch.proxy_port.or(config.proxy_port);
        // 三项可以分开改，按改完之后的组合交给门面判断：指定代理却缺主机或端口时它报错，整个补丁不生效。
        petalfall.set_proxy(mode, host, port)?;
    }
    Ok(())
}

// 字符串取值统一用核心类型 serde 的 snake_case 表示，与出参 DTO 同一套命名，round-trip 一致。
// 非法值报 invalid_argument，绝不静默兜底一个默认值。

fn parse_download_source_policy(name: &str) -> Result<DownloadSourcePolicy, CommandError> {
    match name {
        "auto" => Ok(DownloadSourcePolicy::Auto),
        "official_first" => Ok(DownloadSourcePolicy::OfficialFirst),
        "mirror_first" => Ok(DownloadSourcePolicy::MirrorFirst),
        other => Err(CommandError::invalid_argument(format!(
            "未知下载源策略 {other}（支持 auto/official_first/mirror_first）"
        ))),
    }
}

fn parse_isolation_policy(name: &str) -> Result<IsolationPolicy, CommandError> {
    match name {
        "disabled" => Ok(IsolationPolicy::Disabled),
        "mod_loaders_only" => Ok(IsolationPolicy::ModLoadersOnly),
        "non_release_only" => Ok(IsolationPolicy::NonReleaseOnly),
        "mod_loaders_and_non_release" => Ok(IsolationPolicy::ModLoadersAndNonRelease),
        "all" => Ok(IsolationPolicy::All),
        other => Err(CommandError::invalid_argument(format!(
            "未知隔离档位 {other}"
        ))),
    }
}

fn parse_after_launch(name: &str) -> Result<AfterLaunch, CommandError> {
    match name {
        "keep" => Ok(AfterLaunch::Keep),
        "minimize" => Ok(AfterLaunch::Minimize),
        "close" => Ok(AfterLaunch::Close),
        other => Err(CommandError::invalid_argument(format!(
            "未知的启动后行为 {other}（支持 keep/minimize/close）"
        ))),
    }
}

fn parse_language(name: &str) -> Result<UiLanguage, CommandError> {
    match name {
        "zh-CN" => Ok(UiLanguage::ZhCn),
        "en-US" => Ok(UiLanguage::EnUs),
        "zh-TW" => Ok(UiLanguage::ZhTw),
        other => Err(CommandError::invalid_argument(format!(
            "未知的界面语言 {other}（支持 zh-CN、en-US、zh-TW）"
        ))),
    }
}

fn parse_proxy_mode(name: &str) -> Result<ProxyMode, CommandError> {
    match name {
        "system" => Ok(ProxyMode::System),
        "none" => Ok(ProxyMode::None),
        "http" => Ok(ProxyMode::Http),
        "socks5" => Ok(ProxyMode::Socks5),
        other => Err(CommandError::invalid_argument(format!(
            "未知代理档位 {other}（支持 system/none/http/socks5）"
        ))),
    }
}

/// 代理主机：去掉首尾空白，空串表示清掉；IPv6 可带方括号，存的时候去掉。只收主机名或 IP，协议、端口、路径、
/// 账号都不收：拼代理地址时它们会拼出另一个地址。不合法的 detail 带 `reason`（`bad_proxy_host`）与 `host`。
fn parse_proxy_host(raw: &str) -> Result<Option<String>, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let host = trimmed
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(trimmed);
    let malformed = host.is_empty()
        || host.len() > 253
        || host.contains("://")
        || host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '@' | '[' | ']' | '?' | '#'))
        // 带冒号的只能是 IPv6 地址；`127.0.0.1:7890` 是把端口填进了主机。
        || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err());
    if malformed {
        return Err(CommandError::invalid_argument(format!(
            "代理主机 {trimmed} 不合法：请只填写主机名或 IP，端口单独填写"
        ))
        .with_detail(
            json!({ "field": "proxyHost", "reason": "bad_proxy_host", "host": trimmed }),
        ));
    }
    Ok(Some(host.to_owned()))
}

fn validate_proxy_port(value: u32) -> Result<u16, CommandError> {
    match u16::try_from(value) {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(CommandError::invalid_argument(format!(
            "代理端口须在 1 到 65535 之间，收到 {value}"
        ))
        .with_detail(json!({ "field": "proxyPort", "reason": "bad_proxy_port", "port": value }))),
    }
}

fn validate_concurrency(value: usize) -> Result<usize, CommandError> {
    if CONCURRENCY_RANGE.contains(&value) {
        Ok(value)
    } else {
        Err(CommandError::invalid_argument(format!(
            "同时下载的文件数须在 {} 到 {} 之间，收到 {value}",
            CONCURRENCY_RANGE.start(),
            CONCURRENCY_RANGE.end()
        )))
    }
}

fn validate_speed_limit(value: u64) -> Result<u64, CommandError> {
    if SPEED_LIMIT_RANGE.contains(&value) {
        Ok(value)
    } else {
        Err(CommandError::invalid_argument(format!(
            "下载速度上限须在 {} 到 {} 字节/秒之间，收到 {value}",
            SPEED_LIMIT_RANGE.start(),
            SPEED_LIMIT_RANGE.end()
        )))
    }
}

fn validate_memory(input: MemoryInput) -> Result<MemorySettings, CommandError> {
    if input.max_mb < MIN_MAX_MEMORY_MB {
        return Err(CommandError::invalid_argument(format!(
            "最大内存不能低于 {MIN_MAX_MEMORY_MB} MB，收到 {}",
            input.max_mb
        )));
    }
    if let Some(min) = input.min_mb {
        if min == 0 || min > input.max_mb {
            return Err(CommandError::invalid_argument(format!(
                "最小内存须在 1 到最大内存 {} MB 之间，收到 {min}",
                input.max_mb
            )));
        }
    }
    Ok(MemorySettings {
        max_mb: input.max_mb,
        min_mb: input.min_mb,
        auto: input.auto,
    })
}

fn validate_world_backup(input: WorldBackupInput) -> Result<WorldBackupSettings, CommandError> {
    let out_of_range =
        |field: &str, label: &str, value: u32, range: &std::ops::RangeInclusive<u32>| {
            CommandError::invalid_argument(format!(
                "{label}须在 {} 到 {} 之间，收到 {value}",
                range.start(),
                range.end()
            ))
            .with_detail(json!({ "field": field, "value": value }))
        };
    if !KEEP_PER_WORLD_RANGE.contains(&input.keep_per_world) {
        return Err(out_of_range(
            "world_backup.keep_per_world",
            "每个存档保留的自动备份份数",
            input.keep_per_world,
            &KEEP_PER_WORLD_RANGE,
        ));
    }
    if !MAX_TOTAL_GB_RANGE.contains(&input.max_total_gb) {
        return Err(out_of_range(
            "world_backup.max_total_gb",
            "备份总量上限（GB）",
            input.max_total_gb,
            &MAX_TOTAL_GB_RANGE,
        ));
    }
    Ok(WorldBackupSettings {
        auto: input.auto,
        keep_per_world: input.keep_per_world,
        max_total_gb: input.max_total_gb,
    })
}

/// 填新值与清掉二选一；`clearClientId: false` 等于没给。
fn parse_client_id(
    client_id: Option<String>,
    clear: Option<bool>,
) -> Result<Option<Option<String>>, CommandError> {
    match (client_id, clear == Some(true)) {
        (Some(_), true) => Err(CommandError::invalid_argument(
            "clientId 与 clearClientId 不能同时提供",
        )),
        (Some(id), false) => Ok(Some(Some(validate_client_id(id)?))),
        (None, true) => Ok(Some(None)),
        (None, false) => Ok(None),
    }
}

fn validate_client_id(id: String) -> Result<String, CommandError> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(CommandError::invalid_argument("client_id 不能为空"));
    }
    Ok(trimmed.to_owned())
}

/// `"auto"` 为自动选择；否则必须是存在的 java 可执行文件的绝对路径。文件不在的 detail 带 `reason`
/// （`java_missing`）与 `path`：列表是之前探测的，选中时 Java 可能已被卸载。
async fn parse_default_java(value: &str) -> Result<Option<PathBuf>, CommandError> {
    if value == DEFAULT_JAVA_AUTO {
        return Ok(None);
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err(CommandError::invalid_argument(format!(
            "默认 Java 须是 \"{DEFAULT_JAVA_AUTO}\" 或 java 可执行文件的绝对路径，收到 {value}"
        )));
    }
    let is_file = tokio::fs::metadata(&path)
        .await
        .is_ok_and(|meta| meta.is_file());
    if !is_file {
        return Err(
            CommandError::invalid_argument(format!("默认 Java 指向的文件不存在：{value}"))
                .with_detail(
                    json!({ "field": "defaultJava", "reason": "java_missing", "path": value }),
                ),
        );
    }
    Ok(Some(path))
}

// ---- 游戏目录 ----

/// 一条游戏目录记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameDirectoryDto {
    pub name: String,
    pub path: String,
    /// 是否为当前正在使用的目录。
    pub is_current: bool,
    /// 此刻能否访问；为假时记录仍保留。
    pub available: bool,
    /// `versions/` 下的版本目录数，没有 `versions/` 算 0。不可达、探测超时或读取失败时为 null，不等于 0。
    pub version_count: Option<u32>,
}

/// 一条带名字的目录（探测结果与首次启动勾选项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedDirectoryDto {
    pub name: String,
    pub path: String,
}

/// 候选目录的检查结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GameDirectoryInspectionDto {
    pub exists: bool,
    /// 已有 `versions` 文件夹（会直接接管已有游戏文件）。
    pub has_versions: bool,
}

fn game_directory_dto(entry: GameDirectoryEntry) -> GameDirectoryDto {
    GameDirectoryDto {
        name: entry.name,
        path: entry.path.display().to_string(),
        is_current: entry.is_current,
        available: entry.available,
        version_count: entry.version_count,
    }
}

fn named_dto(dir: NamedDirectory) -> NamedDirectoryDto {
    NamedDirectoryDto {
        name: dir.name,
        path: dir.path.display().to_string(),
    }
}

/// 把界面传来的带名目录校验成核心类型：路径按游戏目录规则校验，名字去空白后不能为空。
pub(crate) fn parse_named_directory(
    dto: NamedDirectoryDto,
) -> Result<NamedDirectory, CommandError> {
    let path = validate_game_dir(&dto.path)?;
    let name = dto.name.trim();
    if name.is_empty() {
        return Err(CommandError::invalid_argument(format!(
            "目录 {} 的名称不能为空",
            path.display()
        )));
    }
    Ok(NamedDirectory {
        name: name.to_owned(),
        path,
    })
}

/// 列出全部已知游戏目录：当前目录在前，其余按记录顺序；各目录并发限时探测是否可达与版本数。
#[tauri::command]
pub async fn list_game_directories(
    facade: State<'_, Facade>,
) -> Result<Vec<GameDirectoryDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .game_directories()
        .await
        .into_iter()
        .map(game_directory_dto)
        .collect())
}

/// 探测这台机器上尚未记录的其它启动器的 `.minecraft`。只报告不写入。
#[tauri::command]
pub async fn discover_game_directories(
    facade: State<'_, Facade>,
) -> Result<Vec<NamedDirectoryDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .discover_game_directories()
        .await
        .into_iter()
        .map(named_dto)
        .collect())
}

/// 记下一个额外目录。同路径已记录时只更新名字；与当前目录相同时什么都不做。
#[tauri::command]
pub async fn add_game_directory(
    name: String,
    path: String,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    add_game_directory_with(&facade, &name, &path).await
}

pub(crate) async fn add_game_directory_with(
    facade: &Facade,
    name: &str,
    path: &str,
) -> Result<(), CommandError> {
    let dir = parse_named_directory(NamedDirectoryDto {
        name: name.to_owned(),
        path: path.to_owned(),
    })?;
    facade
        .update(|petalfall| {
            petalfall.add_game_directory(dir.name, dir.path);
            Ok::<_, CommandError>(())
        })
        .await
}

/// 移除一个额外目录的记录（不动磁盘文件）。返回是否真的移除了一条。
#[tauri::command]
pub async fn remove_game_directory(
    path: String,
    facade: State<'_, Facade>,
) -> Result<bool, CommandError> {
    Ok(facade
        .update_if_changed(|petalfall| petalfall.remove_game_directory(Path::new(path.trim())))
        .await?)
}

/// 切换当前游戏目录并落盘；原目录收进其它文件夹。目标必须是此刻可访问的目录。
#[tauri::command]
pub async fn set_game_directory(
    app: AppHandle,
    path: String,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let outcome = set_game_directory_with(&facade, &path).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn set_game_directory_with(
    facade: &Facade,
    raw: &str,
) -> Result<(), CommandError> {
    let target = validate_game_dir(raw)?;
    // 探测在拿写锁之前：挂起的网络盘最多卡住这一个命令，不连累其它读配置的命令。
    if !probe_dir(&target).await {
        return Err(CoreError::InvalidGameDirectory {
            path: target,
            problem: GameDirProblem::Unavailable,
        }
        .into());
    }
    // 目标可能被更新的落樱用过、或记号读不懂：这一版换过去就会读写里面的实例，核对不过就不换，配置不动。
    // 关卡要读写记号，与探测一样在写锁之外的快照上做。
    let snapshot = facade.snapshot().await;
    snapshot.guard_game_dir_at(&target, GuardMode::Use).await?;
    let current = snapshot.probe_current_game_dir().await;
    facade
        .update(|petalfall| {
            petalfall.switch_game_directory(target, &current);
            Ok::<_, CommandError>(())
        })
        .await
}

/// 检查一个候选目录：是否存在、是否已有游戏文件。路径须先通过游戏目录校验。
#[tauri::command]
pub async fn inspect_game_directory(
    path: String,
) -> Result<GameDirectoryInspectionDto, CommandError> {
    let path = validate_game_dir(&path)?;
    let inspection = inspect_dir(&path).await;
    Ok(GameDirectoryInspectionDto {
        exists: inspection.exists,
        has_versions: inspection.has_versions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::error::code;
    use petalfall_core::PetalfallConfig;

    fn facade_in(dir: &Path) -> Facade {
        let petalfall = Petalfall::open(
            PetalfallConfig::default(),
            dir.to_path_buf(),
            dir.join("config.json"),
        )
        .unwrap();
        Facade::new(petalfall)
    }

    #[tokio::test]
    async fn launch_defaults_persist_and_resolution_can_be_cleared_separately() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let resolution = Resolution {
            width: 320,
            height: 4320,
        };
        let env = EnvVar {
            name: "PROFILE".into(),
            value: "a b".into(),
        };
        update_config_with(
            &facade,
            RawConfigPatch {
                default_resolution: Some(resolution),
                default_fullscreen: Some(true),
                global_jvm_args: Some(vec!["-Dname=a b".into()]),
                global_env_vars: Some(vec![env.clone()]),
                shared_screenshots: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let store = petalfall_core::ConfigStore::at(dir.path().join("config.json"));
        let saved = store.load().await.unwrap();
        assert_eq!(saved.default_resolution, Some(resolution));
        assert!(saved.default_fullscreen);
        assert_eq!(saved.global_jvm_args, ["-Dname=a b"]);
        assert_eq!(saved.global_env_vars, std::slice::from_ref(&env));
        assert!(saved.shared_screenshots);
        let dto = read_config(&facade).await;
        assert_eq!(dto.default_resolution, Some(resolution));
        assert!(dto.default_fullscreen);
        assert_eq!(dto.global_jvm_args, saved.global_jvm_args);
        assert_eq!(dto.global_env_vars, [env]);
        assert!(dto.shared_screenshots);

        update_config_with(
            &facade,
            RawConfigPatch {
                clear_default_resolution: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(read_config(&facade).await.default_resolution, None);
        assert_eq!(
            store.load().await.unwrap(),
            PetalfallConfig {
                default_resolution: None,
                ..saved
            }
        );
    }

    #[tokio::test]
    async fn invalid_launch_default_rejects_the_entire_patch() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        for (patch, field) in [
            (
                RawConfigPatch {
                    default_resolution: Some(Resolution {
                        width: 7681,
                        height: 720,
                    }),
                    ..Default::default()
                },
                "default_resolution",
            ),
            (
                RawConfigPatch {
                    global_jvm_args: Some(vec!["-Dname=a\nb".into()]),
                    ..Default::default()
                },
                "global_jvm_args",
            ),
            (
                RawConfigPatch {
                    global_env_vars: Some(vec![EnvVar {
                        name: "java_tool_options".into(),
                        value: "x".into(),
                    }]),
                    ..Default::default()
                },
                "global_env_vars",
            ),
        ] {
            let err = update_config_with(
                &facade,
                RawConfigPatch {
                    shared_screenshots: Some(true),
                    ..patch
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
            assert_eq!(err.detail.unwrap()["field"], field);
            assert!(!read_config(&facade).await.shared_screenshots);
        }
        let err = parse_patch(RawConfigPatch {
            default_resolution: Some(Resolution::default()),
            clear_default_resolution: Some(true),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
    }

    #[test]
    fn enum_strings_roundtrip_with_serde_names() {
        for policy in [
            DownloadSourcePolicy::Auto,
            DownloadSourcePolicy::OfficialFirst,
            DownloadSourcePolicy::MirrorFirst,
        ] {
            let name = serde_json::to_value(policy).unwrap();
            assert_eq!(
                parse_download_source_policy(name.as_str().unwrap()).unwrap(),
                policy
            );
        }
        for policy in [
            IsolationPolicy::Disabled,
            IsolationPolicy::ModLoadersOnly,
            IsolationPolicy::NonReleaseOnly,
            IsolationPolicy::ModLoadersAndNonRelease,
            IsolationPolicy::All,
        ] {
            let name = serde_json::to_value(policy).unwrap();
            assert_eq!(
                parse_isolation_policy(name.as_str().unwrap()).unwrap(),
                policy
            );
        }
        for after in [AfterLaunch::Keep, AfterLaunch::Minimize, AfterLaunch::Close] {
            let name = serde_json::to_value(after).unwrap();
            assert_eq!(parse_after_launch(name.as_str().unwrap()).unwrap(), after);
        }
        for language in [UiLanguage::ZhCn, UiLanguage::EnUs, UiLanguage::ZhTw] {
            let name = serde_json::to_value(language).unwrap();
            assert_eq!(parse_language(name.as_str().unwrap()).unwrap(), language);
        }
        for bad in ["zh-cn", "zh_CN", "zh-HK", "en", "fr-FR", ""] {
            assert_eq!(
                parse_language(bad).unwrap_err().code,
                code::INVALID_ARGUMENT,
                "{bad}"
            );
        }
        assert_eq!(
            parse_download_source_policy("bmclapi").unwrap_err().code,
            code::INVALID_ARGUMENT
        );
        assert_eq!(
            parse_isolation_policy("Disabled").unwrap_err().code,
            code::INVALID_ARGUMENT
        );
        assert_eq!(
            parse_after_launch("Minimize").unwrap_err().code,
            code::INVALID_ARGUMENT
        );
    }

    #[test]
    fn concurrency_and_memory_bounds_are_enforced() {
        assert_eq!(validate_concurrency(1).unwrap(), 1);
        assert_eq!(validate_concurrency(256).unwrap(), 256);
        assert!(
            validate_concurrency(0).is_err(),
            "0 会让下载池永远拿不到许可"
        );
        assert!(validate_concurrency(257).is_err());

        let ok = MemoryInput {
            max_mb: 1024,
            min_mb: Some(1024),
            auto: false,
        };
        assert_eq!(
            validate_memory(ok).unwrap(),
            MemorySettings {
                max_mb: 1024,
                min_mb: Some(1024),
                auto: false
            }
        );
        for bad in [
            MemoryInput {
                max_mb: 1023,
                min_mb: None,
                auto: true,
            },
            MemoryInput {
                max_mb: 4096,
                min_mb: Some(4097),
                auto: false,
            },
            MemoryInput {
                max_mb: 4096,
                min_mb: Some(0),
                auto: false,
            },
        ] {
            assert_eq!(
                validate_memory(bad).unwrap_err().code,
                code::INVALID_ARGUMENT
            );
        }
    }

    #[test]
    fn memory_input_requires_every_field() {
        let missing_auto = serde_json::json!({"max_mb": 4096, "min_mb": null});
        assert!(serde_json::from_value::<MemoryInput>(missing_auto).is_err());
        let camel = serde_json::json!({"maxMb": 4096, "min_mb": null, "auto": true});
        assert!(serde_json::from_value::<MemoryInput>(camel).is_err());
        let full = serde_json::json!({"max_mb": 4096, "min_mb": null, "auto": false});
        assert!(!serde_json::from_value::<MemoryInput>(full).unwrap().auto);
    }

    /// 份数与总量上限按闭区间校验，越界报 invalid_argument 并在 detail.field 指出是哪一项。
    #[test]
    fn world_backup_bounds_are_enforced_per_field() {
        let input = |keep_per_world, max_total_gb| WorldBackupInput {
            auto: false,
            keep_per_world,
            max_total_gb,
        };
        for (keep, gb) in [(1, 1), (50, 1000), (5, 20)] {
            assert_eq!(
                validate_world_backup(input(keep, gb)).unwrap(),
                WorldBackupSettings {
                    auto: false,
                    keep_per_world: keep,
                    max_total_gb: gb,
                }
            );
        }
        for (keep, gb, field, value) in [
            (0, 20, "world_backup.keep_per_world", 0),
            (51, 20, "world_backup.keep_per_world", 51),
            (5, 0, "world_backup.max_total_gb", 0),
            (5, 1001, "world_backup.max_total_gb", 1001),
            (u32::MAX, 20, "world_backup.keep_per_world", u32::MAX),
        ] {
            let err = validate_world_backup(input(keep, gb)).unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{keep} {gb}");
            let detail = err.detail.unwrap();
            assert_eq!(detail["field"], field, "{keep} {gb}");
            assert_eq!(detail["value"], value, "{keep} {gb}");
        }
    }

    #[test]
    fn world_backup_input_requires_every_field() {
        for partial in [
            serde_json::json!({"keep_per_world": 5, "max_total_gb": 20}),
            serde_json::json!({"auto": true, "max_total_gb": 20}),
            serde_json::json!({"auto": true, "keep_per_world": 5}),
            serde_json::json!({"auto": true, "keepPerWorld": 5, "max_total_gb": 20}),
            serde_json::json!({"auto": true, "keep_per_world": 5, "max_total_gb": 20, "extra": 1}),
            serde_json::json!({"auto": true, "keep_per_world": -1, "max_total_gb": 20}),
        ] {
            assert!(
                serde_json::from_value::<WorldBackupInput>(partial.clone()).is_err(),
                "{partial}"
            );
        }
        let full = serde_json::json!({"auto": false, "keep_per_world": 10, "max_total_gb": 50});
        assert_eq!(
            serde_json::from_value::<WorldBackupInput>(full).unwrap(),
            WorldBackupInput {
                auto: false,
                keep_per_world: 10,
                max_total_gb: 50,
            }
        );
    }

    /// 自动备份设置三项一起写：出参与落盘都是写下的值；任一项越界整体拒绝，别的字段也不生效。
    #[tokio::test]
    async fn world_backup_patch_is_written_whole_and_rejected_whole() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(
            initial["world_backup"],
            serde_json::json!({ "auto": true, "keep_per_world": 5, "max_total_gb": 20 })
        );

        update_config_with(
            &facade,
            RawConfigPatch {
                world_backup: Some(WorldBackupInput {
                    auto: false,
                    keep_per_world: 10,
                    max_total_gb: 50,
                }),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let written = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(
            written["world_backup"],
            serde_json::json!({ "auto": false, "keep_per_world": 10, "max_total_gb": 50 })
        );
        let reloaded = petalfall_core::ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert_eq!(
            reloaded.world_backup,
            WorldBackupSettings {
                auto: false,
                keep_per_world: 10,
                max_total_gb: 50,
            }
        );

        let err = update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                world_backup: Some(WorldBackupInput {
                    auto: true,
                    keep_per_world: 3,
                    max_total_gb: 1001,
                }),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.detail.unwrap()["field"], "world_backup.max_total_gb");
        let after = read_config(&facade).await;
        assert!(after.check_updates, "同一补丁里合法的字段也不生效");
        assert_eq!(after.world_backup, reloaded.world_backup);
    }

    /// 没有 world_backup 的旧配置文件照常读入，取默认值（开、每个存档 5 份、总量 20 GB）。
    #[tokio::test]
    async fn config_without_world_backup_reads_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"check_updates": false, "download_concurrency": 16}"#,
        )
        .unwrap();
        let config = petalfall_core::ConfigStore::at(path).load().await.unwrap();
        assert!(!config.check_updates);
        assert_eq!(config.download_concurrency, 16);
        let petalfall = Petalfall::open(
            config,
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap();
        let dto = serde_json::to_value(config_dto(&petalfall)).unwrap();
        assert_eq!(
            dto["world_backup"],
            serde_json::json!({ "auto": true, "keep_per_world": 5, "max_total_gb": 20 })
        );
    }

    /// 填进 client_id 后微软登录即可用；填之前与清掉之后可不可用，取决于这台机器设没设环境变量、编译时有没有内嵌。
    #[tokio::test]
    async fn microsoft_login_follows_a_saved_then_cleared_client_id() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let before = read_config(&facade).await;
        assert!(!before.has_client_id);
        let has_fallback = option_env!("PETALFALL_MSA_CLIENT_ID")
            .is_some_and(|id| !id.trim().is_empty())
            || std::env::var(petalfall_core::MSA_CLIENT_ID_ENV)
                .is_ok_and(|id| !id.trim().is_empty());
        assert_eq!(before.microsoft_login_available, has_fallback);

        update_config_with(
            &facade,
            RawConfigPatch {
                client_id: Some(" my-azure-app ".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();

        let after = read_config(&facade).await;
        assert!(after.has_client_id);
        assert!(after.microsoft_login_available);

        update_config_with(
            &facade,
            RawConfigPatch {
                clear_client_id: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();

        let cleared = read_config(&facade).await;
        assert!(!cleared.has_client_id);
        // clearClientId 为 false 等于没给：单给它不动配置，和 clientId 一起给照常写入
        update_config_with(
            &facade,
            RawConfigPatch {
                clear_client_id: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(!read_config(&facade).await.has_client_id);
        update_config_with(
            &facade,
            RawConfigPatch {
                client_id: Some("another-app".into()),
                clear_client_id: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.has_client_id);
        update_config_with(
            &facade,
            RawConfigPatch {
                clear_client_id: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(cleared.microsoft_login_available, has_fallback);
        // 落盘的配置里也去掉了，重开启动器不会又冒出来
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap())
                .unwrap();
        assert!(raw["msa_client_id"].is_null(), "{raw}");
    }

    /// 出参能原样作入参回传：拿 get_config 的值写回去，配置不变。
    #[tokio::test]
    async fn dto_values_roundtrip_through_update_config() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let java = dir.path().join("jdk").join("bin").join("java.exe");
        std::fs::create_dir_all(java.parent().unwrap()).unwrap();
        std::fs::write(&java, b"stub").unwrap();

        update_config_with(
            &facade,
            RawConfigPatch {
                after_launch: Some("close".into()),
                check_updates: Some(false),
                default_java: Some(java.display().to_string()),
                memory: Some(MemoryInput {
                    max_mb: 6144,
                    min_mb: None,
                    auto: false,
                }),
                download_concurrency: Some(32),
                skipped_update_version: Some("0.2.0".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = read_config(&facade).await;
        assert_eq!(dto.after_launch, AfterLaunch::Close);
        assert!(!dto.check_updates);
        assert_eq!(dto.default_java, java.display().to_string());
        assert!(!dto.memory.auto);
        assert_eq!(dto.memory.max_mb, 6144);
        assert_eq!(dto.download_concurrency, 32);
        assert_eq!(dto.skipped_update_version.as_deref(), Some("0.2.0"));
        assert_eq!(
            dto.default_game_dir,
            dir.path().join(".minecraft").display().to_string()
        );

        let as_json = serde_json::to_value(&dto).unwrap();
        update_config_with(
            &facade,
            RawConfigPatch {
                after_launch: Some(as_json["after_launch"].as_str().unwrap().to_owned()),
                default_java: Some(as_json["default_java"].as_str().unwrap().to_owned()),
                download_source: Some(as_json["download_source"].as_str().unwrap().to_owned()),
                isolation_policy: Some(as_json["isolation_policy"].as_str().unwrap().to_owned()),
                memory: Some(serde_json::from_value(as_json["memory"].clone()).unwrap()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::to_value(read_config(&facade).await).unwrap(),
            as_json
        );

        // 落了盘：重新载入得到同样的配置。
        let reloaded = petalfall_core::ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert_eq!(reloaded.after_launch, AfterLaunch::Close);
        assert_eq!(reloaded.default_java.as_deref(), Some(java.as_path()));

        update_config_with(
            &facade,
            RawConfigPatch {
                default_java: Some(DEFAULT_JAVA_AUTO.into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(read_config(&facade).await.default_java, DEFAULT_JAVA_AUTO);
    }

    /// 独显偏好默认关；update_config 带 preferDedicatedGpu 后 get_config 回读为开，并落了盘。
    #[tokio::test]
    async fn prefer_dedicated_gpu_patch_reads_back_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(initial["prefer_dedicated_gpu"], false);
        assert_eq!(initial["extra_java_paths"], serde_json::json!([]));

        update_config_with(
            &facade,
            RawConfigPatch {
                prefer_dedicated_gpu: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.prefer_dedicated_gpu);
        let reloaded = petalfall_core::ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert!(reloaded.prefer_dedicated_gpu);

        // 不带这一项的补丁不动它。
        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.prefer_dedicated_gpu);

        update_config_with(
            &facade,
            RawConfigPatch {
                prefer_dedicated_gpu: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(!read_config(&facade).await.prefer_dedicated_gpu);
    }

    /// 跳过无障碍引导默认开；update_config 带 skipAccessibilityOnboarding 关掉后 get_config 回读为关，并落了盘。
    #[tokio::test]
    async fn skip_accessibility_onboarding_patch_reads_back_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(initial["skip_accessibility_onboarding"], true);

        update_config_with(
            &facade,
            RawConfigPatch {
                skip_accessibility_onboarding: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["skip_accessibility_onboarding"], false);
        let reloaded = petalfall_core::ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert!(!reloaded.skip_accessibility_onboarding);

        // 不带这一项的补丁不动它。
        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(!read_config(&facade).await.skip_accessibility_onboarding);

        update_config_with(
            &facade,
            RawConfigPatch {
                skip_accessibility_onboarding: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.skip_accessibility_onboarding);
    }

    /// 受限的 CurseForge 文件默认不自动下载；update_config 带 downloadRestrictedCurseforgeFiles 打开后 get_config
    /// 回读为开，并落了盘。同一补丁里别的参数非法时整体拒绝，这一项也不生效。
    #[tokio::test]
    async fn download_restricted_curseforge_files_patch_reads_back_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let path = dir.path().join("config.json");
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(initial["download_restricted_curseforge_files"], false);

        let err = update_config_with(
            &facade,
            RawConfigPatch {
                download_restricted_curseforge_files: Some(true),
                download_source: Some("fastest".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert!(
            !read_config(&facade)
                .await
                .download_restricted_curseforge_files
        );

        update_config_with(
            &facade,
            RawConfigPatch {
                download_restricted_curseforge_files: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["download_restricted_curseforge_files"], true);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["download_restricted_curseforge_files"], true);
        let reloaded = petalfall_core::ConfigStore::at(&path).load().await.unwrap();
        assert!(reloaded.download_restricted_curseforge_files);

        // 不带这一项的补丁不动它。
        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(
            read_config(&facade)
                .await
                .download_restricted_curseforge_files
        );

        update_config_with(
            &facade,
            RawConfigPatch {
                download_restricted_curseforge_files: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(
            !read_config(&facade)
                .await
                .download_restricted_curseforge_files
        );
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["download_restricted_curseforge_files"], false);
    }

    /// 自动识别下载文件夹中的 CurseForge 文件默认关；update_config 带 watchDownloadsForCurseforgeFiles 打开后
    /// get_config 回读为开、落了盘、重载后仍是开，再关回去同样落盘。它与自动下载受限文件是两个键，互不带动。
    #[tokio::test]
    async fn watch_downloads_for_curseforge_files_patch_reads_back_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let path = dir.path().join("config.json");
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(initial["watch_downloads_for_curseforge_files"], false);

        update_config_with(
            &facade,
            RawConfigPatch {
                watch_downloads_for_curseforge_files: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["watch_downloads_for_curseforge_files"], true);
        assert_eq!(dto["download_restricted_curseforge_files"], false);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["watch_downloads_for_curseforge_files"], true);
        let reloaded = petalfall_core::ConfigStore::at(&path).load().await.unwrap();
        assert!(reloaded.watch_downloads_for_curseforge_files);

        update_config_with(
            &facade,
            RawConfigPatch {
                watch_downloads_for_curseforge_files: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(
            !read_config(&facade)
                .await
                .watch_downloads_for_curseforge_files
        );
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["watch_downloads_for_curseforge_files"], false);
    }

    /// 游戏语言默认跟随系统语言；update_config 带 followSystemGameLanguage 关掉后 get_config 回读为关，并落了盘。
    /// 同一补丁里别的参数非法时整体拒绝，这一项也不生效；不带这一项的补丁不动它。
    #[tokio::test]
    async fn follow_system_game_language_patch_reads_back_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let path = dir.path().join("config.json");
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(initial["follow_system_game_language"], true);

        let err = update_config_with(
            &facade,
            RawConfigPatch {
                follow_system_game_language: Some(false),
                download_source: Some("fastest".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert!(read_config(&facade).await.follow_system_game_language);

        update_config_with(
            &facade,
            RawConfigPatch {
                follow_system_game_language: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["follow_system_game_language"], false);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["follow_system_game_language"], false);
        let reloaded = petalfall_core::ConfigStore::at(&path).load().await.unwrap();
        assert!(!reloaded.follow_system_game_language);

        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(!read_config(&facade).await.follow_system_game_language);

        update_config_with(
            &facade,
            RawConfigPatch {
                follow_system_game_language: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.follow_system_game_language);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["follow_system_game_language"], true);
    }

    fn proxy_patch(mode: Option<&str>, host: Option<&str>, port: Option<u32>) -> RawConfigPatch {
        RawConfigPatch {
            proxy_mode: mode.map(str::to_owned),
            proxy_host: host.map(str::to_owned),
            proxy_port: port,
            ..RawConfigPatch::default()
        }
    }

    /// 代理默认跟随系统；改成指定代理后读回、落盘，切回跟随系统时主机端口留着；指定代理缺主机或端口、档位与端口
    /// 非法、主机带了端口时整体拒绝，什么都不改。
    #[tokio::test]
    async fn proxy_patch_reads_back_validates_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let path = dir.path().join("config.json");
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["proxy_mode"], "system");
        assert_eq!(dto["proxy_host"], "");
        assert_eq!(dto["proxy_port"], serde_json::Value::Null);

        let incomplete = || Some(json!({ "reason": "proxy_incomplete" }));
        let bad_host = |host: &str| {
            Some(json!({ "field": "proxyHost", "reason": "bad_proxy_host", "host": host }))
        };
        let bad_port = |port: u32| {
            Some(json!({ "field": "proxyPort", "reason": "bad_proxy_port", "port": port }))
        };
        for (mode, host, port, detail) in [
            ("http", None, None, incomplete()),
            ("socks5", Some("127.0.0.1"), None, incomplete()),
            ("http", None, Some(7890), incomplete()),
            ("https", Some("127.0.0.1"), Some(7890), None),
            ("http", Some("127.0.0.1"), Some(0), bad_port(0)),
            ("http", Some("127.0.0.1"), Some(65536), bad_port(65536)),
            (
                "http",
                Some(" 127.0.0.1:7890 "),
                Some(7890),
                bad_host("127.0.0.1:7890"),
            ),
            (
                "http",
                Some("http://127.0.0.1"),
                Some(7890),
                bad_host("http://127.0.0.1"),
            ),
            (
                "http",
                Some("user@proxy"),
                Some(7890),
                bad_host("user@proxy"),
            ),
            ("http", Some("my proxy"), Some(7890), bad_host("my proxy")),
        ] {
            let err = update_config_with(&facade, proxy_patch(Some(mode), host, port))
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
            assert_eq!(err.detail, detail, "{mode} {host:?} {port:?}");
        }
        let unchanged = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(unchanged["proxy_mode"], "system");
        assert_eq!(unchanged["proxy_host"], "");
        assert!(!path.exists(), "被拒的补丁不落盘");

        update_config_with(
            &facade,
            proxy_patch(Some("socks5"), Some("  [::1]  "), Some(1080)),
        )
        .await
        .unwrap();
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["proxy_mode"], "socks5");
        assert_eq!(dto["proxy_host"], "::1");
        assert_eq!(dto["proxy_port"], 1080);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["proxy_mode"], "socks5");
        assert_eq!(raw["proxy_host"], "::1");
        assert_eq!(raw["proxy_port"], 1080);

        // 已经填全时可以只改其中一项。
        update_config_with(&facade, proxy_patch(None, None, Some(7891)))
            .await
            .unwrap();
        assert_eq!(read_config(&facade).await.proxy_port, Some(7891));

        update_config_with(&facade, proxy_patch(Some("system"), None, None))
            .await
            .unwrap();
        let dto = read_config(&facade).await;
        assert_eq!(dto.proxy_mode, ProxyMode::System);
        assert_eq!(dto.proxy_host, "::1");
        assert_eq!(dto.proxy_port, Some(7891));

        // 跟随系统时清掉主机可以；再要切回指定代理就得重新填主机。
        update_config_with(&facade, proxy_patch(None, Some(""), None))
            .await
            .unwrap();
        assert_eq!(read_config(&facade).await.proxy_host, "");
        let err = update_config_with(&facade, proxy_patch(Some("http"), None, None))
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        let reloaded = petalfall_core::ConfigStore::at(&path).load().await.unwrap();
        assert_eq!(reloaded.proxy_mode, ProxyMode::System);
        assert_eq!(reloaded.proxy_host, None);
        assert_eq!(reloaded.proxy_port, Some(7891));
    }

    /// 改成指定代理后，启动时建好的材质服务也经它下皮肤，不用重启。皮肤主机用保留的 .invalid 域名：没走代理连 DNS
    /// 都过不去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn texture_downloads_follow_a_proxy_change() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let proxy = MockServer::start().await;
        let mut skin = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 80, 120, 255]))
            .write_to(&mut skin, image::ImageFormat::Png)
            .unwrap();
        Mock::given(method("GET"))
            .and(path("/skin.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(skin.into_inner()))
            .mount(&proxy)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let textures = facade.snapshot().await.texture_service();

        let port = u32::from(proxy.address().port());
        update_config_and_textures(
            &facade,
            &textures,
            proxy_patch(Some("http"), Some("127.0.0.1"), Some(port)),
        )
        .await
        .unwrap();

        let skin = petalfall_core::SkinRef {
            url: "http://petalfall-skin-test.invalid/skin.png".into(),
            model: petalfall_core::SkinModel::Wide,
        };
        assert!(textures.skin_info(&skin).await.is_some());
        let seen = proxy.received_requests().await.unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].url.host_str(), Some("petalfall-skin-test.invalid"));
    }

    /// 老配置文件里没有 follow_system_game_language：读回按开着（加开关之前启动前就一直在补语言），改别的设置
    /// 落盘后键按开着写进文件。
    #[tokio::test]
    async fn old_config_without_the_key_follows_the_system_language() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, br#"{"download_concurrency": 12}"#).unwrap();
        let config = petalfall_core::ConfigStore::at(&path).load().await.unwrap();
        let petalfall = Petalfall::open(config, dir.path().to_path_buf(), path.clone()).unwrap();
        let facade = Facade::new(petalfall);

        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["follow_system_game_language"], true);

        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["follow_system_game_language"], true);
    }

    /// 老配置文件里没有这个键：读回按开着，改别的设置落盘后键按开着写进文件。
    #[tokio::test]
    async fn old_config_without_the_key_skips_onboarding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, br#"{"download_concurrency": 12}"#).unwrap();
        let config = petalfall_core::ConfigStore::at(&path).load().await.unwrap();
        let petalfall = Petalfall::open(config, dir.path().to_path_buf(), path.clone()).unwrap();
        let facade = Facade::new(petalfall);

        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["skip_accessibility_onboarding"], true);
        assert_eq!(dto["download_concurrency"], 12);

        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["skip_accessibility_onboarding"], true);
    }

    /// 新实例沿用默认设置默认开；update_config 带 newInstanceTemplate 关掉后 get_config 与 template_info
    /// 都回读为关，并落了盘；不带这一项的补丁不动它，再打开两处一起回到开。
    #[tokio::test]
    async fn new_instance_template_patch_reads_back_in_config_and_template_info() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let initial = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(initial["new_instance_template"], true);
        assert!(
            crate::commands::instances::template_info_with(&facade)
                .await
                .unwrap()
                .enabled
        );

        update_config_with(
            &facade,
            RawConfigPatch {
                new_instance_template: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = serde_json::to_value(read_config(&facade).await).unwrap();
        assert_eq!(dto["new_instance_template"], false);
        assert!(
            !crate::commands::instances::template_info_with(&facade)
                .await
                .unwrap()
                .enabled
        );
        let reloaded = petalfall_core::ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert!(!reloaded.new_instance_template);

        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(!read_config(&facade).await.new_instance_template);

        update_config_with(
            &facade,
            RawConfigPatch {
                new_instance_template: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.new_instance_template);
        assert!(
            crate::commands::instances::template_info_with(&facade)
                .await
                .unwrap()
                .enabled
        );
    }

    /// 任一字段非法整体拒绝：前面合法的字段也不生效，配置文件不写。
    #[tokio::test]
    async fn invalid_field_rejects_whole_patch_without_saving() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        for raw in [
            RawConfigPatch {
                check_updates: Some(false),
                default_java: Some("relative/java.exe".into()),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                default_java: Some(dir.path().join("missing.exe").display().to_string()),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                client_id: Some("   ".into()),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                client_id: Some("my-azure-app".into()),
                clear_client_id: Some(true),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                download_concurrency: Some(0),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                limit_download_speed: Some(true),
                download_speed_limit: Some(0),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                download_speed_limit: Some(1001 * 1024 * 1024),
                ..RawConfigPatch::default()
            },
            RawConfigPatch {
                check_updates: Some(false),
                language: Some("english".into()),
                ..RawConfigPatch::default()
            },
        ] {
            let err = update_config_with(&facade, raw).await.unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
        }
        assert!(read_config(&facade).await.check_updates);
        assert!(!dir.path().join("config.json").exists());
    }

    /// 限速的开关与上限可以分开改：只改上限不会把关着的限速打开，只开开关沿用存下的上限；改完立刻到门面的闸上。
    #[tokio::test]
    async fn speed_limit_toggle_and_value_change_separately() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let gate = facade.read().await.download_gate().clone();

        let dto = read_config(&facade).await;
        assert!(!dto.limit_download_speed);
        assert_eq!(dto.download_speed_limit, 4 * 1024 * 1024);

        update_config_with(
            &facade,
            RawConfigPatch {
                download_speed_limit: Some(512 * 1024),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = read_config(&facade).await;
        assert!(!dto.limit_download_speed, "只改上限不打开限速");
        assert_eq!(dto.download_speed_limit, 512 * 1024);
        assert_eq!(gate.limit(), None);

        update_config_with(
            &facade,
            RawConfigPatch {
                limit_download_speed: Some(true),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(read_config(&facade).await.limit_download_speed);
        assert_eq!(gate.limit(), std::num::NonZeroU64::new(512 * 1024));
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap())
                .unwrap();
        assert_eq!(raw["limit_download_speed"], true);
        assert_eq!(raw["download_speed_limit"], 512 * 1024);
    }

    /// 选默认 Java 时文件已经不在：说得出是哪个文件。
    #[tokio::test]
    async fn missing_default_java_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let java = dir.path().join("bin").join("java.exe");
        let java = java.display().to_string();
        let err = update_config_with(
            &facade_in(dir.path()),
            RawConfigPatch {
                default_java: Some(java.clone()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.message, format!("默认 Java 指向的文件不存在：{java}"));
        assert_eq!(
            err.detail,
            Some(json!({ "field": "defaultJava", "reason": "java_missing", "path": java }))
        );
    }

    /// 前端 `ipc/config.ts` 里同样写着这几个语言标签（类型与取值表）；两边各写一份，改了一边这里就失败。
    #[test]
    fn front_end_language_tags_match_serde_names() {
        let ts = include_str!("../../../src/ipc/config.ts");
        let quoted: Vec<String> = [UiLanguage::ZhCn, UiLanguage::EnUs, UiLanguage::ZhTw]
            .into_iter()
            .map(|language| serde_json::to_value(language).unwrap().to_string())
            .collect();
        let union = format!("export type UiLanguage = {};", quoted.join(" | "));
        assert!(ts.contains(&union), "ipc/config.ts 里应有：{union}");
        let table = format!(
            "export const UI_LANGUAGES: readonly UiLanguage[] = [{}];",
            quoted.join(", ")
        );
        assert!(ts.contains(&table), "ipc/config.ts 里应有：{table}");
    }

    /// 没选过语言：出参给的是按系统推出的语言，而不是空；改别的设置落盘也不会替用户定下语言。
    #[tokio::test]
    async fn unchosen_language_reads_as_the_effective_one_and_stays_unwritten() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let effective = facade.read().await.ui_language();
        assert_eq!(read_config(&facade).await.language, effective);

        update_config_with(
            &facade,
            RawConfigPatch {
                check_updates: Some(false),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap())
                .unwrap();
        assert_eq!(raw["check_updates"], false);
        assert!(!raw.as_object().unwrap().contains_key("language"));
        assert_eq!(read_config(&facade).await.language, effective);
    }

    /// 语言补丁：出参是语言标签，切换后落盘；非法值整体拒绝，已设的语言不动。
    #[tokio::test]
    async fn language_patch_switches_persists_and_rejects_unknown_tags() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());

        update_config_with(
            &facade,
            RawConfigPatch {
                language: Some("en-US".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        let dto = read_config(&facade).await;
        assert_eq!(dto.language, UiLanguage::EnUs);
        assert_eq!(serde_json::to_value(&dto).unwrap()["language"], "en-US");
        let reloaded = petalfall_core::ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert_eq!(reloaded.language, Some(UiLanguage::EnUs));
        assert_eq!(facade.read().await.ui_language(), UiLanguage::EnUs);

        let err = update_config_with(
            &facade,
            RawConfigPatch {
                language: Some("fr-FR".into()),
                after_launch: Some("keep".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert!(err.message.contains("fr-FR"), "{}", err.message);
        let after = read_config(&facade).await;
        assert_eq!(after.language, UiLanguage::EnUs);
        assert_eq!(after.after_launch, AfterLaunch::Minimize);

        update_config_with(
            &facade,
            RawConfigPatch {
                language: Some("zh-TW".into()),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(read_config(&facade).await.language, UiLanguage::ZhTw);
    }

    /// 存盘失败：命令报错，门面里的配置保持原值，下载源、并发这类后续命令马上要读的值不会悄悄生效。
    #[tokio::test]
    async fn failed_save_leaves_the_running_config_untouched() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("config.json")).unwrap();
        let facade = facade_in(dir.path());

        let err = update_config_with(
            &facade,
            RawConfigPatch {
                download_source: Some("mirror_first".into()),
                download_concurrency: Some(8),
                ..RawConfigPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::IO);
        let dto = read_config(&facade).await;
        assert_eq!(dto.download_source, DownloadSourcePolicy::Auto);
        assert_eq!(dto.download_concurrency, 64);

        let extra = dir.path().join("PCL2").join(".minecraft");
        let err = add_game_directory_with(&facade, "PCL2", &extra.display().to_string())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert_eq!(facade.snapshot().await.game_directories().await.len(), 1);
    }

    /// 时钟暂停：目录探测的阻塞任务做完之前时限不走，满载时任务排队不会被当成目录不可达。
    #[tokio::test(start_paused = true)]
    async fn set_game_directory_switches_and_rejects_bad_targets() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        std::fs::create_dir_all(dir.path().join(".minecraft")).unwrap();
        let target = dir.path().join("Games").join(".minecraft");
        std::fs::create_dir_all(&target).unwrap();

        set_game_directory_with(&facade, &target.display().to_string())
            .await
            .unwrap();
        let dto = read_config(&facade).await;
        assert_eq!(dto.game_dir, target.display().to_string());
        let listed = facade.snapshot().await.game_directories().await;
        assert_eq!(listed.len(), 2, "原默认目录收进其它文件夹");
        assert!(listed[0].is_current);

        let missing = dir.path().join("nowhere");
        let err = set_game_directory_with(&facade, &missing.display().to_string())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_GAME_DIRECTORY);
        assert_eq!(err.detail.unwrap()["problem"], "unavailable");

        let bang = dir.path().join("a!b");
        let err = set_game_directory_with(&facade, &bang.display().to_string())
            .await
            .unwrap_err();
        assert_eq!(err.detail.unwrap()["problem"], "contains_bang");
        assert_eq!(
            read_config(&facade).await.game_dir,
            target.display().to_string()
        );
    }

    /// 在游戏目录根下写数据格式记号，交回记号文件的路径。
    fn write_stamp(game_dir: &Path, contents: &str) -> PathBuf {
        let stamp = game_dir.join(".petalfall").join("data-format.json");
        std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
        std::fs::write(&stamp, contents).unwrap();
        stamp
    }

    /// 目标被更新的落樱用过、或记号读不懂：不换过去，配置文件一个字节不变，当前目录与目录列表照旧，目标里的记号
    /// 也不动；detail 的 path 是要换到的游戏目录。记号等于这一版的目录照常换过去，记号不被改写。
    #[tokio::test(start_paused = true)]
    async fn set_game_directory_refuses_a_target_whose_data_format_it_cannot_use() {
        use petalfall_core::data_format::DATA_FORMAT;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let home = dir.path().join("Home").join(".minecraft");
        std::fs::create_dir_all(&home).unwrap();
        set_game_directory_with(&facade, &home.display().to_string())
            .await
            .unwrap();
        let config_path = dir.path().join("config.json");
        let saved = std::fs::read(&config_path).unwrap();
        let listed = facade.snapshot().await.game_directories().await;

        let newer = dir.path().join("Newer").join(".minecraft");
        let newer_stamp = write_stamp(
            &newer,
            &format!(
                r#"{{"data_format":{},"written_by":"1.1.0-dev.57"}}"#,
                DATA_FORMAT + 1
            ),
        );
        let broken = dir.path().join("Broken").join(".minecraft");
        let broken_stamp = write_stamp(&broken, r#"{"written_by":"1.0.0"}"#);

        for (target, stamp, expected_code, detail) in [
            (
                &newer,
                &newer_stamp,
                code::GAME_DIR_DATA_TOO_NEW,
                serde_json::json!({
                    "path": newer.display().to_string(),
                    "found": DATA_FORMAT + 1,
                    "supported": DATA_FORMAT,
                    "written_by": "1.1.0-dev.57",
                    "written_by_channel": "dev",
                }),
            ),
            (
                &broken,
                &broken_stamp,
                code::DATA_FORMAT_UNREADABLE,
                serde_json::json!({
                    "path": broken.display().to_string(),
                    "reason": { "kind": "no_number" },
                }),
            ),
        ] {
            let stamp_before = std::fs::read(stamp).unwrap();

            let err = set_game_directory_with(&facade, &target.display().to_string())
                .await
                .unwrap_err();

            assert_eq!(err.code, expected_code, "{}", target.display());
            assert_eq!(err.detail, Some(detail), "{}", target.display());
            assert_eq!(std::fs::read(&config_path).unwrap(), saved);
            assert_eq!(
                read_config(&facade).await.game_dir,
                home.display().to_string()
            );
            assert_eq!(facade.snapshot().await.game_directories().await, listed);
            assert_eq!(std::fs::read(stamp).unwrap(), stamp_before);
        }

        let same = dir.path().join("Same").join(".minecraft");
        let same_contents = format!(r#"{{"data_format":{DATA_FORMAT}}}"#);
        let same_stamp = write_stamp(&same, &same_contents);
        set_game_directory_with(&facade, &same.display().to_string())
            .await
            .unwrap();
        assert_eq!(
            read_config(&facade).await.game_dir,
            same.display().to_string()
        );
        assert_eq!(std::fs::read_to_string(same_stamp).unwrap(), same_contents);
    }

    /// 版本数过 IPC 时 0 和 null 要分得开：null 是「不知道」，字段也得在，前端按 `number | null` 读。
    #[tokio::test(start_paused = true)]
    async fn game_directory_dto_tells_unknown_version_count_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let current = dir.path().join(".minecraft").join("versions");
        std::fs::create_dir_all(current.join("1.21.1")).unwrap();
        std::fs::create_dir_all(current.join("生存")).unwrap();
        let empty = dir.path().join("PCL").join(".minecraft");
        std::fs::create_dir_all(&empty).unwrap();
        let unplugged = dir.path().join("unplugged").join(".minecraft");
        add_game_directory_with(&facade, "PCL", &empty.display().to_string())
            .await
            .unwrap();
        add_game_directory_with(&facade, "外置盘", &unplugged.display().to_string())
            .await
            .unwrap();

        let listed: Vec<serde_json::Value> = facade
            .snapshot()
            .await
            .game_directories()
            .await
            .into_iter()
            .map(|entry| serde_json::to_value(game_directory_dto(entry)).unwrap())
            .collect();

        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0]["version_count"], 2);
        assert_eq!(listed[1]["version_count"], 0);
        assert_eq!(listed[2]["available"], false);
        assert_eq!(
            listed[2].get("version_count"),
            Some(&serde_json::Value::Null)
        );
    }

    #[test]
    fn named_directory_requires_name_and_valid_path() {
        let path = std::env::temp_dir()
            .join(".minecraft")
            .display()
            .to_string();
        let parsed = parse_named_directory(NamedDirectoryDto {
            name: " PCL2 ".into(),
            path: path.clone(),
        })
        .unwrap();
        assert_eq!(parsed.name, "PCL2");
        assert_eq!(
            parse_named_directory(NamedDirectoryDto {
                name: " ".into(),
                path,
            })
            .unwrap_err()
            .code,
            code::INVALID_ARGUMENT
        );
        assert_eq!(
            parse_named_directory(NamedDirectoryDto {
                name: "x".into(),
                path: "relative".into(),
            })
            .unwrap_err()
            .code,
            code::INVALID_GAME_DIRECTORY
        );
    }
}
