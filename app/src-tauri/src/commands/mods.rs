//! 实例内的 Mod：列表、依赖体检、启停（含批量）、添加本地 jar、移除、更新检查设置、更新检查、更新日志与更新；
//! 下载页的版本列表、落位矩阵与安装计划；缺前置的补装计划。
//!
//! 改动 mods 目录的命令（启停、移除、更新）在后端再守一道「游戏运行中不许改」：门面在动第一个文件前
//! 探测占用，命中时这里报 [`MOD_FILE_BUSY`]，前端据此提示先关游戏，而不是把它当成普通 IO 故障。
//!
//! 这些命令还以「改动 Mod 与资源」占住实例（更新全程持有，启停、移除与更新检查设置只占一瞬）：它们按
//! 实例名算好路径再写文件、卷宗与历史，同时被改名或删除的话会按旧路径把实例目录重新建出来。

use std::collections::HashSet;
use std::path::PathBuf;

use petalfall_core::deps::DependencyRepairPlan;
use petalfall_core::mod_health::ModDependencyReport;
use petalfall_core::modversions::ModVersionList;
use petalfall_core::{
    is_mod_file_busy, BaseError, BodyFormat, CoreError, Disposer, EventSink, InstallPlan,
    InstalledSource, InstanceMatch, InstanceMod, ModInstallOutcome, ModLoader, ModUpdates,
    ModVersionInfo, Petalfall, Platform, RecycleBin, SkipNote, StarterGroup, StarterMissingReason,
    StarterMods, UpdateHold,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, State};

use crate::commands::discover::parse_resource_type;
use crate::commands::error::code::MOD_FILE_BUSY;
use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 一次 Mod 更新的结果 DTO。
#[derive(Debug, Serialize)]
pub struct ModUpdateOutcomeDto {
    pub file_name: String,
    pub path: String,
    pub platform: Platform,
    /// 新版本要的必需前置里没有照办的；更新不走确认计划，只有这里说得上。
    pub skipped: Vec<SkipNote>,
}

impl From<ModInstallOutcome> for ModUpdateOutcomeDto {
    fn from(outcome: ModInstallOutcome) -> Self {
        Self {
            file_name: outcome.file_name,
            path: outcome.path.display().to_string(),
            platform: outcome.platform,
            skipped: outcome.skipped,
        }
    }
}

/// 列出指定实例已装 Mod（含禁用态、jar 元数据，以及卷宗 join 出的来源与图标）。
#[tauri::command]
pub async fn list_mods(
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<Vec<InstanceMod>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.list_mods(&version_id).await?)
}

/// 实例的依赖体检（只读本地：重扫 mods 目录、读卷宗）；与 `list_mods` 一样不占实例。
#[tauri::command]
pub async fn mod_dependency_report(
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<ModDependencyReport, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.mod_dependency_report(&version_id).await?)
}

/// 启用/禁用指定实例里的某个 Mod，返回切换后的磁盘路径。
#[tauri::command]
pub async fn set_mod_enabled(
    version_id: String,
    file_name: String,
    enabled: bool,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<String, CommandError> {
    set_mod_enabled_with(&facade, &locks, &version_id, &file_name, enabled).await
}

pub(crate) async fn set_mod_enabled_with(
    facade: &Facade,
    locks: &InstanceLocks,
    version_id: &str,
    file_name: &str,
    enabled: bool,
) -> Result<String, CommandError> {
    require_non_empty("file_name", file_name)?;
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    let path = petalfall
        .set_mod_enabled(version_id, file_name, enabled)
        .await
        .map_err(mods_error)?;
    Ok(path.display().to_string())
}

/// 批量启停里一个文件的结果；失败项带上与命令错误同形状的 `error`。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ModToggleResultDto {
    Ok {
        file_name: String,
        path: String,
    },
    Error {
        file_name: String,
        error: CommandError,
    },
}

/// 批量启用/禁用指定实例里的一组 Mod，逐个给出结果（顺序同入参）。单个文件失败不影响其余；整次调用
/// 只在参数不合法、实例被占或实例本身解析不了时失败。
#[tauri::command]
pub async fn set_mods_enabled(
    version_id: String,
    file_names: Vec<String>,
    enabled: bool,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<Vec<ModToggleResultDto>, CommandError> {
    set_mods_enabled_with(&facade, &locks, &version_id, &file_names, enabled).await
}

pub(crate) async fn set_mods_enabled_with(
    facade: &Facade,
    locks: &InstanceLocks,
    version_id: &str,
    file_names: &[String],
    enabled: bool,
) -> Result<Vec<ModToggleResultDto>, CommandError> {
    validate_file_names(file_names)?;
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    let outcomes = petalfall
        .set_mods_enabled(version_id, file_names, enabled)
        .await
        .map_err(mods_error)?;
    Ok(outcomes
        .into_iter()
        .map(|outcome| match outcome.result {
            Ok(path) => ModToggleResultDto::Ok {
                file_name: outcome.file_name,
                path: path.display().to_string(),
            },
            Err(err) => ModToggleResultDto::Error {
                file_name: outcome.file_name,
                error: mods_error(err),
            },
        })
        .collect())
}

/// 批量入参：非空、没有空名、没有重复。重复项第二次切换会撞上第一次的结果，报出来的是一条莫名其妙的
/// 冲突，不如在入口说清楚。
fn validate_file_names(file_names: &[String]) -> Result<(), CommandError> {
    if file_names.is_empty() {
        return Err(CommandError::invalid_argument("file_names 不能为空"));
    }
    if file_names.iter().any(|name| name.trim().is_empty()) {
        return Err(CommandError::invalid_argument("file_names 中有空文件名"));
    }
    let mut seen: HashSet<&str> = HashSet::with_capacity(file_names.len());
    for name in file_names {
        if !seen.insert(name.as_str()) {
            return Err(CommandError::invalid_argument(format!(
                "file_names 中有重复的 {name}"
            )));
        }
    }
    Ok(())
}

/// 添加本地 jar 时一个文件的结果；失败项带上与命令错误同形状的 `error`。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LocalModResultDto {
    Ok { source: String, file_name: String },
    Error { source: String, error: CommandError },
}

/// 把玩家拖进来的本地 jar 复制进实例的 mods 目录，逐个给出结果（顺序同入参）。单个文件被拒
/// （`local_mod_refused`，message 可以直接给玩家看）不影响其余；整次调用只在参数不合法、实例被占或实例
/// 本身解析不了时失败。
#[tauri::command]
pub async fn add_local_mods(
    version_id: String,
    paths: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<Vec<LocalModResultDto>, CommandError> {
    add_local_mods_with(&facade, &locks, &version_id, &paths).await
}

pub(crate) async fn add_local_mods_with(
    facade: &Facade,
    locks: &InstanceLocks,
    version_id: &str,
    paths: &[String],
) -> Result<Vec<LocalModResultDto>, CommandError> {
    if paths.is_empty() {
        return Err(CommandError::invalid_argument("paths 不能为空"));
    }
    if paths.iter().any(|path| path.trim().is_empty()) {
        return Err(CommandError::invalid_argument("paths 中有空路径"));
    }
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    let sources: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    let outcomes = petalfall
        .add_local_mods(version_id, &sources)
        .await
        .map_err(mods_error)?;
    Ok(outcomes
        .into_iter()
        .map(|outcome| {
            let source = outcome.source.display().to_string();
            match outcome.result {
                Ok(file_name) => LocalModResultDto::Ok { source, file_name },
                Err(err) => LocalModResultDto::Error {
                    source,
                    error: mods_error(err),
                },
            }
        })
        .collect())
}

/// 设置某个 Mod 的更新检查：`hold` 为 `{ kind: "ignored" }` 或 `{ kind: "pinned", version_id }`，
/// `null` 表示恢复检查更新。形状与 `list_mods` 出参里的 `update_hold` 相同，前端可原样回传。
#[tauri::command]
pub async fn set_mod_update_hold(
    version_id: String,
    file_name: String,
    hold: Option<Value>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    require_non_empty("file_name", &file_name)?;
    let hold = parse_update_hold(hold)?;
    set_mod_update_hold_with(&facade, &locks, &version_id, &file_name, hold).await
}

pub(crate) async fn set_mod_update_hold_with(
    facade: &Facade,
    locks: &InstanceLocks,
    version_id: &str,
    file_name: &str,
    hold: Option<UpdateHold>,
) -> Result<(), CommandError> {
    require_non_empty("file_name", file_name)?;
    if let Some(UpdateHold::Pinned { version_id }) = &hold {
        require_non_empty("hold.version_id", version_id)?;
    }
    // 只写卷宗，但卷宗按实例名定位，改名或删除进行中写进去会把实例目录按旧名重新建出来。
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    petalfall
        .set_mod_update_hold(version_id, file_name, hold)
        .await
        .map_err(mods_error)
}

/// 按核心类型的 serde 名解析更新设置；认不出的形状原样写进报错，便于看出前端传了什么。
fn parse_update_hold(raw: Option<Value>) -> Result<Option<UpdateHold>, CommandError> {
    raw.map(|value| {
        serde_json::from_value::<UpdateHold>(value.clone())
            .map_err(|_| CommandError::invalid_argument(format!("未知的更新设置 {value}")))
    })
    .transpose()
}

/// 某个 Mod 某个平台版本的更新日志 DTO。
#[derive(Debug, Serialize)]
pub struct ModChangelogDto {
    pub version_id: String,
    /// Modrinth 为 `markdown`，CurseForge 为 `html`。
    pub format: BodyFormat,
    /// 作者没写为 `null`。
    pub body: Option<String>,
}

/// 取实例里某个 Mod 的某个平台版本的更新日志（更新预览展开时才调）。只读，不占实例锁。
#[tauri::command]
pub async fn mod_update_changelog(
    version_id: String,
    file_name: String,
    mod_version_id: String,
    facade: State<'_, Facade>,
) -> Result<ModChangelogDto, CommandError> {
    mod_update_changelog_with(&facade, &version_id, &file_name, &mod_version_id).await
}

pub(crate) async fn mod_update_changelog_with(
    facade: &Facade,
    version_id: &str,
    file_name: &str,
    mod_version_id: &str,
) -> Result<ModChangelogDto, CommandError> {
    require_non_empty("file_name", file_name)?;
    require_non_empty("mod_version_id", mod_version_id)?;
    let petalfall = facade.snapshot().await;
    let changelog = petalfall
        .mod_update_changelog(version_id, file_name, mod_version_id)
        .await?;
    Ok(ModChangelogDto {
        version_id: changelog.version_id,
        format: changelog.format,
        body: changelog.body,
    })
}

/// 把实例里的一个 Mod 文件移入回收站，并在变更历史里记一条移除事件。
#[tauri::command]
pub async fn remove_mod(
    version_id: String,
    file_name: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    remove_mod_with(&facade, &locks, &version_id, &file_name, RecycleBin).await
}

pub(crate) async fn remove_mod_with(
    facade: &Facade,
    locks: &InstanceLocks,
    version_id: &str,
    file_name: &str,
    disposer: impl Disposer + 'static,
) -> Result<(), CommandError> {
    require_non_empty("file_name", file_name)?;
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let petalfall = facade.snapshot().await;
    petalfall
        .remove_mod(version_id, file_name, disposer)
        .await
        .map_err(mods_error)
}

/// 检查该实例可更新的 Mod（无身份的文件先按哈希反查补身份），返回 `{ checked, candidates }`：`checked` 是这次查过的
/// 文件（启用态文件名），`candidates` 是可更新项。反查到的身份会回写卷宗，所以与其它 Mod 改动一样占住实例：
/// 改名、删除进行中报 `instance_busy`，免得卷宗按旧路径写回、建出空目录。
///
/// `game_dir`（前端传 `gameDir`）只有重试「全部更新」前的预检传，是那个任务入队时的游戏目录：当前目录已经不是它
/// 就报 `game_dir_changed`，不去查、也不给新目录里同名实例写卷宗。Mod 页的检查更新不传，查当前目录。
#[tauri::command]
pub async fn check_updates(
    version_id: String,
    game_dir: Option<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModUpdates, CommandError> {
    check_updates_with(&facade, &locks, &version_id, game_dir.as_deref()).await
}

pub(crate) async fn check_updates_with(
    facade: &Facade,
    locks: &InstanceLocks,
    version_id: &str,
    game_dir: Option<&str>,
) -> Result<ModUpdates, CommandError> {
    let petalfall = facade.snapshot().await;
    if let Some(expected) = game_dir {
        ensure_game_dir(&petalfall, expected)?;
    }
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    Ok(petalfall.check_updates(version_id).await?)
}

/// 把实例里的某个 Mod 换成同工程的 `mod_version_id`。长任务：进度经 core-event 推送并带 `task_id`，
/// 可经 `cancel_task(taskId)` 取消（只能打断下载阶段，落位一旦开始就走完）。旧文件改名为 `.old`
/// 保留，变更历史里可回滚。
///
/// 作为组合任务（全部更新）的一项调用时传 `step`（第几项，从 0 计），它原样标在这次调用的每条事件上，且
/// `file_name` 已不在 mods 目录里时跳过这一项、返回 null：前面的项更新时会把它钉了版本的前置一并换掉。
/// 单独调用不传，文件不在照常报错。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_mod(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    step: Option<u32>,
    version_id: String,
    file_name: String,
    mod_version_id: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<Option<ModUpdateOutcomeDto>, CommandError> {
    // 参数在登记任务、起事件转发之前校验：非法调用不该占用一个任务 id。
    validate_update_args(&file_name, &mod_version_id)?;
    let events = CoreEventForwarder::to_app_step(&app, Some(task_id.clone()), step);
    let outcome = update_mod_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &version_id,
        &file_name,
        &mod_version_id,
        step.is_some(),
        Some(events.sink()),
    )
    .await;
    events.finish().await;
    outcome
}

fn validate_update_args(file_name: &str, mod_version_id: &str) -> Result<(), CommandError> {
    require_non_empty("file_name", file_name)?;
    require_non_empty("mod_version_id", mod_version_id)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_mod_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    version_id: &str,
    file_name: &str,
    mod_version_id: &str,
    in_batch: bool,
    events: Option<&EventSink>,
) -> Result<Option<ModUpdateOutcomeDto>, CommandError> {
    validate_update_args(file_name, mod_version_id)?;
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let task = tasks.register(task_id)?;
    let petalfall: Petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let outcome = task
        .run(async {
            if in_batch {
                petalfall
                    .update_mod_if_present(version_id, file_name, mod_version_id, events)
                    .await
            } else {
                petalfall
                    .update_mod(version_id, file_name, mod_version_id, events)
                    .await
                    .map(Some)
            }
            .map_err(mods_error)
        })
        .await?;
    Ok(outcome.map(Into::into))
}

/// 补装一个已装 Mod 缺的前置的结果 DTO。
#[derive(Debug, Serialize)]
pub struct MissingDependenciesOutcomeDto {
    /// 没有照办的必需前置；这个 Mod 在补装前已被更新或移除时只有说明这件事的一条。
    pub skipped: Vec<SkipNote>,
}

/// 「安装缺少的前置」组合任务的一项：按要求方在补装计划里的平台版本补它缺的必需前置，主项不动；这一版已不在
/// 实例里（之后被更新或移除）时什么都不装。长任务，进度经 core-event 推送并带 `task_id`，可经
/// `cancel_task(taskId)` 取消；`step` 是它在组合任务里的序号（从 0 计），原样标在每条事件上。
///
/// 与 `install_mod` 一样全程以「改动 Mod 与资源」占住实例；`game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，
/// 当前目录已经不是它就报 `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn install_missing_dependencies(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    step: Option<u32>,
    version_id: String,
    platform: String,
    project_id: String,
    mod_version_id: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<MissingDependenciesOutcomeDto, CommandError> {
    let platform = parse_platform(&platform)?;
    require_non_empty("project_id", &project_id)?;
    require_non_empty("mod_version_id", &mod_version_id)?;
    let events = CoreEventForwarder::to_app_step(&app, Some(task_id.clone()), step);
    let outcome = install_missing_dependencies_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        (&version_id, platform, &project_id, &mod_version_id),
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

async fn install_missing_dependencies_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    (version_id, platform, project_id, mod_version_id): (&str, Platform, &str, &str),
    events: &EventSink,
) -> Result<MissingDependenciesOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let _guard = locks.acquire(version_id, InstanceActivity::Modifying)?;
    let task = tasks.register(task_id)?;
    let petalfall: Petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let skipped = task
        .run(async {
            petalfall
                .install_missing_dependencies(
                    version_id,
                    platform,
                    project_id,
                    mod_version_id,
                    Some(events),
                )
                .await
                .map_err(mods_error)
        })
        .await?;
    Ok(MissingDependenciesOutcomeDto { skipped })
}

/// 某工程的版本列表。
#[derive(Debug, Serialize)]
pub struct ModVersionListDto {
    /// 发布时间倒序。
    pub versions: Vec<ModVersionInfo>,
    /// CurseForge 上文件太多、只翻到了页数上限（500 个文件）：更老的版本不在列表里。
    pub truncated: bool,
}

impl From<ModVersionList> for ModVersionListDto {
    fn from(list: ModVersionList) -> Self {
        Self {
            versions: list.versions,
            truncated: list.truncated,
        }
    }
}

/// 列出某工程的可用版本（按发布时间倒序）。`game_versions` / `loaders` 为空表示该维度不过滤。
/// 给了 `resource_type` 时只留能当这种资源装进实例的版本（与落位矩阵挑版本同一口径）；整合包与插件报 `invalid_argument`。
#[tauri::command]
pub async fn list_mod_versions(
    platform: String,
    project_id: String,
    game_versions: Vec<String>,
    loaders: Vec<String>,
    resource_type: Option<String>,
    facade: State<'_, Facade>,
) -> Result<ModVersionListDto, CommandError> {
    let platform = parse_platform(&platform)?;
    require_non_empty("project_id", &project_id)?;
    let loaders = loaders
        .iter()
        .map(|name| parse_loader(name))
        .collect::<Result<Vec<_>, _>>()?;
    let resource_type = resource_type
        .as_deref()
        .map(parse_resource_type)
        .transpose()?;
    let petalfall = facade.snapshot().await;
    let list = petalfall
        .mod_version_list(platform, &project_id, &game_versions, &loaders)
        .await?;
    let list = match resource_type {
        Some(kind) => list.of_kind(kind)?,
        None => list,
    };
    Ok(list.into())
}

/// 一个实例里已装 Mod 的平台来源；读不出卷宗或 mods 目录时带上与命令错误同形状的 `error`。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InstanceSourcesDto {
    Ready {
        version_id: String,
        sources: Vec<InstalledSource>,
    },
    Error {
        version_id: String,
        error: CommandError,
    },
}

/// 全部实例已装 Mod 的平台来源，一次取齐，按实例 id 排序（发现页结果卡的「已装入 n 个实例」）。
/// 只读卷宗与 mods 目录的文件名，不占实例锁：读的同时有人改 Mod，结果只是暂时过期，改完失效重取即对。
#[tauri::command]
pub async fn installed_sources(
    facade: State<'_, Facade>,
) -> Result<Vec<InstanceSourcesDto>, CommandError> {
    installed_sources_with(&facade).await
}

pub(crate) async fn installed_sources_with(
    facade: &Facade,
) -> Result<Vec<InstanceSourcesDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let all = petalfall.installed_mod_sources().await?;
    Ok(all
        .into_iter()
        .map(|instance| match instance.sources {
            Ok(sources) => InstanceSourcesDto::Ready {
                version_id: instance.version_id,
                sources,
            },
            Err(err) => InstanceSourcesDto::Error {
                version_id: instance.version_id,
                error: err.into(),
            },
        })
        .collect())
}

/// 某工程对全部已装实例的落位矩阵（兼容 / 可能可行 / 已安装 / 不兼容）。`mod_version_id` 给出时整个
/// 矩阵只按这一个版本判定。`resource_type` 决定判定口径：资源包、光影、数据包、地图不看加载器。
#[tauri::command]
pub async fn match_instances(
    platform: String,
    project_id: String,
    resource_type: String,
    mod_version_id: Option<String>,
    facade: State<'_, Facade>,
) -> Result<Vec<InstanceMatch>, CommandError> {
    let platform = parse_platform(&platform)?;
    require_non_empty("project_id", &project_id)?;
    let resource_type = parse_resource_type(&resource_type)?;
    if let Some(id) = &mod_version_id {
        require_non_empty("mod_version_id", id)?;
    }
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .match_instances(
            platform,
            &project_id,
            resource_type,
            mod_version_id.as_deref(),
        )
        .await?)
}

/// 安装前的计划：主 Mod、自动带上的必需前置（已装的标为已满足、不再下载）与勾选的可选前置，可供勾选的
/// 可选前置清单，以及跳过项的说明。`optional` 是玩家勾选的可选前置的工程标识。
#[tauri::command]
pub async fn plan_install(
    version_id: String,
    platform: String,
    project_id: String,
    mod_version_id: String,
    optional: Vec<String>,
    facade: State<'_, Facade>,
) -> Result<InstallPlan, CommandError> {
    let platform = parse_platform(&platform)?;
    require_non_empty("project_id", &project_id)?;
    require_non_empty("mod_version_id", &mod_version_id)?;
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .plan_install(
            &version_id,
            platform,
            &project_id,
            &mod_version_id,
            &optional,
        )
        .await?)
}

/// 缺前置的补装计划：对每个缺前置的要求方按它当前版本算一次安装计划。联网、只读，与 `plan_install` 一样不占实例。
#[tauri::command]
pub async fn plan_dependency_repair(
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<DependencyRepairPlan, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.plan_dependency_repair(&version_id).await?)
}

/// 开局组合里一项能装的 Mod 与挑中的版本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StarterModDto {
    pub group: StarterGroup,
    pub project_id: &'static str,
    pub name: &'static str,
    pub version: ModVersionInfo,
}

/// 开局组合里一项装不上的 Mod。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StarterMissingDto {
    pub group: StarterGroup,
    pub project_id: &'static str,
    pub name: &'static str,
    pub reason: StarterMissingReason,
}

/// 某加载器与 MC 版本的开局组合，两张表都按开局表的顺序，前置 API 在最前。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StarterModsDto {
    pub loader: ModLoader,
    pub mc_version: String,
    pub available: Vec<StarterModDto>,
    pub missing: Vec<StarterMissingDto>,
}

fn starter_mods_dto(loader: ModLoader, mc_version: String, mods: StarterMods) -> StarterModsDto {
    StarterModsDto {
        loader,
        mc_version,
        available: mods
            .available
            .into_iter()
            .map(|m| StarterModDto {
                group: m.entry.group,
                project_id: m.entry.project_id,
                name: m.entry.name,
                version: m.version,
            })
            .collect(),
        missing: mods
            .missing
            .into_iter()
            .map(|m| StarterMissingDto {
                group: m.entry.group,
                project_id: m.entry.project_id,
                name: m.entry.name,
                reason: m.reason,
            })
            .collect(),
    }
}

/// 新建实例确认步的开局 Mod：按加载器的开局表逐项查适配 `mc_version` 的版本，列出能装的与装不上的。
///
/// 加载器按 serde 名解析，认不出报 `invalid_argument`（detail.field = loader，reason = unknown），
/// LiteLoader 没有开局表（reason = unsupported）；MC 版本去掉首尾空白后为空同样报错
/// （field = mc_version，reason = empty）。某个工程在平台上不存在时只把它列为缺项，其他失败整体报错。
#[tauri::command]
pub async fn starter_mods(
    loader: String,
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<StarterModsDto, CommandError> {
    starter_mods_with(&facade, &loader, &mc_version).await
}

pub(crate) async fn starter_mods_with(
    facade: &Facade,
    loader: &str,
    mc_version: &str,
) -> Result<StarterModsDto, CommandError> {
    let parsed: ModLoader =
        serde_json::from_value(Value::String(loader.to_owned())).map_err(|_| {
            CommandError::invalid_argument(format!("未知加载器 {loader}"))
                .with_detail(json!({ "field": "loader", "reason": "unknown" }))
        })?;
    if parsed == ModLoader::LiteLoader {
        return Err(
            CommandError::invalid_argument("LiteLoader 没有开局 Mod 组合")
                .with_detail(json!({ "field": "loader", "reason": "unsupported" })),
        );
    }
    let mc_version = mc_version.trim();
    if mc_version.is_empty() {
        return Err(CommandError::invalid_argument("mc_version 不能为空")
            .with_detail(json!({ "field": "mc_version", "reason": "empty" })));
    }
    let petalfall = facade.snapshot().await;
    let mods = petalfall
        .starter_mods(parsed, mc_version)
        .await
        .map_err(mods_error)?;
    Ok(starter_mods_dto(parsed, mc_version.to_owned(), mods))
}

/// 门面错误 -> 命令错误；文件占用单独给 [`MOD_FILE_BUSY`]，正文取门面给出的那句中文原因。
pub(crate) fn mods_error(err: CoreError) -> CommandError {
    if is_mod_file_busy(&err) {
        if let CoreError::Base(BaseError::Io { path, source }) = &err {
            tracing::warn!(path = %path.display(), "Mod 文件被占用，拒绝改动");
            return CommandError::new(MOD_FILE_BUSY, source.to_string())
                .with_detail(json!({ "path": path.display().to_string() }));
        }
    }
    err.into()
}

fn require_non_empty(name: &str, value: &str) -> Result<(), CommandError> {
    if value.trim().is_empty() {
        return Err(CommandError::invalid_argument(format!("{name} 不能为空")));
    }
    Ok(())
}

/// 按核心类型的 serde 名解析：前端回传的就是出参里的序列化名，两边同一张表，不另写映射。
fn parse_serde_name<T: DeserializeOwned>(name: &str, what: &str) -> Result<T, CommandError> {
    serde_json::from_value(Value::String(name.to_owned()))
        .map_err(|_| CommandError::invalid_argument(format!("未知{what} {name}")))
}

fn parse_platform(name: &str) -> Result<Platform, CommandError> {
    parse_serde_name(name, "资源平台")
}

fn parse_loader(name: &str) -> Result<ModLoader, CommandError> {
    parse_serde_name(name, "加载器")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};
    use petalfall_core::mods::Unlink;
    use petalfall_core::{
        HistoryEvent, IsolationPolicy, Ledger, LedgerEntry, PetalfallConfig, ResourceType,
    };
    use std::path::{Path, PathBuf};

    const VERSION_ID: &str = "1.21";

    /// 一个全量隔离、已装 1.21 的门面；返回门面与该实例的 mods 目录。
    async fn facade_with_instance(root: &Path) -> (Facade, PathBuf) {
        let mc = root.join(".minecraft");
        let dir = mc.join("versions").join(VERSION_ID);
        tokio::fs::create_dir_all(dir.join("mods")).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{VERSION_ID}.json")),
            format!(r#"{{"id":"{VERSION_ID}","type":"release","mainClass":"m"}}"#),
        )
        .await
        .unwrap();
        let mut petalfall = Petalfall::open(
            PetalfallConfig::default(),
            root.to_path_buf(),
            root.join("config.json"),
        )
        .unwrap();
        petalfall.set_game_dir(&mc);
        petalfall.set_isolation_policy(IsolationPolicy::All);
        (Facade::new(petalfall), dir.join("mods"))
    }

    #[test]
    fn parsers_accept_every_serialized_name_and_reject_others() {
        for platform in [Platform::Modrinth, Platform::CurseForge] {
            let name = serde_json::to_value(platform).unwrap();
            assert_eq!(parse_platform(name.as_str().unwrap()).unwrap(), platform);
        }
        for loader in [
            ModLoader::Fabric,
            ModLoader::Quilt,
            ModLoader::Forge,
            ModLoader::NeoForge,
            ModLoader::LiteLoader,
        ] {
            let name = serde_json::to_value(loader).unwrap();
            assert_eq!(parse_loader(name.as_str().unwrap()).unwrap(), loader);
        }
        for resource_type in [
            ResourceType::Mod,
            ResourceType::Modpack,
            ResourceType::ResourcePack,
            ResourceType::Shader,
            ResourceType::DataPack,
            ResourceType::Plugin,
            ResourceType::World,
        ] {
            let name = serde_json::to_value(resource_type).unwrap();
            assert_eq!(
                parse_resource_type(name.as_str().unwrap()).unwrap(),
                resource_type
            );
        }
        let err = parse_resource_type("resourcepack").unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "未知资源类型 resourcepack");
        let err = parse_platform("Modrinth").unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "未知资源平台 Modrinth");
        assert_eq!(parse_loader("").unwrap_err().code, code::INVALID_ARGUMENT);
    }

    /// 版本列表的出参是对象：前端据 truncated 在版本下拉里说明列表不全。
    #[test]
    fn version_list_serializes_with_truncation_flag() {
        let wire = serde_json::to_value(ModVersionListDto::from(ModVersionList {
            versions: Vec::new(),
            truncated: true,
        }))
        .unwrap();
        assert_eq!(wire, json!({ "versions": [], "truncated": true }));
    }

    /// 移除走完整链路：文件删掉、卷宗条目摘掉、历史里多一条移除事件。
    #[tokio::test]
    async fn remove_mod_deletes_file_and_writes_history() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        tokio::fs::write(mods_dir.join("sodium.jar"), b"jar")
            .await
            .unwrap();
        let petalfall = facade.snapshot().await;
        let mut ledger = Ledger::default();
        ledger.upsert(LedgerEntry {
            file_name: "sodium.jar".to_owned(),
            platform: Platform::Modrinth,
            project_id: "AANobbMI".to_owned(),
            version_id: "v1".to_owned(),
            version_number: Some("0.5.3".to_owned()),
            title: Some("Sodium".to_owned()),
            icon_url: None,
            sha1: None,
            installed_at: 1_700_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        });
        petalfall
            .ledger_store(VERSION_ID)
            .save(&ledger)
            .await
            .unwrap();

        remove_mod_with(
            &facade,
            &InstanceLocks::default(),
            VERSION_ID,
            "sodium.jar",
            Unlink,
        )
        .await
        .unwrap();

        assert!(!mods_dir.join("sodium.jar").exists());
        assert!(petalfall
            .ledger_store(VERSION_ID)
            .load()
            .await
            .unwrap()
            .entries
            .is_empty());
        let events = petalfall.history(VERSION_ID).await.unwrap().events;
        assert_eq!(events.len(), 1);
        match &events[0] {
            HistoryEvent::Remove { files, .. } => assert_eq!(files, &vec!["sodium.jar".to_owned()]),
            other => panic!("期望移除事件，得到 {other:?}"),
        }
        // 门面锁在命令返回后已释放。
        assert!(facade.is_unlocked());
    }

    /// 没有说明时 `skipped` 也要在：前端直接读它的长度。
    #[test]
    fn update_outcome_dto_carries_the_skipped_notes() {
        let outcome = |skipped: Vec<SkipNote>| ModInstallOutcome {
            file_name: "sodium-v2.jar".to_owned(),
            path: "mods/sodium-v2.jar".into(),
            platform: Platform::Modrinth,
            skipped,
            kept: Vec::new(),
        };
        let note = SkipNote::NoCompatibleVersion {
            project: "Lib".to_owned(),
        };

        let json = serde_json::to_value(ModUpdateOutcomeDto::from(outcome(vec![note]))).unwrap();
        assert_eq!(json["file_name"], "sodium-v2.jar");
        assert_eq!(
            json["skipped"],
            json!([{ "kind": "no_compatible_version", "project": "Lib" }])
        );

        let json = serde_json::to_value(ModUpdateOutcomeDto::from(outcome(Vec::new()))).unwrap();
        assert_eq!(json["skipped"], json!([]));
    }

    /// 空参数在碰门面之前就以 invalid_argument 拒绝；更新命令不登记任务。
    #[tokio::test]
    async fn invalid_arguments_are_rejected_before_registering_a_task() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, _) = facade_with_instance(tmp.path()).await;
        let tasks = TaskRegistry::default();

        let err = update_mod_with(
            &facade,
            &tasks,
            &InstanceLocks::default(),
            "t-1",
            &current_game_dir(&facade).await,
            VERSION_ID,
            "a.jar",
            " ",
            false,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "mod_version_id 不能为空");
        assert!(!tasks.is_running("t-1"));

        let err = remove_mod_with(&facade, &InstanceLocks::default(), VERSION_ID, "", Unlink)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "file_name 不能为空");
    }

    /// 来源不明的文件不能更新：门面拒绝如实上抛，任务随命令结束注销。
    #[tokio::test]
    async fn update_of_unidentified_file_fails_and_unregisters_the_task() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        tokio::fs::write(mods_dir.join("manual.jar"), b"x")
            .await
            .unwrap();
        let tasks = TaskRegistry::default();

        let err = update_mod_with(
            &facade,
            &tasks,
            &InstanceLocks::default(),
            "t-2",
            &current_game_dir(&facade).await,
            VERSION_ID,
            "manual.jar",
            "v2",
            false,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert!(
            err.detail.as_ref().unwrap()["causes"][0]
                .as_str()
                .unwrap()
                .contains("没有平台来源记录"),
            "原因链里应带门面给出的拒绝原因：{:?}",
            err.detail
        );
        assert!(!tasks.is_running("t-2"));
    }

    /// 后端第二道防线：jar 被以不许删除的方式打开着（游戏在跑）时，移除与启停报 mod_file_busy，
    /// 文件原样不动。
    #[cfg(windows)]
    #[tokio::test]
    async fn busy_mod_file_maps_to_mod_file_busy() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        let jar = mods_dir.join("sodium.jar");
        tokio::fs::write(&jar, b"jar").await.unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(&jar)
            .unwrap();

        let err = remove_mod_with(
            &facade,
            &InstanceLocks::default(),
            VERSION_ID,
            "sodium.jar",
            Unlink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, MOD_FILE_BUSY);
        assert!(err.message.contains("sodium.jar"), "正文：{}", err.message);
        assert_eq!(
            err.detail.as_ref().unwrap()["path"],
            jar.display().to_string()
        );
        let err = set_mod_enabled_with(
            &facade,
            &InstanceLocks::default(),
            VERSION_ID,
            "sodium.jar",
            false,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, MOD_FILE_BUSY);
        assert!(jar.exists());

        drop(held);
        remove_mod_with(
            &facade,
            &InstanceLocks::default(),
            VERSION_ID,
            "sodium.jar",
            Unlink,
        )
        .await
        .unwrap();
        assert!(!jar.exists());
    }

    /// 实例正在改名或删除时，启停、移除、更新都以 instance_busy 拒绝，文件与卷宗原样不动，更新不登记任务。
    #[tokio::test]
    async fn mod_changes_are_refused_while_the_instance_is_renamed_or_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        let jar = mods_dir.join("sodium.jar");
        tokio::fs::write(&jar, b"jar").await.unwrap();
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();

        for activity in [InstanceActivity::Renaming, InstanceActivity::Deleting] {
            let held = locks.acquire(VERSION_ID, activity).unwrap();
            let expected = serde_json::to_value(activity).unwrap();
            let err = set_mod_enabled_with(&facade, &locks, VERSION_ID, "sodium.jar", false)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert_eq!(err.detail.unwrap()["activity"], expected);
            let err = remove_mod_with(&facade, &locks, VERSION_ID, "sodium.jar", Unlink)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            let err = update_mod_with(
                &facade,
                &tasks,
                &locks,
                "t-busy",
                &current_game_dir(&facade).await,
                VERSION_ID,
                "sodium.jar",
                "v2",
                false,
                None,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert!(!tasks.is_running("t-busy"));
            let err = check_updates_with(&facade, &locks, VERSION_ID, None)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert_eq!(err.detail.unwrap()["activity"], expected);
            drop(held);
        }
        assert_eq!(tokio::fs::read(&jar).await.unwrap(), b"jar");
        assert!(!mods_dir.join("sodium.jar.disabled").exists());
        let petalfall = facade.snapshot().await;
        assert!(petalfall
            .history(VERSION_ID)
            .await
            .unwrap()
            .events
            .is_empty());
    }

    /// 游戏运行中照样能启停与移除（被游戏占着的文件另由占用探测拒绝）；命令结束后实例仍记为运行中。
    #[tokio::test]
    async fn mod_changes_are_allowed_while_the_game_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        tokio::fs::write(mods_dir.join("a.jar"), b"a")
            .await
            .unwrap();
        tokio::fs::write(mods_dir.join("b.jar"), b"b")
            .await
            .unwrap();
        let locks = InstanceLocks::default();
        let _game = locks
            .acquire(VERSION_ID, InstanceActivity::Running)
            .unwrap();

        let path = set_mod_enabled_with(&facade, &locks, VERSION_ID, "a.jar", false)
            .await
            .unwrap();
        assert_eq!(PathBuf::from(path), mods_dir.join("a.jar.disabled"));
        remove_mod_with(&facade, &locks, VERSION_ID, "b.jar", Unlink)
            .await
            .unwrap();
        assert!(!mods_dir.join("b.jar").exists());
        assert_eq!(locks.activity(VERSION_ID), Some(InstanceActivity::Running));
    }

    async fn put_jars(mods_dir: &Path, names: &[&str]) {
        for name in names {
            tokio::fs::write(mods_dir.join(name), name.as_bytes())
                .await
                .unwrap();
        }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    /// 批量启停中有一个文件被游戏占着：那一项报 mod_file_busy（detail.path 指向它），另外两项照常改名，
    /// 被占的那个原样不动。
    #[cfg(windows)]
    #[tokio::test]
    async fn busy_file_in_a_batch_fails_alone() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["a.jar", "b.jar", "c.jar"]).await;
        let busy = mods_dir.join("b.jar");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(&busy)
            .unwrap();

        let results = set_mods_enabled_with(
            &facade,
            &InstanceLocks::default(),
            VERSION_ID,
            &names(&["a.jar", "b.jar", "c.jar"]),
            false,
        )
        .await
        .unwrap();
        let wire = serde_json::to_value(&results).unwrap();
        assert_eq!(wire.as_array().unwrap().len(), 3);
        assert_eq!(
            wire[0],
            json!({
                "status": "ok",
                "file_name": "a.jar",
                "path": mods_dir.join("a.jar.disabled").display().to_string()
            })
        );
        assert_eq!(wire[1]["status"], "error");
        assert_eq!(wire[1]["file_name"], "b.jar");
        assert_eq!(wire[1]["error"]["code"], MOD_FILE_BUSY);
        assert_eq!(
            wire[1]["error"]["detail"]["path"],
            busy.display().to_string()
        );
        assert_eq!(
            wire[2],
            json!({
                "status": "ok",
                "file_name": "c.jar",
                "path": mods_dir.join("c.jar.disabled").display().to_string()
            })
        );
        drop(held);
        assert!(busy.exists());
        assert!(!mods_dir.join("b.jar.disabled").exists());
        assert!(mods_dir.join("a.jar.disabled").exists());
        assert!(mods_dir.join("c.jar.disabled").exists());
        assert!(facade.is_unlocked());
    }

    /// 批量里各项失败各报各的码，前端模拟后端照这张表复刻：目标名已被占为 mod_state_conflict，名字不是
    /// mods 目录里的 jar 为 io（原因在 detail.causes），文件不在时改名失败为 mod_platform_failed。
    #[tokio::test]
    async fn batch_item_errors_carry_their_own_codes() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["a.jar", "b.jar", "b.jar.disabled"]).await;

        let results = set_mods_enabled_with(
            &facade,
            &InstanceLocks::default(),
            VERSION_ID,
            &names(&["b.jar", "notes.txt", "ghost.jar", "a.jar"]),
            false,
        )
        .await
        .unwrap();
        let wire = serde_json::to_value(&results).unwrap();
        let statuses: Vec<(&str, &str)> = wire
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["file_name"].as_str().unwrap(),
                    item["error"]["code"].as_str().unwrap_or("ok"),
                )
            })
            .collect();
        assert_eq!(
            statuses,
            vec![
                ("b.jar", code::MOD_STATE_CONFLICT),
                ("notes.txt", code::IO),
                ("ghost.jar", code::MOD_PLATFORM_FAILED),
                ("a.jar", "ok"),
            ]
        );
        assert!(
            wire[1]["error"]["detail"]["causes"][0]
                .as_str()
                .unwrap()
                .contains("notes.txt 不是 mods 目录里的 Mod 文件名"),
            "{}",
            wire[1]
        );
        assert_eq!(wire[3]["status"], "ok");
        // 冲突的那项两个文件都原样留着。
        assert!(mods_dir.join("b.jar").exists());
        assert!(mods_dir.join("b.jar.disabled").exists());
        assert!(mods_dir.join("a.jar.disabled").exists());
    }

    /// 批量启停与更新检查设置占的是 modifying：改名进行中报 instance_busy（detail.activity 为 renaming），
    /// 游戏运行中照常成功且实例仍记为运行中。
    #[tokio::test]
    async fn batch_toggle_and_update_hold_hold_the_modifying_activity() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["a.jar", "b.jar"]).await;
        let petalfall = facade.snapshot().await;
        let mut ledger = Ledger::default();
        ledger.upsert(LedgerEntry {
            file_name: "a.jar".to_owned(),
            platform: Platform::Modrinth,
            project_id: "AANobbMI".to_owned(),
            version_id: "v1".to_owned(),
            version_number: None,
            title: None,
            icon_url: None,
            sha1: None,
            installed_at: 1_700_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        });
        petalfall
            .ledger_store(VERSION_ID)
            .save(&ledger)
            .await
            .unwrap();
        let locks = InstanceLocks::default();
        let batch = names(&["a.jar", "b.jar"]);

        let renaming = locks
            .acquire(VERSION_ID, InstanceActivity::Renaming)
            .unwrap();
        let err = set_mods_enabled_with(&facade, &locks, VERSION_ID, &batch, false)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], json!("renaming"));
        let err = set_mod_update_hold_with(
            &facade,
            &locks,
            VERSION_ID,
            "a.jar",
            Some(UpdateHold::Ignored),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], json!("renaming"));
        drop(renaming);
        assert!(mods_dir.join("a.jar").exists());
        assert_eq!(
            petalfall.ledger_store(VERSION_ID).load().await.unwrap(),
            ledger
        );

        let _game = locks
            .acquire(VERSION_ID, InstanceActivity::Running)
            .unwrap();
        let results = set_mods_enabled_with(&facade, &locks, VERSION_ID, &batch, false)
            .await
            .unwrap();
        assert!(results
            .iter()
            .all(|r| matches!(r, ModToggleResultDto::Ok { .. })));
        assert!(mods_dir.join("a.jar.disabled").exists());
        assert!(mods_dir.join("b.jar.disabled").exists());
        set_mod_update_hold_with(
            &facade,
            &locks,
            VERSION_ID,
            "a.jar.disabled",
            Some(UpdateHold::Ignored),
        )
        .await
        .unwrap();
        assert_eq!(
            petalfall
                .ledger_store(VERSION_ID)
                .load()
                .await
                .unwrap()
                .find("a.jar")
                .unwrap()
                .update_hold,
            Some(UpdateHold::Ignored)
        );
        assert_eq!(locks.activity(VERSION_ID), Some(InstanceActivity::Running));
    }

    /// 拖进来的 jar 逐项给结果：被拒的那一项带上给玩家看的原因（走专门的错误码，不是一句「文件 IO 失败」），其余照常落盘。
    #[tokio::test]
    async fn add_local_mods_reports_each_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["taken.jar"]).await;
        let downloads = tmp.path().join("downloads");
        tokio::fs::create_dir_all(&downloads).await.unwrap();
        put_jars(&downloads, &["taken.jar", "fresh.jar"]).await;
        let taken = downloads.join("taken.jar").display().to_string();
        let fresh = downloads.join("fresh.jar").display().to_string();
        let locks = InstanceLocks::default();

        let results =
            add_local_mods_with(&facade, &locks, VERSION_ID, &[taken.clone(), fresh.clone()])
                .await
                .unwrap();

        let reported = serde_json::to_value(&results).unwrap();
        assert_eq!(reported[0]["status"], json!("error"));
        assert_eq!(reported[0]["source"], json!(taken));
        assert_eq!(reported[0]["error"]["code"], json!(code::LOCAL_MOD_REFUSED));
        assert_eq!(
            reported[0]["error"]["message"],
            json!("mods 目录中已有 taken.jar。请先移除该文件再添加")
        );
        assert_eq!(
            reported[0]["error"]["detail"],
            json!({ "path": taken, "reason": "name_taken", "file_name": "taken.jar" })
        );
        assert_eq!(reported[1]["status"], json!("ok"));
        assert_eq!(reported[1]["source"], json!(fresh));
        assert_eq!(reported[1]["file_name"], json!("fresh.jar"));
        assert!(mods_dir.join("fresh.jar").exists());
        assert_eq!(locks.activity(VERSION_ID), None);
    }

    /// 与其它 Mod 改动一样占住实例：改名进行中整次报 instance_busy，一个文件都不动；游戏运行不挡后端（界面另行禁用）。
    #[tokio::test]
    async fn add_local_mods_holds_the_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        let downloads = tmp.path().join("downloads");
        tokio::fs::create_dir_all(&downloads).await.unwrap();
        put_jars(&downloads, &["a.jar"]).await;
        let batch = [downloads.join("a.jar").display().to_string()];
        let locks = InstanceLocks::default();

        let renaming = locks
            .acquire(VERSION_ID, InstanceActivity::Renaming)
            .unwrap();
        let err = add_local_mods_with(&facade, &locks, VERSION_ID, &batch)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], json!("renaming"));
        assert!(!mods_dir.join("a.jar").exists());
        drop(renaming);

        add_local_mods_with(&facade, &locks, VERSION_ID, &batch)
            .await
            .unwrap();
        assert!(mods_dir.join("a.jar").exists());
    }

    /// 入参不合法时在占锁之前拒绝：改名进行中也报参数错误而不是 instance_busy。
    #[tokio::test]
    async fn add_local_mods_rejects_bad_arguments_before_taking_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, _) = facade_with_instance(tmp.path()).await;
        let locks = InstanceLocks::default();
        let _renaming = locks
            .acquire(VERSION_ID, InstanceActivity::Renaming)
            .unwrap();

        for (paths, message) in [
            (names(&[]), "paths 不能为空"),
            (names(&["D:\\a.jar", "  "]), "paths 中有空路径"),
        ] {
            let err = add_local_mods_with(&facade, &locks, VERSION_ID, &paths)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{paths:?}");
            assert_eq!(err.message, message);
        }
    }

    /// 批量入参不合法时以 invalid_argument 拒绝，且在占锁之前：改名进行中也报参数错误而不是 instance_busy。
    #[tokio::test]
    async fn invalid_batches_are_rejected_before_taking_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["a.jar"]).await;
        let locks = InstanceLocks::default();
        let _renaming = locks
            .acquire(VERSION_ID, InstanceActivity::Renaming)
            .unwrap();

        for (batch, message) in [
            (names(&[]), "file_names 不能为空".to_owned()),
            (
                names(&["a.jar", "  "]),
                "file_names 中有空文件名".to_owned(),
            ),
            (names(&["a.jar", ""]), "file_names 中有空文件名".to_owned()),
            (
                names(&["a.jar", "b.jar", "a.jar"]),
                "file_names 中有重复的 a.jar".to_owned(),
            ),
        ] {
            let err = set_mods_enabled_with(&facade, &locks, VERSION_ID, &batch, false)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{batch:?}");
            assert_eq!(err.message, message);
        }
        assert!(mods_dir.join("a.jar").exists());
        assert_eq!(locks.activity(VERSION_ID), Some(InstanceActivity::Renaming));
    }

    /// 更新检查设置的入参：认不出的形状、锁定版本为空、文件名为空都以 invalid_argument 拒绝。
    #[tokio::test]
    async fn update_hold_arguments_are_validated() {
        assert_eq!(parse_update_hold(None).unwrap(), None);
        assert_eq!(
            parse_update_hold(Some(json!({ "kind": "ignored" }))).unwrap(),
            Some(UpdateHold::Ignored)
        );
        assert_eq!(
            parse_update_hold(Some(json!({ "kind": "pinned", "version_id": "IZskiJmZ" }))).unwrap(),
            Some(UpdateHold::Pinned {
                version_id: "IZskiJmZ".to_owned()
            })
        );
        for raw in [
            json!({ "kind": "frozen" }),
            json!({ "kind": "pinned" }),
            json!("ignored"),
        ] {
            let err = parse_update_hold(Some(raw.clone())).unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
            assert_eq!(err.message, format!("未知的更新设置 {raw}"));
        }

        let tmp = tempfile::tempdir().unwrap();
        let (facade, _) = facade_with_instance(tmp.path()).await;
        let locks = InstanceLocks::default();
        let err = set_mod_update_hold_with(
            &facade,
            &locks,
            VERSION_ID,
            "a.jar",
            Some(UpdateHold::Pinned {
                version_id: " ".to_owned(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "hold.version_id 不能为空");
        let err = set_mod_update_hold_with(&facade, &locks, VERSION_ID, "", None)
            .await
            .unwrap_err();
        assert_eq!(err.message, "file_name 不能为空");
        assert_eq!(locks.activity(VERSION_ID), None);
    }

    /// 更新日志命令：空参数拒绝；没有来源记录的文件报 io，原因链里带门面的拒绝原因；不占实例锁。
    #[tokio::test]
    async fn changelog_command_validates_and_refuses_unknown_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["manual.jar"]).await;

        let err = mod_update_changelog_with(&facade, VERSION_ID, " ", "v1")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "file_name 不能为空");
        let err = mod_update_changelog_with(&facade, VERSION_ID, "manual.jar", "")
            .await
            .unwrap_err();
        assert_eq!(err.message, "mod_version_id 不能为空");

        let err = mod_update_changelog_with(&facade, VERSION_ID, "manual.jar", "v1")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert!(
            err.detail.as_ref().unwrap()["causes"][0]
                .as_str()
                .unwrap()
                .contains("没有平台来源记录，无法获取更新日志"),
            "{:?}",
            err.detail
        );
        let err = mod_update_changelog_with(&facade, "ghost", "manual.jar", "v1")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::VERSION_NOT_INSTALLED);
        assert!(facade.is_unlocked());
    }

    /// list_mods 出参里的来源带 installed_at 与 update_hold，未设置时 update_hold 为 null。
    #[tokio::test]
    async fn listed_source_serializes_installed_at_and_update_hold() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_jars(&mods_dir, &["sodium.jar"]).await;
        let petalfall = facade.snapshot().await;
        let mut ledger = Ledger::default();
        ledger.upsert(LedgerEntry {
            file_name: "sodium.jar".to_owned(),
            platform: Platform::Modrinth,
            project_id: "AANobbMI".to_owned(),
            version_id: "v1".to_owned(),
            version_number: None,
            title: None,
            icon_url: None,
            sha1: None,
            installed_at: 1_700_000_123,
            installed_as_dependency_of: None,
            update_hold: None,
        });
        petalfall
            .ledger_store(VERSION_ID)
            .save(&ledger)
            .await
            .unwrap();

        let listed = serde_json::to_value(petalfall.list_mods(VERSION_ID).await.unwrap()).unwrap();
        let source = &listed[0]["source"];
        assert_eq!(source["installed_at"], 1_700_000_123);
        assert!(source.as_object().unwrap().contains_key("update_hold"));
        assert_eq!(source["update_hold"], Value::Null);
    }

    /// 在 mods 目录里写一个只带 fabric.mod.json 的 jar。
    fn put_fabric_jar(mods_dir: &Path, file_name: &str, descriptor: Value) {
        use std::io::Write;
        let mut writer =
            zip::ZipWriter::new(std::fs::File::create(mods_dir.join(file_name)).unwrap());
        writer
            .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(descriptor.to_string().as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    /// 依赖体检的出参：节点把关系图与卷宗来源摊平成一层，问题带 kind，孤儿按卷宗判。
    #[tokio::test]
    async fn dependency_report_serializes_flat_nodes_issues_and_orphans() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_fabric_jar(
            &mods_dir,
            "rei.jar",
            json!({
                "schemaVersion": 1, "id": "roughlyenoughitems", "version": "12.0.0",
                "depends": { "fabricloader": ">=0.14", "cloth-config": ">=11" }
            }),
        );
        put_fabric_jar(
            &mods_dir,
            "indium.jar",
            json!({ "schemaVersion": 1, "id": "indium", "version": "1.0.27" }),
        );
        let petalfall = facade.snapshot().await;
        let mut ledger = Ledger::default();
        ledger.upsert(LedgerEntry {
            file_name: "indium.jar".to_owned(),
            platform: Platform::Modrinth,
            project_id: "Orvt0mRa".to_owned(),
            version_id: "v1".to_owned(),
            version_number: None,
            title: None,
            icon_url: None,
            sha1: None,
            installed_at: 1_700_000_000,
            installed_as_dependency_of: Some("AANobbMI".to_owned()),
            update_hold: None,
        });
        petalfall
            .ledger_store(VERSION_ID)
            .save(&ledger)
            .await
            .unwrap();

        let report =
            serde_json::to_value(petalfall.mod_dependency_report(VERSION_ID).await.unwrap())
                .unwrap();

        assert_eq!(
            report,
            json!({
                "nodes": [
                    {
                        "file_name": "indium.jar", "enabled": true, "mod_id": "indium",
                        "requires": [], "required_by": [], "dependency_of": "AANobbMI"
                    },
                    {
                        "file_name": "rei.jar", "enabled": true, "mod_id": "roughlyenoughitems",
                        "requires": [], "required_by": [], "dependency_of": null
                    }
                ],
                "issues": [{
                    "kind": "missing", "id": "cloth-config",
                    "required_by": ["rei.jar"], "disabled_providers": []
                }],
                "orphans": ["indium.jar"]
            })
        );
    }

    /// 依赖体检对没装的实例报 version_not_installed，与 list_mods 同一错误码。
    #[tokio::test]
    async fn dependency_report_of_a_missing_instance_keeps_the_regular_code() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, _) = facade_with_instance(tmp.path()).await;
        let petalfall = facade.snapshot().await;

        let err: CommandError = petalfall
            .mod_dependency_report("ghost")
            .await
            .unwrap_err()
            .into();

        assert_eq!(err.code, code::VERSION_NOT_INSTALLED);
    }

    /// 补装计划的出参：本地文件缺的前置不联网就进 unresolved，原因按 serde 名下发；没装的实例照常报
    /// version_not_installed。
    #[tokio::test]
    async fn dependency_repair_plan_serializes_and_keeps_the_regular_codes() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        put_fabric_jar(
            &mods_dir,
            "handmade.jar",
            json!({
                "schemaVersion": 1, "id": "handmade", "version": "1.0.0",
                "depends": { "fabricloader": ">=0.14", "cloth-config": ">=11" }
            }),
        );
        let petalfall = facade.snapshot().await;

        let plan =
            serde_json::to_value(petalfall.plan_dependency_repair(VERSION_ID).await.unwrap())
                .unwrap();
        assert_eq!(
            plan,
            json!({
                "targets": [],
                "items": [],
                "skipped": [],
                "unresolved": [{
                    "id": "cloth-config", "required_by": ["handmade.jar"],
                    "reason": "local_dependent"
                }]
            })
        );

        let err: CommandError = petalfall
            .plan_dependency_repair("ghost")
            .await
            .unwrap_err()
            .into();
        assert_eq!(err.code, code::VERSION_NOT_INSTALLED);
        assert!(facade.is_unlocked());
    }

    #[test]
    fn non_busy_errors_keep_their_regular_code() {
        let err = mods_error(CoreError::VersionNotInstalled {
            id: "ghost".to_owned(),
        });
        assert_eq!(err.code, code::VERSION_NOT_INSTALLED);
    }

    /// 一次给出全部实例的已装来源；卷宗坏掉的实例单独带上命令错误的形状，不拖垮整次调用。
    #[tokio::test]
    async fn installed_sources_report_every_instance_and_isolate_broken_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        tokio::fs::write(mods_dir.join("sodium.jar.disabled"), b"jar")
            .await
            .unwrap();
        let petalfall = facade.snapshot().await;
        let mut ledger = Ledger::default();
        for (file_name, project_id) in [("sodium.jar", "AANobbMI"), ("gone.jar", "P7dR8mSH")] {
            ledger.upsert(LedgerEntry {
                file_name: file_name.to_owned(),
                platform: Platform::Modrinth,
                project_id: project_id.to_owned(),
                version_id: "v1".to_owned(),
                version_number: None,
                title: None,
                icon_url: None,
                sha1: None,
                installed_at: 1_700_000_000,
                installed_as_dependency_of: None,
                update_hold: None,
            });
        }
        petalfall
            .ledger_store(VERSION_ID)
            .save(&ledger)
            .await
            .unwrap();

        let broken = petalfall.game_dir().join("versions").join("broken");
        tokio::fs::create_dir_all(&broken).await.unwrap();
        tokio::fs::write(
            broken.join("broken.json"),
            r#"{"id":"broken","type":"release","mainClass":"m"}"#,
        )
        .await
        .unwrap();
        let broken_ledger = petalfall.ledger_store("broken");
        tokio::fs::create_dir_all(broken_ledger.path().parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(broken_ledger.path(), b"{").await.unwrap();

        let all = serde_json::to_value(installed_sources_with(&facade).await.unwrap()).unwrap();
        assert_eq!(all[0]["status"], "ready");
        assert_eq!(all[0]["version_id"], VERSION_ID);
        assert_eq!(
            all[0]["sources"],
            json!([{ "platform": "modrinth", "project_id": "AANobbMI" }])
        );
        assert_eq!(all[1]["status"], "error");
        assert_eq!(all[1]["version_id"], "broken");
        assert_eq!(all[1]["error"]["code"], code::CONFIG_INVALID);
        assert_eq!(all.as_array().unwrap().len(), 2);
        assert!(facade.is_unlocked());
    }

    fn starter_facade(root: &Path, modrinth: &str) -> Facade {
        let petalfall = Petalfall::open(
            PetalfallConfig::default(),
            root.to_path_buf(),
            root.join("config.json"),
        )
        .unwrap()
        .with_platform_bases(modrinth, modrinth);
        Facade::new(petalfall)
    }

    /// 参数在联网之前校验：认不出的加载器、LiteLoader 与空的 MC 版本都报 invalid_argument。
    #[tokio::test]
    async fn starter_mods_rejects_bad_arguments_before_any_request() {
        let server = wiremock::MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let facade = starter_facade(tmp.path(), &server.uri());
        for (loader, mc, field, reason) in [
            ("liteloader", "1.12.2", "loader", "unsupported"),
            ("vanilla", "1.21.1", "loader", "unknown"),
            ("Fabric", "1.21.1", "loader", "unknown"),
            ("", "1.21.1", "loader", "unknown"),
            ("fabric", "", "mc_version", "empty"),
            ("neoforge", " \t ", "mc_version", "empty"),
        ] {
            let err = starter_mods_with(&facade, loader, mc).await.unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{loader:?} {mc:?}");
            let detail = err.detail.unwrap();
            assert_eq!(detail["field"], field, "{loader:?} {mc:?}");
            assert_eq!(detail["reason"], reason, "{loader:?} {mc:?}");
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn starter_mods_lists_available_and_missing_in_table_order() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, ResponseTemplate};

        let server = wiremock::MockServer::start().await;
        for (project, versions) in [
            ("P7dR8mSH", vec!["fapi"]),
            ("AANobbMI", vec!["sodium"]),
            ("gvQqBUqZ", vec!["lithium"]),
            ("uXXizFIs", vec![]),
            ("nmDcB62a", vec!["modernfix"]),
        ] {
            let body: Vec<Value> = versions
                .iter()
                .map(|id| {
                    json!({
                        "id": id, "project_id": project, "name": id, "version_number": "1.0.0",
                        "version_type": "release", "date_published": "2026-08-01T00:00:00Z",
                        "game_versions": ["1.21.1"], "loaders": ["neoforge"],
                        "files": [{"hashes": {"sha1": "00"}, "url": format!("https://cdn/{id}.jar"),
                            "filename": format!("{id}.jar"), "primary": true, "size": 64}]
                    })
                })
                .collect();
            Mock::given(method("GET"))
                .and(path(format!("/project/{project}/version")))
                .and(query_param("loaders", r#"["neoforge"]"#))
                .and(query_param("game_versions", r#"["1.21.1"]"#))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        let tmp = tempfile::tempdir().unwrap();
        let facade = starter_facade(tmp.path(), &server.uri());

        let dto = starter_mods_with(&facade, "neoforge", " 1.21.1 ")
            .await
            .unwrap();
        let wire = serde_json::to_value(&dto).unwrap();
        assert_eq!(wire["loader"], "neoforge");
        assert_eq!(wire["mc_version"], "1.21.1");
        let available: Vec<(&str, &str, &str)> = dto
            .available
            .iter()
            .map(|m| (m.project_id, m.name, m.version.version_id.as_str()))
            .collect();
        assert_eq!(
            available,
            vec![
                ("AANobbMI", "Sodium", "sodium"),
                ("gvQqBUqZ", "Lithium", "lithium"),
                ("nmDcB62a", "ModernFix", "modernfix"),
            ]
        );
        assert_eq!(wire["available"][0]["group"], "performance");
        assert_eq!(wire["available"][0]["version"]["file_name"], "sodium.jar");
        assert_eq!(
            wire["missing"],
            json!([{
                "group": "performance", "project_id": "uXXizFIs", "name": "FerriteCore",
                "reason": "no_version"
            }])
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
    }

    /// 平台连不上时整体报错，并照约定在 detail.network 里标明是连接失败。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn starter_mods_marks_network_failures() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let tmp = tempfile::tempdir().unwrap();
        let facade = starter_facade(tmp.path(), &format!("http://127.0.0.1:{port}"));

        let err = starter_mods_with(&facade, "forge", "1.21.1")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::MOD_PLATFORM_FAILED);
        assert_eq!(err.detail.unwrap()["network"], json!("connect"));
    }

    /// 切换目录后重试更新 Mod：报 game_dir_changed，当前目录里同名实例的旧文件原样、没有改名出 .old、新版本也没落进
    /// mods，盘上什么都没动，平台一次没问；实例与任务 id 随之放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn update_retried_after_switching_directories_is_refused() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/v2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "v2", "project_id": "AANobbMI", "name": "Sodium", "version_number": "0.6.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "game_versions": [VERSION_ID], "loaders": [], "dependencies": [],
                "files": [{"hashes": {}, "url": format!("{}/sodium-v2.jar", server.uri()),
                           "filename": "sodium-v2.jar", "primary": true, "size": 3}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/sodium-v2.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"new".to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": "AANobbMI", "title": "Sodium", "description": "d", "project_type": "mod", "downloads": 1}
            ])))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        // 实例照 facade_with_instance 建；门面另开一个，平台接口指向模拟端点。
        let (_, mods_dir) = facade_with_instance(tmp.path()).await;
        let mut petalfall = Petalfall::open(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().join("config.json"),
        )
        .unwrap()
        .with_platform_bases(server.uri(), server.uri());
        petalfall.set_game_dir(tmp.path().join(".minecraft"));
        petalfall.set_isolation_policy(IsolationPolicy::All);
        let facade = Facade::new(petalfall);
        let jar = mods_dir.join("sodium.jar");
        tokio::fs::write(&jar, b"old").await.unwrap();
        let mut ledger = Ledger::default();
        ledger.upsert(LedgerEntry {
            file_name: "sodium.jar".to_owned(),
            platform: Platform::Modrinth,
            project_id: "AANobbMI".to_owned(),
            version_id: "v1".to_owned(),
            version_number: Some("0.5.3".to_owned()),
            title: Some("Sodium".to_owned()),
            icon_url: None,
            sha1: None,
            installed_at: 1_700_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        });
        facade
            .snapshot()
            .await
            .ledger_store(VERSION_ID)
            .save(&ledger)
            .await
            .unwrap();
        let before = disk_state(tmp.path());
        let elsewhere = tempfile::tempdir().unwrap();
        let expected = elsewhere.path().join(".minecraft").display().to_string();
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();

        let err = update_mod_with(
            &facade,
            &tasks,
            &locks,
            "t-up",
            &expected,
            VERSION_ID,
            "sodium.jar",
            "v2",
            false,
            None,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &tmp.path().join(".minecraft"));
        assert_eq!(tokio::fs::read(&jar).await.unwrap(), b"old");
        let left: Vec<String> = std::fs::read_dir(&mods_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            left,
            vec!["sodium.jar".to_owned()],
            "不该有 .old 备份或新版本"
        );
        assert_eq!(disk_state(tmp.path()), before);
        assert!(server.received_requests().await.unwrap().is_empty());
        // 同名实例此刻正被改名也先报目录换了：核对在占锁之前，不让新目录里的占用盖过它。
        let renaming = locks
            .acquire(VERSION_ID, InstanceActivity::Renaming)
            .unwrap();
        let err = update_mod_with(
            &facade,
            &tasks,
            &locks,
            "t-up",
            &expected,
            VERSION_ID,
            "sodium.jar",
            "v2",
            false,
            None,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &tmp.path().join(".minecraft"));
        drop(renaming);
        drop(tasks.register("t-up").unwrap());
        drop(
            locks
                .acquire(VERSION_ID, InstanceActivity::Modifying)
                .unwrap(),
        );
    }

    /// 「全部更新」重试前的检查更新带着发起时的目录来：当前目录已经换了就报 game_dir_changed，不按名字去查新目录里
    /// 同名实例、不给它的文件反查身份写卷宗，实例也不占。核对在占锁之前：同名实例此刻被改名占着，也先报目录换了。
    #[tokio::test]
    async fn check_updates_for_a_retry_refuses_another_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let (facade, mods_dir) = facade_with_instance(tmp.path()).await;
        tokio::fs::write(mods_dir.join("sodium.jar"), b"jar")
            .await
            .unwrap();
        let before = disk_state(tmp.path());
        let elsewhere = tempfile::tempdir().unwrap();
        let expected = elsewhere.path().join(".minecraft").display().to_string();
        let locks = InstanceLocks::default();

        let renaming = locks
            .acquire(VERSION_ID, InstanceActivity::Renaming)
            .unwrap();
        let err = check_updates_with(&facade, &locks, VERSION_ID, Some(&expected))
            .await
            .unwrap_err();
        assert_game_dir_changed(&err, &expected, &tmp.path().join(".minecraft"));
        drop(renaming);
        let err = check_updates_with(&facade, &locks, VERSION_ID, Some(&expected))
            .await
            .unwrap_err();
        assert_game_dir_changed(&err, &expected, &tmp.path().join(".minecraft"));
        assert_eq!(disk_state(tmp.path()), before);
        assert_eq!(locks.activity(VERSION_ID), None);
    }
}
