//! 实例设置、启动命令、卡面图片、资源列表与文件夹定位。

use tauri::Manager;

use super::*;
use crate::commands::modpack::downloads_dir_from;

/// 实例设置。读写同一形状；写入时不认识的字段直接报错。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceSettingsDto {
    pub description: Option<String>,
    /// 封面方块 id（小写字母、数字、下划线）；null 时界面按默认规则推导。
    pub cover: Option<String>,
    /// 封面方块用的玩家图片文件名（block-<16 位十六进制>.png）；由导入命令写下。
    pub cover_image: Option<String>,
    /// 卡面背景：follow / art / texture / image。
    pub background: CoverBackground,
    /// 卡面背景图片文件名（background-<16 位十六进制>.png 或 .jpg）；由导入命令写下。
    pub background_image: Option<String>,
    /// follow_global / enabled / disabled。
    pub isolation: IsolationOverride,
    /// 最大内存 MB；null 跟随全局。
    pub memory_mb: Option<u32>,
    /// "auto" 或 java 可执行文件的绝对路径。
    pub java: JavaSelection,
    pub jvm_args: String,
    pub resolution: Resolution,
    pub fullscreen: bool,
    /// 窗口尺寸与全屏是否跟随全局；null 为没有标记的旧设置，未全屏且 1280×720 时按跟随。
    pub window_follows_global: Option<bool>,
}

impl From<VersionSettings> for InstanceSettingsDto {
    fn from(s: VersionSettings) -> Self {
        Self {
            description: s.description,
            cover: s.cover,
            cover_image: s.cover_image,
            background: s.background,
            background_image: s.background_image,
            isolation: s.isolation,
            memory_mb: s.memory_mb,
            java: s.java,
            jvm_args: s.jvm_args,
            resolution: s.resolution,
            fullscreen: s.fullscreen,
            window_follows_global: s.window_follows_global,
        }
    }
}

impl From<InstanceSettingsDto> for VersionSettings {
    fn from(s: InstanceSettingsDto) -> Self {
        Self {
            description: s.description,
            cover: s.cover,
            cover_image: s.cover_image,
            // 色调不在前端能写的形状里：写设置时按盘上记的随方块图片沿用或清掉，见 Petalfall::set_instance_settings
            cover_image_hue: None,
            background: s.background,
            background_image: s.background_image,
            isolation: s.isolation,
            memory_mb: s.memory_mb,
            java: s.java,
            jvm_args: s.jvm_args,
            resolution: s.resolution,
            fullscreen: s.fullscreen,
            window_follows_global: s.window_follows_global,
        }
    }
}

/// 实例的启动前后命令与环境变量。读写同一形状；写入时不认识的字段直接报错。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchHooksDto {
    /// 启动前执行的命令；null 为不执行。
    pub pre_launch: Option<String>,
    /// 等启动前命令执行完再启动；它以非 0 退出时中止这次启动。
    pub wait_pre_launch: bool,
    /// 游戏退出后执行的命令；null 为不执行。
    pub post_exit: Option<String>,
    /// 传给游戏进程的环境变量，按填写的顺序。
    pub env: Vec<EnvVarDto>,
}

/// 一个环境变量。
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvVarDto {
    pub name: String,
    pub value: String,
}

/// 值常是令牌，调试输出只写名字。
impl std::fmt::Debug for EnvVarDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvVarDto")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl From<LaunchHooks> for LaunchHooksDto {
    fn from(hooks: LaunchHooks) -> Self {
        Self {
            pre_launch: hooks.pre_launch,
            wait_pre_launch: hooks.wait_pre_launch,
            post_exit: hooks.post_exit,
            env: hooks
                .env
                .into_iter()
                .map(|var| EnvVarDto {
                    name: var.name,
                    value: var.value,
                })
                .collect(),
        }
    }
}

impl From<LaunchHooksDto> for LaunchHooks {
    fn from(dto: LaunchHooksDto) -> Self {
        Self {
            pre_launch: dto.pre_launch,
            wait_pre_launch: dto.wait_pre_launch,
            post_exit: dto.post_exit,
            env: dto
                .env
                .into_iter()
                .map(|var| EnvVar {
                    name: var.name,
                    value: var.value,
                })
                .collect(),
        }
    }
}

/// 一个存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorldDto {
    /// 存档文件夹名。
    pub dir_name: String,
    /// ok：level.dat 读出来了；missing：没有 level.dat；unreadable：读不出来，原因见 level_error。
    pub level_status: &'static str,
    pub level_error: Option<String>,
    /// 存档名（level.dat 的 LevelName）；读不出来时为 null，界面用文件夹名。
    pub name: Option<String>,
    /// survival / creative / adventure / spectator / hardcore。
    pub mode: Option<&'static str>,
    /// 最后游玩时刻（Unix 毫秒，来自 level.dat）。
    pub last_played: Option<i64>,
    /// 最后写下这个存档的游戏版本（level.dat 的 Version.Name，例如 1.21.4）；1.9 之前的存档与读不出来时为 null。
    pub game_version: Option<String>,
    pub size_bytes: u64,
    /// 文件夹修改时刻（Unix 毫秒）。
    pub modified_at: Option<u64>,
}

/// 一个资源包或光影包文件（或文件夹）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackDto {
    pub file_name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResourcePackDto {
    #[serde(flatten)]
    pub pack: PackDto,
    /// 在游戏里启用时的加载顺序（从 1 起）；未启用为 null。
    pub load_order: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShaderPackDto {
    #[serde(flatten)]
    pub pack: PackDto,
    /// 是否为当前选用的光影。
    pub active: bool,
}

/// 实例的资源包、光影包与存档。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceContentDto {
    pub resource_packs: Vec<ResourcePackDto>,
    pub shader_packs: Vec<ShaderPackDto>,
    pub worlds: Vec<WorldDto>,
}

pub(crate) fn world_dto(world: WorldEntry) -> WorldDto {
    let (level_status, level_error, level) = match world.level {
        LevelInfo::Read(level) => ("ok", None, level),
        LevelInfo::Missing => ("missing", None, LevelSummary::default()),
        LevelInfo::Unreadable(error) => ("unreadable", Some(error), LevelSummary::default()),
    };
    WorldDto {
        dir_name: world.dir_name,
        level_status,
        level_error,
        name: level.name,
        mode: level.mode.map(|m| m.as_str()),
        last_played: level.last_played,
        game_version: level.game_version,
        size_bytes: world.size_bytes,
        modified_at: world.modified_at,
    }
}

pub(crate) fn pack_dto(pack: PackEntry) -> PackDto {
    PackDto {
        file_name: pack.file_name,
        is_dir: pack.is_dir,
        size_bytes: pack.size_bytes,
        modified_at: pack.modified_at,
    }
}

pub(super) fn content_dto(content: InstanceContent) -> InstanceContentDto {
    InstanceContentDto {
        resource_packs: content
            .resource_packs
            .into_iter()
            .map(|p| ResourcePackDto {
                pack: pack_dto(p.pack),
                load_order: p.load_order,
            })
            .collect(),
        shader_packs: content
            .shader_packs
            .into_iter()
            .map(|p| ShaderPackDto {
                pack: pack_dto(p.pack),
                active: p.active,
            })
            .collect(),
        worlds: content.worlds.into_iter().map(world_dto).collect(),
    }
}

/// 读取实例设置；没有自定义过时为默认值。
#[tauri::command]
pub async fn get_instance_settings(
    id: String,
    facade: State<'_, Facade>,
) -> Result<InstanceSettingsDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .instance_settings(&id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 整份写入实例设置并返回写下的内容。字段缺失、多出或取值不合法报 `invalid_argument`
/// （detail.field 指出是哪一项），文件不变。改名、删除、新建、补全进行中报 `instance_busy`：
/// 设置文件在实例目录里，并发写会按旧路径把目录重新建出来。游戏运行中可以写，下次启动生效。
#[tauri::command]
pub async fn set_instance_settings(
    id: String,
    settings: Value,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstanceSettingsDto, CommandError> {
    set_instance_settings_with(&facade, &locks, &id, settings).await
}

pub(crate) async fn set_instance_settings_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    settings: Value,
) -> Result<InstanceSettingsDto, CommandError> {
    // 参数按 Value 收下再自己解析：交给 Tauri 反序列化的话，失败时前端拿到的是一句纯字符串，
    // 没有 code 可分支。
    let dto: InstanceSettingsDto = serde_json::from_value(settings).map_err(|err| {
        invalid_field("settings", "malformed", format!("实例设置格式无效：{err}"))
    })?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let settings = VersionSettings::from(dto);
    petalfall
        .set_instance_settings(id, &settings)
        .await
        .map_err(instance_error)?;
    Ok(settings.into())
}

/// 读取实例的启动前后命令与环境变量；没设过时为默认值（两条命令为 null、等启动前命令执行完、没有变量）。
#[tauri::command]
pub async fn get_launch_hooks(
    id: String,
    facade: State<'_, Facade>,
) -> Result<LaunchHooksDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .launch_hooks(&id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 整份写入实例的启动前后命令与环境变量并返回写下的内容。字段缺失或多出报 `invalid_argument`（detail.field
/// 为 hooks）；取值不合法报 `invalid_argument`，detail.field 为 pre_launch、post_exit 或 env，detail.reason 是原文；
/// 文件不变。占用与写实例设置相同。游戏运行中可以写，退出后命令按游戏退出那一刻的文件执行。
#[tauri::command]
pub async fn set_launch_hooks(
    id: String,
    hooks: Value,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<LaunchHooksDto, CommandError> {
    let dto: LaunchHooksDto = serde_json::from_value(hooks).map_err(|err| {
        invalid_field("hooks", "malformed", format!("启动前后命令格式无效：{err}"))
    })?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(&id, InstanceActivity::Modifying)?;
    let hooks = LaunchHooks::from(dto);
    petalfall
        .set_launch_hooks(&id, &hooks)
        .await
        .map_err(instance_error)?;
    Ok(hooks.into())
}

/// 把本机一张图片导入成卡面背景（slot 为 background，同时把 background 设为 image）或封面方块（block），
/// 返回写下的设置；被换下的旧图随之删掉。slot 不认识、path 不是绝对路径，或图片读不了、超过 20 MB、
/// 不是 PNG/JPEG/WebP、解不开（含边长超过 8192）时报 `invalid_argument`，detail.field 指出是哪一项，
/// detail.reason 为原因码；设置不变。与写设置同一把占用：改名、删除、新建、补全进行中报 `instance_busy`。
#[tauri::command]
pub async fn import_cover_image(
    id: String,
    slot: String,
    path: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstanceSettingsDto, CommandError> {
    import_cover_image_with(&facade, &locks, &id, &slot, &path).await
}

pub(crate) async fn import_cover_image_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    slot: &str,
    path: &str,
) -> Result<InstanceSettingsDto, CommandError> {
    let slot: CoverImageSlot = serde_json::from_value(json!(slot))
        .map_err(|_| invalid_field("slot", "unknown", format!("无法识别的卡面图片位置：{slot}")))?;
    let source = Path::new(path);
    // 路径来自系统选择文件对话框；相对路径会按启动器进程的当前目录解析，读到的不是玩家选的那张。
    if !source.is_absolute() {
        return Err(invalid_field(
            "path",
            "not_absolute",
            format!("图片路径须是绝对路径：{path}"),
        ));
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall
        .import_cover_image(id, slot, source)
        .await
        .map_err(instance_error)?
        .into())
}

/// 实例的资源包、光影包与存档（从实例运行时的工作目录读）。
#[tauri::command]
pub async fn list_instance_content(
    id: String,
    facade: State<'_, Facade>,
) -> Result<InstanceContentDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(content_dto(
        petalfall
            .instance_content(&id)
            .await
            .map_err(instance_error)?,
    ))
}

// ---------------------------------------------------------------- 打开文件夹

/// 用系统文件管理器打开一个文件夹。`target`：
/// - `game_dir`：游戏目录（不需要 `id`）；
/// - `data_dir`：启动器数据目录（配置、凭据、任务表所在，不需要 `id`）；
/// - `launcher_logs`：启动器自己的日志目录 `<数据目录>/logs`（不需要 `id`）；
/// - `downloads_dir`：系统的下载文件夹（不需要 `id`），找不到时报 `io`；
/// - `instance`：实例目录 `versions/<id>`；
/// - `mods` / `saves` / `resourcepacks` / `shaderpacks` / `logs` / `screenshots`：实例工作目录下的子目录，
///   不存在时先建出来；建目录期间占住实例，改名、删除进行中报 `instance_busy`，免得按旧路径建出空目录；
/// - `world`：工作目录下 `saves/<world>`，必须已存在；
/// - `world_datapacks`：这个存档的 `datapacks` 文件夹，存档必须已存在，文件夹不存在时与工作子目录一样占住实例建出来。
///
/// 路径一律在这里按实例 id 解析，前端不传路径。
#[tauri::command]
pub async fn open_folder(
    app: AppHandle,
    target: String,
    id: Option<String>,
    world: Option<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    let path = open_folder_path(
        &facade,
        &locks,
        app.path().download_dir(),
        &target,
        id.as_deref(),
        world.as_deref(),
    )
    .await?;
    let text = path.to_str().ok_or_else(|| {
        CommandError::new(code::OPEN_FAILED, "文件夹路径含无法表示的字符")
            .with_detail(json!({ "path": path.display().to_string() }))
    })?;
    tracing::info!(path = text, "打开文件夹");
    app.opener().open_path(text, None::<&str>).map_err(|err| {
        tracing::warn!(path = text, error = %err, "打开文件夹失败");
        CommandError::new(code::OPEN_FAILED, format!("打开文件夹失败：{err}"))
            .with_detail(json!({ "path": text }))
    })
}

/// 这次运行里导出存档、导出整合包、导出诊断包写成的文件（managed state）。「打开所在文件夹」只放行这些与存档备份区里的路径。
/// 只在进程内有意义：重启后导出完成的通知已经不在，没有入口再要求定位它们。
#[derive(Default)]
pub struct ExportedFiles(Mutex<HashSet<PathBuf>>);

impl ExportedFiles {
    pub fn record(&self, path: &Path) {
        self.0
            .lock()
            .expect("导出记录的锁已中毒")
            .insert(path.to_path_buf());
    }

    fn contains(&self, path: &Path) -> bool {
        self.0.lock().expect("导出记录的锁已中毒").contains(path)
    }
}

/// 在系统文件管理器里定位并选中一个启动器自己产出的文件或文件夹：当前游戏目录存档备份区里的路径（备份列表给的
/// 目录、改名后没挪过来的旧备份目录），或这次运行里导出存档、导出整合包、导出诊断包写成的文件。别的路径报 `invalid_argument`
/// （detail.reason 为 `relative` 或 `not_launcher_output`），系统打不开报 `open_failed`。
///
/// opener 插件的 reveal_item_in_dir 不受路径范围约束，授予前端的话，页面里注入的脚本就能让资源管理器定位到任意
/// 路径；所以前端不拿那条权限，改由这里按白名单放行。
#[tauri::command]
pub async fn reveal_in_folder(
    app: AppHandle,
    path: String,
    facade: State<'_, Facade>,
    exports: State<'_, ExportedFiles>,
) -> Result<(), CommandError> {
    let backups_root = facade.snapshot().await.world_backups_root();
    let target = reveal_target(&path, &backups_root, &exports)?;
    tracing::info!(path = %target.display(), "在文件管理器里定位");
    app.opener().reveal_item_in_dir(&target).map_err(|err| {
        tracing::warn!(path = %target.display(), error = %err, "在文件管理器里定位失败");
        CommandError::new(code::OPEN_FAILED, format!("打开所在文件夹失败：{err}"))
            .with_detail(json!({ "path": path }))
    })
}

/// 定位目标是否是启动器自己产出的路径。导出写成的文件按记下的原样比；备份区里的按真实路径比，挡住 `..` 与
/// 链接绕出备份区。路径或备份区不在时它不可能在备份区里。
pub(crate) fn reveal_target(
    path: &str,
    backups_root: &Path,
    exports: &ExportedFiles,
) -> Result<PathBuf, CommandError> {
    let target = PathBuf::from(path);
    if !target.is_absolute() {
        return Err(invalid_field(
            "path",
            "relative",
            format!("要定位的路径必须是绝对路径：{path}"),
        ));
    }
    if exports.contains(&target) {
        return Ok(target);
    }
    let not_ours = || {
        invalid_field(
            "path",
            "not_launcher_output",
            format!(
                "只能定位{}生成的文件：{path}",
                petalfall_base::brand::APP_NAME
            ),
        )
    };
    let (Some(real), Some(root)) = (
        existing_real_path(&target)?,
        existing_real_path(backups_root)?,
    ) else {
        return Err(not_ours());
    };
    if real.starts_with(&root) {
        Ok(target)
    } else {
        Err(not_ours())
    }
}

/// 真实路径；路径不在为 None，别的读取错误照实上报。
pub(super) fn existing_real_path(path: &Path) -> Result<Option<PathBuf>, CommandError> {
    match std::fs::canonicalize(path) {
        Ok(real) => Ok(Some(real)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(CommandError::from(petalfall_core::BaseError::Io {
            path: path.to_path_buf(),
            source,
        })),
    }
}

/// 工作目录下可直接打开的子目录。
pub(super) const WORKING_SUBDIRS: [&str; 6] = [
    "mods",
    "saves",
    "resourcepacks",
    "shaderpacks",
    "logs",
    "screenshots",
];

/// 系统的下载文件夹只有 Tauri 的路径接口给得出，其余目标都由 [`folder_path`] 从门面解析。
/// `downloads` 是 `app.path().download_dir()` 的原始结果，测试直接传；取不到只影响 `downloads_dir`。
pub(crate) async fn open_folder_path(
    facade: &Facade,
    locks: &InstanceLocks,
    downloads: tauri::Result<PathBuf>,
    target: &str,
    id: Option<&str>,
    world: Option<&str>,
) -> Result<PathBuf, CommandError> {
    if target == "downloads_dir" {
        return downloads_dir_from(downloads);
    }
    folder_path(facade, locks, target, id, world).await
}

pub(crate) async fn folder_path(
    facade: &Facade,
    locks: &InstanceLocks,
    target: &str,
    id: Option<&str>,
    world: Option<&str>,
) -> Result<PathBuf, CommandError> {
    let petalfall = facade.snapshot().await;
    let require_id =
        || id.ok_or_else(|| invalid_field("id", "missing", format!("打开 {target} 需要实例 id")));
    match target {
        "game_dir" => {
            let dir = petalfall.game_dir().to_path_buf();
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "data_dir" => {
            let dir = petalfall.data_dir().to_path_buf();
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "launcher_logs" => {
            let dir = petalfall.data_dir().join(crate::logging::LOGS_DIR);
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "instance" => Ok(petalfall
            .existing_instance_dir(require_id()?)
            .await
            .map_err(instance_error)?),
        "session_logs" => {
            let id = require_id()?;
            // 缺了要建出来：和工作子目录一样先占住实例，不然可能建进正在改名或删除的目录，留下一个空壳
            let _guard = locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?;
            let dir = petalfall
                .session_logs_dir(id)
                .await
                .map_err(instance_error)?;
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        "world" => world_folder(&petalfall, require_id()?, world).await,
        "world_datapacks" => {
            let id = require_id()?;
            // 缺了要建出来：和工作子目录一样先占住实例
            let _guard = locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?;
            let dir = world_folder(&petalfall, id, world).await?.join("datapacks");
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        sub if WORKING_SUBDIRS.contains(&sub) => {
            let id = require_id()?;
            let _guard = locks
                .in_dir(petalfall.game_dir())
                .acquire(id, InstanceActivity::Modifying)?;
            let resolved = petalfall
                .resolve_working_dir(id)
                .await
                .map_err(instance_error)?;
            let dir = resolved.working_dir.join(sub);
            ensure_dir(&dir).await?;
            Ok(dir)
        }
        other => Err(invalid_field(
            "target",
            "unknown",
            format!("无法识别的文件夹类型 {other}"),
        )),
    }
}

/// 实例 `id` 里存档文件夹 `world` 的位置；没给、不合法或存档不在时报 `invalid_argument`，detail.field 为 world。
pub(super) async fn world_folder(
    petalfall: &Petalfall,
    id: &str,
    world: Option<&str>,
) -> Result<PathBuf, CommandError> {
    let world =
        world.ok_or_else(|| invalid_field("world", "missing", "打开存档需要存档文件夹名"))?;
    if !is_safe_instance_id(world) {
        return Err(invalid_field(
            "world",
            "unsafe",
            format!("存档文件夹名不合法：{world:?}"),
        ));
    }
    let resolved = petalfall
        .resolve_working_dir(id)
        .await
        .map_err(instance_error)?;
    let dir = resolved.working_dir.join("saves").join(world);
    if !dir.is_dir() {
        let mut err = invalid_field("world", "world_missing", format!("存档 {world} 不存在"));
        merge_detail(&mut err, json!({ "world": world }));
        return Err(err);
    }
    Ok(dir)
}

pub(super) async fn ensure_dir(dir: &Path) -> Result<(), CommandError> {
    tokio::fs::create_dir_all(dir).await.map_err(|source| {
        CommandError::from(petalfall_core::BaseError::Io {
            path: dir.to_path_buf(),
            source,
        })
    })
}
