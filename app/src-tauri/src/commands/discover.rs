//! 发现与安装：聚合搜索 Modrinth + CurseForge、工程详情，把平台上的 Mod 版本装进实例。

use petalfall_core::{
    is_mod_file_busy, CoreError, Disposer, EventSink, ModLoader, Platform, ProjectDetail,
    RecycleBin, Replacing, ResourceInstallOutcome, ResourceTarget, ResourceType, SearchCursor,
    SearchEntry, SearchPage, SearchQuery, SkipNote, SkippedPlatform, SortField, ZhKind, ZhMode,
    ZhQuery,
};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::commands::instances::{
    ensure_game_closed, ensure_saves_free_for_writing, instance_error, InstanceActivity,
    InstanceLocks,
};
use crate::commands::mods::mods_error;
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 聚合搜索里某平台的失败记录 DTO：平台加上与命令错误同形状的错误码、正文与细节，界面按码给出当前语言的说法。
#[derive(Debug, Serialize)]
pub struct PlatformErrorDto {
    pub platform: Platform,
    #[serde(flatten)]
    pub error: CommandError,
}

/// 聚合搜索结果 DTO。条目直接复用已 Serialize 的 [`SearchEntry`]（合并卡带全部来源），
/// 单个平台的失败摊平成平台 + 命令错误，不影响另一平台的结果；没参与的平台与原因单列在 `skipped`。
#[derive(Debug, Serialize)]
pub struct SearchResultDto {
    pub hits: Vec<SearchEntry>,
    /// 参与平台报告的总数之和（合并前计数，界面写「约」）。
    pub total: u64,
    pub errors: Vec<PlatformErrorDto>,
    pub skipped: Vec<SkippedPlatform>,
    /// 下一页游标，原样回传给下一次搜索；`null` 表示到底。
    pub next_cursor: Option<SearchCursor>,
    /// 中文查询的改写情况；查询不含汉字或资源类型不适用时为 `null`。
    pub zh_query: Option<ZhQuery>,
}

/// 单页条数上限：CurseForge 搜索接口的 pageSize 最大 50。
const MAX_SEARCH_LIMIT: u32 = 50;

/// 一次 Mod 安装结果 DTO。
#[derive(Debug, Serialize)]
pub struct ModInstallOutcomeDto {
    pub file_name: String,
    pub path: String,
    pub platform: Platform,
    /// 这个版本要的必需前置里没有照办的。开局 Mod 不走确认计划，靠它告诉玩家。
    pub skipped: Vec<SkipNote>,
    /// 计划要装、落盘前认出实例里已有同一个 Mod 而没装的前置（工程标识）；作为前置安装的主项自己没装时也在内。
    pub kept: Vec<String>,
}

fn search_result_dto(page: SearchPage) -> SearchResultDto {
    let result = page.result;
    SearchResultDto {
        hits: result.hits,
        total: result.total,
        skipped: result.skipped,
        next_cursor: result.next_cursor,
        errors: result
            .errors
            .into_iter()
            .map(|e| PlatformErrorDto {
                platform: e.platform,
                error: CommandError::describe(&e.error.into()),
            })
            .collect(),
        zh_query: page.zh_query,
    }
}

/// 解析前端对中文查询的选择：`auto`、`raw` 或 `pick:<mod|modpack>:<条目号>`。
pub(crate) fn parse_zh_mode(raw: &str) -> Result<ZhMode, CommandError> {
    match raw {
        "auto" => return Ok(ZhMode::Auto),
        "raw" => return Ok(ZhMode::Raw),
        _ => {}
    }
    let picked = raw.strip_prefix("pick:").and_then(|rest| {
        let (kind, id) = rest.split_once(':')?;
        let kind = ZhKind::parse(kind)?;
        let mcmod_id = id.parse::<u32>().ok().filter(|&n| n > 0)?;
        Some(ZhMode::Pick { kind, mcmod_id })
    });
    picked.ok_or_else(|| CommandError::invalid_argument(format!("中文查询的选择不合法：{raw}")))
}

/// 前端传来的一次搜索的全部条件（字符串枚举尚未解析）。
#[derive(Debug, Clone, Default)]
pub(crate) struct SearchArgs {
    pub query: Option<String>,
    pub resource_types: Vec<String>,
    pub categories: Vec<String>,
    pub platform: Option<String>,
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
    pub sort: String,
    pub limit: u32,
    pub cursor: Option<Value>,
}

/// 校验并解析搜索条件。任何一项非法都整体报 `invalid_argument`，不发请求。
pub(crate) fn parse_search(
    args: SearchArgs,
) -> Result<(SearchQuery, Option<Platform>, Option<SearchCursor>), CommandError> {
    if args.limit == 0 || args.limit > MAX_SEARCH_LIMIT {
        return Err(CommandError::invalid_argument(format!(
            "每页条数须在 1 到 {MAX_SEARCH_LIMIT} 之间，收到 {}",
            args.limit
        )));
    }
    let categories = args
        .categories
        .iter()
        .map(|c| validate_category(c))
        .collect::<Result<Vec<_>, _>>()?;
    let game_versions = args
        .game_versions
        .into_iter()
        .map(|v| {
            let v = v.trim().to_owned();
            if v.is_empty() || v.chars().any(char::is_control) {
                Err(CommandError::invalid_argument(
                    "游戏版本不能为空或含控制字符",
                ))
            } else {
                Ok(v)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let cursor = args
        .cursor
        .map(|raw| {
            serde_json::from_value::<SearchCursor>(raw)
                .map_err(|err| CommandError::invalid_argument(format!("翻页游标不合法：{err}")))
        })
        .transpose()?;
    let query = SearchQuery {
        // 空白搜索词等同于没有搜索词：两个平台都按热门浏览。
        query: args
            .query
            .map(|q| q.trim().to_owned())
            .filter(|q| !q.is_empty()),
        resource_types: args
            .resource_types
            .iter()
            .map(|t| parse_resource_type(t))
            .collect::<Result<_, _>>()?,
        categories,
        loaders: args
            .loaders
            .iter()
            .map(|l| parse_mod_loader(l))
            .collect::<Result<_, _>>()?,
        game_versions,
        sort: parse_sort_field(&args.sort)?,
        limit: args.limit,
        offset: 0,
    };
    let platform = args.platform.as_deref().map(parse_platform).transpose()?;
    Ok((query, platform, cursor))
}

/// 分类键只能是 Modrinth 分类键用到的字符：小写字母、数字、连字符，以及分辨率档 `512x+` 里的加号。
/// 它会被拼进平台的过滤表达式，其余字符一律拒收。
fn validate_category(raw: &str) -> Result<String, CommandError> {
    let ok = !raw.is_empty()
        && raw.len() <= 64
        && raw
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '+');
    if ok {
        Ok(raw.to_owned())
    } else {
        Err(CommandError::invalid_argument(format!(
            "分类键不合法：{raw}"
        )))
    }
}

/// 聚合搜索 Modrinth + CurseForge 一页。前端传字符串枚举，命令内构造 [`SearchQuery`]。
///
/// `resourceTypes` 为空表示全部类型；`categories` 取 Modrinth 分类键，几个之间为「与」，空表示不限；
/// `platform` 为 `null` 表示两个平台都搜；`cursor` 首页传 `null`，之后原样回传上一页的 `next_cursor`。
/// `zh` 是对中文查询的选择，见 [`parse_zh_mode`]，翻页时原样带上。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn search_resources(
    query: Option<String>,
    resource_types: Vec<String>,
    categories: Vec<String>,
    platform: Option<String>,
    loaders: Vec<String>,
    game_versions: Vec<String>,
    sort: String,
    limit: u32,
    cursor: Option<Value>,
    zh: String,
    facade: State<'_, Facade>,
) -> Result<SearchResultDto, CommandError> {
    let zh = parse_zh_mode(&zh)?;
    let (search_query, only, cursor) = parse_search(SearchArgs {
        query,
        resource_types,
        categories,
        platform,
        loaders,
        game_versions,
        sort,
        limit,
        cursor,
    })?;
    let petalfall = facade.snapshot().await;
    Ok(search_result_dto(
        petalfall
            .search_page(&search_query, only, cursor.as_ref(), zh)
            .await?,
    ))
}

/// 工程详情：介绍正文、图库、支持的加载器与版本、最新版本、必需前置。
#[tauri::command]
pub async fn project_detail(
    platform: String,
    project_id: String,
    facade: State<'_, Facade>,
) -> Result<ProjectDetail, CommandError> {
    let platform = parse_platform(&platform)?;
    if project_id.trim().is_empty() {
        return Err(CommandError::invalid_argument("工程 id 不能为空"));
    }
    let petalfall = facade.snapshot().await;
    Ok(petalfall.project_detail(platform, &project_id).await?)
}

/// 把某平台上的一个 Mod 版本安装到指定实例的 mods 目录。长任务：进度经 core-event 推送并带
/// `task_id`，可经 `cancel_task(taskId)` 取消。
///
/// 作为组合任务（批量装 Mod）的一项调用时传 `step`（第几项，从 0 计），它原样标在这次调用的每条事件上，
/// 前端据此把上一项晚到的进度和这一项的分开；单独调用不传。
///
/// 安装全程以「改动 Mod 与资源」占住实例：路径在开始时按实例名算好，期间改名或删除会让落位按旧路径
/// 把目录重新建出来，所以这两件事在安装结束前报 `instance_busy`。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
///
/// `as_dependency`（前端传 `asDependency`）为真表示它是安装计划带进来的前置，不是玩家点名要装的：实例里已有同一个
/// Mod 时保留原来那份，写进出参的 `kept`。不传等于假，此时照旧换掉旧文件。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn install_mod(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    step: Option<u32>,
    as_dependency: Option<bool>,
    version_id: String,
    platform: String,
    project_id: String,
    mod_version_id: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModInstallOutcomeDto, CommandError> {
    let target_platform = parse_platform(&platform)?;
    let events = CoreEventForwarder::to_app_step(&app, Some(task_id.clone()), step);
    let outcome = install_mod_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        ModTarget {
            game_dir: &game_dir,
            version_id: &version_id,
            platform: target_platform,
            project_id: &project_id,
            mod_version_id: &mod_version_id,
            as_dependency: as_dependency == Some(true),
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

/// [`install_mod`] 要装的是哪个游戏目录里的哪个实例、哪个平台上的哪个版本。
pub(crate) struct ModTarget<'a> {
    /// 入队那一刻的游戏目录，还没和当前目录比对。
    pub game_dir: &'a str,
    pub version_id: &'a str,
    pub platform: Platform,
    pub project_id: &'a str,
    pub mod_version_id: &'a str,
    /// 作为别的 Mod 的前置安装。
    pub as_dependency: bool,
}

pub(crate) async fn install_mod_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    target: ModTarget<'_>,
    events: &EventSink,
) -> Result<ModInstallOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, target.game_dir)?;
    let _guard = locks.acquire(target.version_id, InstanceActivity::Modifying)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let outcome = task
        .run(async {
            let ModTarget {
                version_id,
                platform,
                project_id,
                mod_version_id,
                ..
            } = target;
            Ok(if target.as_dependency {
                petalfall
                    .install_dependency(
                        version_id,
                        platform,
                        project_id,
                        mod_version_id,
                        Some(events),
                    )
                    .await?
            } else {
                petalfall
                    .install_mod(
                        version_id,
                        platform,
                        project_id,
                        mod_version_id,
                        Some(events),
                    )
                    .await?
            })
        })
        .await?;
    Ok(ModInstallOutcomeDto {
        file_name: outcome.file_name,
        path: outcome.path.display().to_string(),
        platform: outcome.platform,
        skipped: outcome.skipped,
        kept: outcome.kept,
    })
}

/// 一次资源安装结果 DTO。
#[derive(Debug, Serialize)]
pub struct ResourceInstallOutcomeDto {
    /// 落盘的文件名；地图是导入后的存档文件夹名，一个包里有几个存档时用顿号连起来。
    pub file_name: String,
    /// 文件完整路径；地图是存档文件夹，一个包里有几个存档时是存档目录。
    pub path: String,
    pub platform: Platform,
    pub resource_type: ResourceType,
    /// 数据包装进的存档；其余类型为 null。
    pub world: Option<String>,
    /// 换下来、已移至回收站的旧文件名；首次安装、没认出旧版本时为空。
    pub replaced: Vec<String>,
    /// 新文件此刻在不在用：资源包看启用列表，光影看是不是当前光影；数据包为 null。
    pub active: Option<bool>,
}

fn resource_outcome_dto(outcome: ResourceInstallOutcome) -> ResourceInstallOutcomeDto {
    ResourceInstallOutcomeDto {
        file_name: outcome.file_name,
        path: outcome.path.display().to_string(),
        platform: outcome.platform,
        resource_type: outcome.resource_type,
        world: outcome.world,
        replaced: outcome.replaced,
        active: outcome.active,
    }
}

/// 装资源的错误：门面错误按文件占用、实例领域各自的码转换，换旧文件之前的检查给的原样带出。
struct ResourceError(CommandError);

impl From<CoreError> for ResourceError {
    fn from(err: CoreError) -> Self {
        Self(if is_mod_file_busy(&err) {
            mods_error(err)
        } else {
            instance_error(err)
        })
    }
}

/// 把平台上的资源包、光影或数据包的一个版本装进实例里该类型的目录。长任务：进度经
/// core-event 推送并带 `task_id`，可经 `cancel_task(taskId)` 取消。Mod 报 `invalid_argument`，
/// 要经 [`install_mod`]：只有那条路径占住 mods 目录、写卷宗与历史并探测游戏占用。
///
/// `world` 只对数据包有意义且必填（存档目录名）；`fileVersionId` 为 Modrinth 版本 id 或
/// CurseForge 文件 id。与 [`install_mod`] 一样全程占住实例，改名与删除在安装结束前报 `instance_busy`。
///
/// 目录里认得出同一工程的旧版本时是更新：旧文件移至回收站，游戏设置里原来指着它的改指新文件，出参的 `replaced` 列出
/// 换下来的文件。只有这时才要求游戏没开着，本实例或共用工作目录的实例在启动、运行时报 `instance_busy`；旧文件正被
/// 别的程序占用报 `mod_file_busy`。
///
/// 地图（`world` 类型）下载的是压缩包，里面的存档全部导入实例的 saves，与 `import_worlds` 同一套规则：重名加序号，
/// 不换掉已有的存档。游戏开着也能装。包里没有存档、压缩包读不了报 `world_unusable`，detail 的 path 只写文件名。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn install_resource(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    version_id: String,
    resource_type: String,
    world: Option<String>,
    platform: String,
    project_id: String,
    file_version_id: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ResourceInstallOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = install_resource_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        InstallResourceArgs {
            game_dir: &game_dir,
            version_id: &version_id,
            resource_type: &resource_type,
            world: world.as_deref(),
            platform: &platform,
            project_id: &project_id,
            file_version_id: &file_version_id,
        },
        RecycleBin,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

/// [`install_resource`] 的入参（字符串枚举尚未解析）。
pub(crate) struct InstallResourceArgs<'a> {
    /// 入队那一刻的游戏目录，还没和当前目录比对。
    pub game_dir: &'a str,
    pub version_id: &'a str,
    pub resource_type: &'a str,
    pub world: Option<&'a str>,
    pub platform: &'a str,
    pub project_id: &'a str,
    pub file_version_id: &'a str,
}

pub(crate) async fn install_resource_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    args: InstallResourceArgs<'_>,
    disposer: impl Disposer + 'static,
    events: &EventSink,
) -> Result<ResourceInstallOutcomeDto, CommandError> {
    // 先解析全部入参再登记任务：参数非法不该占用任务 id。
    let resource_type = parse_resource_type(args.resource_type)?;
    match resource_type {
        ResourceType::Modpack | ResourceType::Plugin => {
            return Err(CommandError::invalid_argument(format!(
                "{} 不能作为单个资源安装到实例",
                args.resource_type
            )));
        }
        ResourceType::Mod => {
            return Err(CommandError::invalid_argument(
                "Mod 需经 install_mod 安装，不能作为单个资源安装到实例",
            ));
        }
        ResourceType::ResourcePack
        | ResourceType::Shader
        | ResourceType::DataPack
        | ResourceType::World => {}
    }
    let platform = parse_platform(args.platform)?;
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, args.game_dir)?;
    let _guard = locks.acquire(args.version_id, InstanceActivity::Modifying)?;
    // 数据包与地图写进存档目录，与备份、恢复、导出存档相交。先记下再查，与那几件事先占后查对称，两边同时发起时
    // 至少有一方会被挡住。被拒时记录随返回撤销。
    let _writing = if matches!(resource_type, ResourceType::DataPack | ResourceType::World) {
        let writing = locks.write_saves(args.version_id);
        ensure_saves_free_for_writing(&snapshot, locks, args.version_id).await?;
        Some(writing)
    } else {
        None
    };
    let task = tasks.register(task_id)?;
    let petalfall = snapshot
        .clone()
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let target = ResourceTarget {
        version_id: args.version_id,
        resource_type,
        world: args.world,
    };
    let replacing = Replacing {
        disposer,
        ensure_game_closed: || async {
            ensure_game_closed(&snapshot, locks, args.version_id)
                .await
                .map_err(ResourceError)
        },
    };
    let install = async {
        petalfall
            .install_resource(
                target,
                platform,
                args.project_id,
                args.file_version_id,
                replacing,
                Some(events),
            )
            .await
            .map_err(|ResourceError(err)| err)
    };
    // 地图不走 TaskHandle::run，理由同导入存档：各阶段自己看令牌，宽限期满丢弃 future 的话，saves 里解了一半的
    // 临时目录没人删。
    let outcome = if resource_type == ResourceType::World {
        install.await?
    } else {
        task.run(install).await?
    };
    Ok(resource_outcome_dto(outcome))
}

/// 一次另存的结果 DTO。
#[derive(Debug, Serialize)]
pub struct SavedFileDto {
    /// 落盘的文件名：文件夹里已有同名的别的文件时带着序号。
    pub file_name: String,
    pub path: String,
}

/// 把平台上一个 Mod、资源包、光影或数据包版本的主文件另存到玩家选的文件夹（`folder`，绝对路径），不装进任何实例。
/// 长任务：进度经 core-event 推送并带 `task_id`，可经 `cancel_task(taskId)` 取消。
///
/// 与游戏目录、实例都无关，不带 `game_dir`、不占实例。文件的取法、校验与 CurseForge 受限文件的处理同
/// [`install_resource`]；文件夹里已有同名的别的文件时不覆盖，换一个带序号的名字，见出参的 `file_name`。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn save_resource_file(
    app: AppHandle,
    task_id: String,
    folder: String,
    platform: String,
    project_id: String,
    file_version_id: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
) -> Result<SavedFileDto, CommandError> {
    let platform = parse_platform(&platform)?;
    let folder = std::path::PathBuf::from(folder);
    if !folder.is_absolute() {
        return Err(CommandError::invalid_argument(format!(
            "另存的文件夹必须是绝对路径：{}",
            folder.display()
        )));
    }
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let task = tasks.register(&task_id)?;
    let petalfall = facade
        .snapshot()
        .await
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let saved = task
        .run(async {
            Ok(petalfall
                .save_platform_file(
                    platform,
                    &project_id,
                    &file_version_id,
                    &folder,
                    Some(events.sink()),
                )
                .await?)
        })
        .await;
    events.finish().await;
    let saved = saved?;
    Ok(SavedFileDto {
        file_name: saved.file_name,
        path: saved.path.display().to_string(),
    })
}

// 字符串取值统一用核心类型 serde 的 snake_case 表示，与出参 DTO 同一套命名。

pub(crate) fn parse_platform(name: &str) -> Result<Platform, CommandError> {
    match name {
        "modrinth" => Ok(Platform::Modrinth),
        "curseforge" => Ok(Platform::CurseForge),
        other => Err(CommandError::invalid_argument(format!(
            "未知资源平台 {other}（支持 modrinth/curseforge）"
        ))),
    }
}

pub(crate) fn parse_resource_type(name: &str) -> Result<ResourceType, CommandError> {
    match name {
        "mod" => Ok(ResourceType::Mod),
        "modpack" => Ok(ResourceType::Modpack),
        "resource_pack" => Ok(ResourceType::ResourcePack),
        "shader" => Ok(ResourceType::Shader),
        "data_pack" => Ok(ResourceType::DataPack),
        "plugin" => Ok(ResourceType::Plugin),
        "world" => Ok(ResourceType::World),
        other => Err(CommandError::invalid_argument(format!(
            "未知资源类型 {other}"
        ))),
    }
}

fn parse_mod_loader(name: &str) -> Result<ModLoader, CommandError> {
    match name {
        "fabric" => Ok(ModLoader::Fabric),
        "quilt" => Ok(ModLoader::Quilt),
        "forge" => Ok(ModLoader::Forge),
        "neoforge" => Ok(ModLoader::NeoForge),
        "liteloader" => Ok(ModLoader::LiteLoader),
        other => Err(CommandError::invalid_argument(format!(
            "未知加载器 {other}"
        ))),
    }
}

fn parse_sort_field(name: &str) -> Result<SortField, CommandError> {
    match name {
        "relevance" => Ok(SortField::Relevance),
        "downloads" => Ok(SortField::Downloads),
        "follows" => Ok(SortField::Follows),
        "newest" => Ok(SortField::Newest),
        "updated" => Ok(SortField::Updated),
        other => Err(CommandError::invalid_argument(format!(
            "未知排序字段 {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use petalfall_core::{AggregateResult, ModPlatformError, PlatformError, ZhOutcome};

    use super::*;
    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};

    // 平台失败的原因由前端按错误码给出当前语言的说法：只带正文的话，非中文界面无从翻译。
    #[test]
    fn platform_failure_carries_the_command_error_code() {
        let dto = search_result_dto(SearchPage {
            result: AggregateResult {
                hits: Vec::new(),
                total: 0,
                errors: vec![PlatformError {
                    platform: Platform::CurseForge,
                    error: ModPlatformError::Status {
                        url: "https://api.curseforge.com/v1/mods/search".to_owned(),
                        status: 503,
                    },
                }],
                skipped: Vec::new(),
                next_cursor: None,
            },
            zh_query: Some(ZhQuery {
                input: "机械动力".to_owned(),
                sent: "机械动力".to_owned(),
                outcome: ZhOutcome::Raw,
                used: None,
                others: Vec::new(),
            }),
        });
        let value = serde_json::to_value(&dto).unwrap();
        assert_eq!(value["zh_query"]["outcome"], "raw");
        assert_eq!(
            value["errors"],
            serde_json::json!([{
                "platform": "curseforge",
                "code": code::MOD_PLATFORM_FAILED,
                "message": "HTTP 状态码 503: https://api.curseforge.com/v1/mods/search",
            }])
        );
    }

    // 前端会把出参里的枚举值原样回传（搜索结果的平台、已装 Mod 的加载器），入参解析必须认得
    // 出参的序列化名，两边任何一处改名都要让这条测试挂掉。
    #[test]
    fn parsers_accept_every_serialized_name() {
        for loader in [
            ModLoader::Fabric,
            ModLoader::Quilt,
            ModLoader::Forge,
            ModLoader::NeoForge,
            ModLoader::LiteLoader,
        ] {
            let name = serde_json::to_value(loader).unwrap();
            assert_eq!(parse_mod_loader(name.as_str().unwrap()).unwrap(), loader);
        }
        for platform in [Platform::Modrinth, Platform::CurseForge] {
            let name = serde_json::to_value(platform).unwrap();
            assert_eq!(parse_platform(name.as_str().unwrap()).unwrap(), platform);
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
        for sort in [
            SortField::Relevance,
            SortField::Downloads,
            SortField::Follows,
            SortField::Newest,
            SortField::Updated,
        ] {
            let name = serde_json::to_value(sort).unwrap();
            assert_eq!(parse_sort_field(name.as_str().unwrap()).unwrap(), sort);
        }
        assert_eq!(
            parse_mod_loader("neo_forge").unwrap_err().code,
            code::INVALID_ARGUMENT
        );
        assert_eq!(
            parse_platform("curse_forge").unwrap_err().code,
            code::INVALID_ARGUMENT
        );
    }

    fn facade_in(dir: &std::path::Path, base: &str) -> Facade {
        let config = petalfall_core::PetalfallConfig {
            game_directory: Some(dir.join(".minecraft")),
            isolation_policy: petalfall_core::IsolationPolicy::All,
            ..petalfall_core::PetalfallConfig::default()
        };
        let petalfall =
            petalfall_core::Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
                .unwrap()
                .with_platform_bases(base, base);
        Facade::new(petalfall)
    }

    /// 端到端：资源包经命令装进实例的 resourcepacks/，事件都带本任务 id，任务随之注销。游戏运行中
    /// 照样能装，装完实例仍记为运行中。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_resource_lands_pack_and_tags_events_with_task_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/rp1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "rp1", "project_id": "faithful", "name": "32x", "version_number": "1.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "files": [{"hashes": {}, "url": format!("{}/Faithful.zip", server.uri()),
                           "filename": "Faithful.zip", "primary": true, "size": 4}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/Faithful.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"pack".to_vec()))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let mc = dir.path().join(".minecraft");
        let version_dir = mc.join("versions").join("生存");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let registry = TaskRegistry::default();
        let delivered = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = delivered.clone();
        let forwarder =
            CoreEventForwarder::spawn(Some("rp#1".into()), move |p| log.lock().unwrap().push(p));
        let locks = InstanceLocks::default();
        let _game = locks.acquire("生存", InstanceActivity::Running).unwrap();

        let outcome = install_resource_with(
            &facade,
            &registry,
            &locks,
            "rp#1",
            InstallResourceArgs {
                game_dir: &current_game_dir(&facade).await,
                version_id: "生存",
                resource_type: "resource_pack",
                world: None,
                platform: "modrinth",
                project_id: "faithful",
                file_version_id: "rp1",
            },
            NeverDispose,
            forwarder.sink(),
        )
        .await
        .unwrap();
        forwarder.finish().await;

        assert_eq!(outcome.file_name, "Faithful.zip");
        assert_eq!(outcome.resource_type, ResourceType::ResourcePack);
        let landed = version_dir.join("resourcepacks").join("Faithful.zip");
        assert_eq!(std::path::PathBuf::from(&outcome.path), landed);
        assert_eq!(std::fs::read(&landed).unwrap(), b"pack");
        assert!(!registry.is_running("rp#1"));
        assert_eq!(locks.activity("生存"), Some(InstanceActivity::Running));
        let delivered = delivered.lock().unwrap();
        assert!(!delivered.is_empty());
        assert!(delivered
            .iter()
            .all(|p| p.task_id.as_deref() == Some("rp#1")));
    }

    /// 批量装 Mod 的两项先后经命令跑完、共用一个 task_id，两个文件大小相同：每一项的事件都标着它自己的
    /// 项序号，两项下完时的快照除 step 外一模一样。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn composite_items_tag_every_event_with_their_own_step() {
        use crate::events::CoreEventKind;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let items: [(&str, &str, &[u8]); 2] =
            [("sodium", "s1", b"aaaa"), ("lithium", "l1", b"bbbb")];
        for (project, version, bytes) in items {
            let file = format!("{project}-{version}.jar");
            Mock::given(method("GET"))
                .and(path(format!("/version/{version}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": version, "project_id": project, "name": project, "version_number": "1.0",
                    "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                    "game_versions": ["1.21"], "loaders": [], "dependencies": [],
                    "files": [{"hashes": {}, "url": format!("{}/{file}", server.uri()),
                               "filename": file, "primary": true, "size": bytes.len()}]
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/{file}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"id": "sodium", "title": "Sodium", "description": "d", "project_type": "mod", "downloads": 1},
                {"id": "lithium", "title": "Lithium", "description": "d", "project_type": "mod", "downloads": 1}
            ])))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let version_dir = dir.path().join(".minecraft").join("versions").join("生存");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let delivered = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for (step, (project, version, _)) in (0u32..).zip(items) {
            let log = delivered.clone();
            let forwarder =
                CoreEventForwarder::spawn_step(Some("all#1".into()), Some(step), move |p| {
                    log.lock().unwrap().push(p)
                });
            install_mod_with(
                &facade,
                &registry,
                &locks,
                "all#1",
                ModTarget {
                    game_dir: &current_game_dir(&facade).await,
                    version_id: "生存",
                    platform: Platform::Modrinth,
                    project_id: project,
                    mod_version_id: version,
                    as_dependency: false,
                },
                forwarder.sink(),
            )
            .await
            .unwrap();
            forwarder.finish().await;
            assert!(!registry.is_running("all#1"), "第 {step} 项结束后应注销");
        }

        let mods_dir = version_dir.join("mods");
        assert_eq!(
            std::fs::read(mods_dir.join("sodium-s1.jar")).unwrap(),
            b"aaaa"
        );
        assert_eq!(
            std::fs::read(mods_dir.join("lithium-l1.jar")).unwrap(),
            b"bbbb"
        );
        let delivered = delivered.lock().unwrap();
        assert!(delivered
            .iter()
            .all(|p| p.task_id.as_deref() == Some("all#1")));
        let steps: Vec<u32> = delivered
            .iter()
            .map(|p| p.step.expect("组合任务的每条事件都要带项序号"))
            .collect();
        let switch = steps.iter().position(|&s| s == 1).expect("第 1 项应有事件");
        assert!(switch > 0, "第 0 项应有事件");
        assert!(steps[..switch].iter().all(|&s| s == 0));
        assert!(steps[switch..].iter().all(|&s| s == 1));
        let completed_download = |step: u32| {
            delivered
                .iter()
                .filter(|p| p.step == Some(step))
                .find_map(|p| match p.event {
                    CoreEventKind::Download {
                        total,
                        finished,
                        bytes,
                        total_bytes,
                        ..
                    } if finished == total => Some((total, finished, bytes, total_bytes)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("第 {step} 项没有下完的快照"))
        };
        assert_eq!(completed_download(0), (1, 1, 4, Some(4)));
        assert_eq!(completed_download(1), completed_download(0));
        let stages_of = |step: u32| -> Vec<&str> {
            delivered
                .iter()
                .filter(|p| p.step == Some(step))
                .filter_map(|p| match &p.event {
                    CoreEventKind::Stage { message } => Some(message.as_str()),
                    _ => None,
                })
                .collect()
        };
        assert!(stages_of(0).iter().any(|m| m.contains("sodium-s1.jar")));
        assert!(stages_of(1).iter().any(|m| m.contains("lithium-l1.jar")));
        assert!(!stages_of(0).iter().any(|m| m.contains("lithium-l1.jar")));
    }

    /// 实例正在改名或删除时，装 Mod 与装资源在登记任务、碰网络之前就以 instance_busy 拒绝，
    /// 也不在实例里建出任何目录。
    #[tokio::test]
    async fn installs_are_refused_while_the_instance_is_renamed_or_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let version_dir = dir.path().join(".minecraft").join("versions").join("生存");
        std::fs::create_dir_all(&version_dir).unwrap();
        let locks = InstanceLocks::default();
        for activity in [InstanceActivity::Renaming, InstanceActivity::Deleting] {
            let held = locks.acquire("生存", activity).unwrap();
            let err = install_mod_with(
                &facade,
                &registry,
                &locks,
                "mod#1",
                ModTarget {
                    game_dir: &current_game_dir(&facade).await,
                    version_id: "生存",
                    platform: Platform::Modrinth,
                    project_id: "sodium",
                    mod_version_id: "v1",
                    as_dependency: false,
                },
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY, "{activity:?}");
            assert!(!registry.is_running("mod#1"));
            let err = install_resource_with(
                &facade,
                &registry,
                &locks,
                "rp#2",
                InstallResourceArgs {
                    game_dir: &current_game_dir(&facade).await,
                    version_id: "生存",
                    resource_type: "shader",
                    world: None,
                    platform: "modrinth",
                    project_id: "bsl",
                    file_version_id: "v1",
                },
                NeverDispose,
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY, "{activity:?}");
            assert_eq!(
                err.detail.unwrap()["activity"],
                serde_json::to_value(activity).unwrap()
            );
            assert!(!registry.is_running("rp#2"));
            drop(held);
        }
        let mut entries: Vec<_> = std::fs::read_dir(&version_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        entries.sort();
        assert!(entries.is_empty(), "实例里不该多出东西：{entries:?}");
    }

    /// 数据包写进存档目录：备份在做时报 instance_busy，不登记任务；资源包不碰存档，照常装。开始之后全程记着
    /// 「存档正被写」，备份、恢复据此等它，任务结束记录撤销。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn data_pack_install_keeps_clear_of_world_tasks() {
        use std::time::{Duration, Instant};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        for (version, file, delay) in [("dp1", "Slow.zip", 30), ("rp1", "Quick.zip", 0)] {
            Mock::given(method("GET"))
                .and(path(format!("/version/{version}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": version, "project_id": "pack", "name": "x", "version_number": "1.0",
                    "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                    "files": [{"hashes": {}, "url": format!("{}/{file}", server.uri()),
                               "filename": file, "primary": true, "size": 4}]
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/{file}")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_bytes(b"pack".to_vec())
                        .set_delay(Duration::from_secs(delay)),
                )
                .mount(&server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let version_dir = dir.path().join(".minecraft").join("versions").join("生存");
        std::fs::create_dir_all(version_dir.join("saves").join("新的世界")).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let facade = std::sync::Arc::new(facade_in(dir.path(), &server.uri()));
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let game_dir = current_game_dir(&facade).await;
        let data_pack = || InstallResourceArgs {
            game_dir: &game_dir,
            version_id: "生存",
            resource_type: "data_pack",
            world: Some("新的世界"),
            platform: "modrinth",
            project_id: "pack",
            file_version_id: "dp1",
        };

        let backing_up = locks.acquire("生存", InstanceActivity::BackingUp).unwrap();
        let err = install_resource_with(
            &facade,
            &registry,
            &locks,
            "dp#0",
            data_pack(),
            NeverDispose,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], "backing_up");
        assert!(!registry.is_running("dp#0"));
        assert!(locks.writing_saves().is_empty(), "被拒时记录随之撤销");
        let resource_pack = InstallResourceArgs {
            resource_type: "resource_pack",
            world: None,
            file_version_id: "rp1",
            ..data_pack()
        };
        install_resource_with(
            &facade,
            &registry,
            &locks,
            "rp#1",
            resource_pack,
            NeverDispose,
            &sink,
        )
        .await
        .unwrap();
        drop(backing_up);

        let install = tokio::spawn({
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
                let args = InstallResourceArgs {
                    game_dir: &current_game_dir(&f).await,
                    version_id: "生存",
                    resource_type: "data_pack",
                    world: Some("新的世界"),
                    platform: "modrinth",
                    project_id: "pack",
                    file_version_id: "dp1",
                };
                install_resource_with(&f, &r, &l, "dp#1", args, NeverDispose, &sink).await
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !registry.is_running("dp#1") {
            assert!(Instant::now() < deadline, "数据包安装没有开始");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(locks.writing_saves(), vec!["生存".to_owned()]);

        assert!(registry.cancel("dp#1"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert!(locks.writing_saves().is_empty());
    }

    /// 装地图：正在备份存档时报 instance_busy；游戏开着也能装，存档进实例的 saves，出参带存档文件夹名；包里没有存档报
    /// world_unusable；下载途中取消时 saves 与下载缓存里什么都不留。假服务用 Modrinth 的接口：CurseForge 要 API key，
    /// 命令这一层与平台无关。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installing_a_map_imports_its_world_into_the_instance() {
        use std::io::Write;
        use std::time::{Duration, Instant};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::commands::instances::tests::level_dat;

        let zipped = |entry: &str, body: &[u8]| {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            zip.start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body).unwrap();
            zip.finish().unwrap().into_inner()
        };
        let level = level_dat("空岛");
        let map = zipped("Sky/level.dat", &level);
        let server = MockServer::start().await;
        for (version, bytes, delay) in [
            ("map", map.clone(), 0),
            ("empty", zipped("readme.txt", b"hi"), 0),
            ("slow", map, 30),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/version/{version}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": version, "project_id": "sky", "name": "x", "version_number": "1.0",
                    "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                    "files": [{"hashes": {}, "url": format!("{}/{version}.zip", server.uri()),
                               "filename": format!("{version}.zip"), "primary": true,
                               "size": bytes.len()}]
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/{version}.zip")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_bytes(bytes)
                        .set_delay(Duration::from_secs(delay)),
                )
                .mount(&server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let version_dir = dir.path().join(".minecraft").join("versions").join("生存");
        let saves = version_dir.join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let names = |dir: &std::path::Path| -> Vec<String> {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        };
        let facade = facade_in(dir.path(), &server.uri());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let game_dir = current_game_dir(&facade).await;
        let install = |version: &'static str| {
            install_resource_with(
                &facade,
                &registry,
                &locks,
                version,
                InstallResourceArgs {
                    game_dir: &game_dir,
                    version_id: "生存",
                    resource_type: "world",
                    world: None,
                    platform: "modrinth",
                    project_id: "sky",
                    file_version_id: version,
                },
                NeverDispose,
                &sink,
            )
        };

        let backing_up = locks.acquire("生存", InstanceActivity::BackingUp).unwrap();
        let err = install("map").await.unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], "backing_up");
        drop(backing_up);

        let _game = locks.acquire("生存", InstanceActivity::Running).unwrap();
        let outcome = install("map").await.unwrap();
        assert_eq!(outcome.file_name, "Sky");
        assert_eq!(outcome.resource_type, ResourceType::World);
        assert_eq!(std::path::PathBuf::from(&outcome.path), saves.join("Sky"));
        assert_eq!(
            std::fs::read(saves.join("Sky").join("level.dat")).unwrap(),
            level
        );
        assert!(locks.writing_saves().is_empty());

        let err = install("empty").await.unwrap_err();
        assert_eq!(err.code, code::WORLD_UNUSABLE);
        let detail = err.detail.unwrap();
        assert_eq!(detail["problem"], "no_world");
        assert_eq!(detail["path"], "empty.zip");

        let cancel_midway = async {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let requests = server.received_requests().await.unwrap();
                if requests.iter().any(|r| r.url.path() == "/slow.zip") {
                    break;
                }
                assert!(Instant::now() < deadline, "地图没有开始下载");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(locks.writing_saves(), vec!["生存".to_owned()]);
            assert!(registry.cancel("slow"));
        };
        let (slow, ()) = tokio::join!(install("slow"), cancel_midway);
        assert_eq!(slow.unwrap_err().code, code::CANCELLED);
        assert_eq!(names(&saves), ["Sky"]);
        assert!(names(&dir.path().join("cache").join("modpacks")).is_empty());
        assert!(locks.writing_saves().is_empty());
    }

    /// 更新光影：游戏运行中报 instance_busy，旧文件与设置原样；关掉之后旧文件交给处置方式，当前光影改指新文件，出参
    /// 列出换下来的文件。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn updating_a_shader_waits_for_the_game_and_reports_what_it_replaced() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        struct MoveTo(std::path::PathBuf);

        impl Disposer for MoveTo {
            fn dispose(&self, path: &std::path::Path) -> Result<(), petalfall_core::InstanceError> {
                std::fs::rename(path, &self.0).unwrap();
                Ok(())
            }
        }

        let server = MockServer::start().await;
        let version = |id: &str, file: &str, year: u16| {
            serde_json::json!({
                "id": id, "project_id": "bsl", "name": id, "version_number": id,
                "version_type": "release", "date_published": format!("{year}-01-01T00:00:00Z"),
                "game_versions": ["1.21.1"], "loaders": ["iris"], "dependencies": [],
                "files": [{"hashes": {}, "url": format!("{}/{file}", server.uri()),
                           "filename": file, "primary": true, "size": 4}]
            })
        };
        let (new, old) = (
            version("v9", "BSL-9.zip", 2026),
            version("v8", "BSL-8.zip", 2025),
        );
        for (at, body) in [
            ("/version/v9", &new),
            ("/project/bsl/version", &serde_json::json!([new, old])),
        ] {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/BSL-9.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"nine".to_vec()))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let version_dir = dir.path().join(".minecraft").join("versions").join("生存");
        let packs = version_dir.join("shaderpacks");
        let settings = version_dir.join("config").join("iris.properties");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        std::fs::write(packs.join("BSL-8.zip"), b"eigh").unwrap();
        std::fs::write(&settings, "shaderPack=BSL-8.zip\n").unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let game_dir = current_game_dir(&facade).await;
        let args = || InstallResourceArgs {
            game_dir: &game_dir,
            version_id: "生存",
            resource_type: "shader",
            world: None,
            platform: "modrinth",
            project_id: "bsl",
            file_version_id: "v9",
        };

        let game = locks.acquire("生存", InstanceActivity::Running).unwrap();
        let err = install_resource_with(
            &facade,
            &registry,
            &locks,
            "sh#1",
            args(),
            NeverDispose,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail,
            Some(serde_json::json!({ "id": "生存", "activity": "running" }))
        );
        assert!(!packs.join("BSL-9.zip").exists());
        assert_eq!(
            std::fs::read_to_string(&settings).unwrap(),
            "shaderPack=BSL-8.zip\n"
        );
        drop(game);

        let recycled = dir.path().join("recycled.zip");
        let outcome = install_resource_with(
            &facade,
            &registry,
            &locks,
            "sh#1",
            args(),
            MoveTo(recycled.clone()),
            &sink,
        )
        .await
        .unwrap();
        let wire = serde_json::to_value(&outcome).unwrap();
        assert_eq!(wire["replaced"], serde_json::json!(["BSL-8.zip"]));
        assert_eq!(wire["active"], true);
        assert_eq!(std::fs::read(&recycled).unwrap(), b"eigh");
        assert!(!packs.join("BSL-8.zip").exists());
        assert_eq!(std::fs::read(packs.join("BSL-9.zip")).unwrap(), b"nine");
        assert_eq!(
            std::fs::read_to_string(&settings).unwrap(),
            "shaderPack=BSL-9.zip\n"
        );
    }

    /// 资源下载进行中，实例一直以「改动 Mod 与资源」占着：改名与删除报 instance_busy、目录原地不动；
    /// 取消后占用释放。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_resource_holds_the_instance_until_it_returns() {
        use std::time::{Duration, Instant};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::commands::instances::{delete_instance_with, rename_instance_with};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/rp9"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "rp9", "project_id": "faithful", "name": "32x", "version_number": "1.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "files": [{"hashes": {}, "url": format!("{}/Slow.zip", server.uri()),
                           "filename": "Slow.zip", "primary": true, "size": 4}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/Slow.zip"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(b"pack".to_vec())
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let versions = dir.path().join(".minecraft").join("versions");
        let version_dir = versions.join("生存");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let facade = std::sync::Arc::new(facade_in(dir.path(), &server.uri()));
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let install = tokio::spawn({
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
                install_resource_with(
                    &f,
                    &r,
                    &l,
                    "rp#slow",
                    InstallResourceArgs {
                        game_dir: &current_game_dir(&f).await,
                        version_id: "生存",
                        resource_type: "resource_pack",
                        world: None,
                        platform: "modrinth",
                        project_id: "faithful",
                        file_version_id: "rp9",
                    },
                    NeverDispose,
                    &sink,
                )
                .await
            }
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while !registry.is_running("rp#slow") {
            assert!(Instant::now() < deadline, "资源安装没有开始");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(locks.activity("生存"), Some(InstanceActivity::Modifying));
        let err = rename_instance_with(&facade, &locks, "生存", "创造")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], "modifying");
        let err = delete_instance_with(&facade, &locks, "生存", NeverDispose)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert!(version_dir.join("生存.json").is_file());
        assert!(!versions.join("创造").exists());

        assert!(registry.cancel("rp#slow"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert_eq!(locks.activity("生存"), None);
    }

    /// 测试里走不到真正的删除：实例被占着时删除命令必须在动目录之前就拒绝。
    struct NeverDispose;

    impl petalfall_core::Disposer for NeverDispose {
        fn dispose(&self, dir: &std::path::Path) -> Result<(), petalfall_core::InstanceError> {
            panic!("被占着的实例不该被删除：{}", dir.display());
        }
    }

    #[tokio::test]
    async fn install_resource_rejects_bad_type_before_registering() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        for resource_type in ["modpack", "plugin", "mod"] {
            let err = install_resource_with(
                &facade,
                &registry,
                &InstanceLocks::default(),
                "t",
                InstallResourceArgs {
                    game_dir: &current_game_dir(&facade).await,
                    version_id: "x",
                    resource_type,
                    world: None,
                    platform: "modrinth",
                    project_id: "p",
                    file_version_id: "v",
                },
                NeverDispose,
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{resource_type}");
            assert!(!registry.is_running("t"));
        }
    }

    fn args() -> SearchArgs {
        SearchArgs {
            sort: "relevance".into(),
            limit: 24,
            ..SearchArgs::default()
        }
    }

    #[test]
    fn search_args_map_to_query_platform_and_cursor() {
        let cursor = SearchCursor {
            modrinth: petalfall_core::PlatformCursor {
                offset: 24,
                exhausted: false,
                total: Some(1240),
                absorbed: vec![],
            },
            curseforge: petalfall_core::PlatformCursor {
                offset: 20,
                exhausted: false,
                total: Some(300),
                absorbed: vec!["238222".into()],
            },
        };
        let (query, platform, parsed_cursor) = parse_search(SearchArgs {
            query: Some("  sodium  ".into()),
            resource_types: vec!["mod".into(), "data_pack".into()],
            categories: vec!["semi-realistic".into(), "low".into()],
            platform: Some("modrinth".into()),
            loaders: vec!["neoforge".into()],
            game_versions: vec![" 1.21.1 ".into()],
            sort: "downloads".into(),
            limit: 24,
            cursor: Some(serde_json::to_value(&cursor).unwrap()),
        })
        .unwrap();
        assert_eq!(query.query.as_deref(), Some("sodium"));
        assert_eq!(
            query.resource_types,
            vec![ResourceType::Mod, ResourceType::DataPack]
        );
        assert_eq!(query.categories, vec!["semi-realistic", "low"]);
        assert_eq!(query.loaders, vec![ModLoader::NeoForge]);
        assert_eq!(query.game_versions, vec!["1.21.1".to_string()]);
        assert_eq!(query.sort, SortField::Downloads);
        assert_eq!(query.limit, 24);
        assert_eq!(platform, Some(Platform::Modrinth));
        assert_eq!(parsed_cursor, Some(cursor));
    }

    #[test]
    fn empty_types_and_blank_query_mean_all_and_none() {
        let (query, platform, cursor) = parse_search(SearchArgs {
            query: Some("   ".into()),
            ..args()
        })
        .unwrap();
        assert!(query.resource_types.is_empty());
        assert_eq!(query.effective_types().len(), 5);
        assert_eq!(query.query, None);
        assert_eq!(platform, None);
        assert_eq!(cursor, None);
    }

    #[test]
    fn zh_mode_parses_auto_raw_and_pick() {
        assert_eq!(parse_zh_mode("auto").unwrap(), ZhMode::Auto);
        assert_eq!(parse_zh_mode("raw").unwrap(), ZhMode::Raw);
        assert_eq!(
            parse_zh_mode("pick:mod:2021").unwrap(),
            ZhMode::Pick {
                kind: ZhKind::Mod,
                mcmod_id: 2021
            }
        );
        assert_eq!(
            parse_zh_mode("pick:modpack:7").unwrap(),
            ZhMode::Pick {
                kind: ZhKind::Modpack,
                mcmod_id: 7
            }
        );
        for bad in [
            "",
            "Auto",
            "pick:mod",
            "pick:mod:",
            "pick:mod:0",
            "pick:mod:-1",
            "pick:shader:3",
            "pick:mod:3:4",
        ] {
            let err = parse_zh_mode(bad).unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{bad}");
        }
    }

    #[test]
    fn search_args_reject_bad_limit_category_version_and_cursor() {
        for limit in [0, 51] {
            let err = parse_search(SearchArgs { limit, ..args() }).unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "limit {limit}");
        }
        assert!(parse_search(SearchArgs {
            limit: 50,
            ..args()
        })
        .is_ok());
        assert!(parse_search(SearchArgs { limit: 1, ..args() }).is_ok());
        for category in ["", "Optimization", "a b", "x\"]\"", &"a".repeat(65)] {
            // 几个分类里只要有一个不合法就整体拒收
            let err = parse_search(SearchArgs {
                categories: vec!["food".into(), category.to_string()],
                ..args()
            })
            .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "分类 {category:?}");
        }
        let err = parse_search(SearchArgs {
            game_versions: vec!["  ".into()],
            ..args()
        })
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        let err = parse_search(SearchArgs {
            cursor: Some(serde_json::json!({"modrinth": 3})),
            ..args()
        })
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        let err = parse_search(SearchArgs {
            resource_types: vec!["addon".into()],
            ..args()
        })
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        let (worlds, _, _) = parse_search(SearchArgs {
            resource_types: vec!["world".into()],
            ..args()
        })
        .unwrap();
        assert_eq!(worlds.resource_types, vec![ResourceType::World]);
        let err = parse_search(SearchArgs {
            platform: Some("planetminecraft".into()),
            ..args()
        })
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
    }

    /// 发现页的分类表与 Modrinth 标签表逐键一致（前端测试对着同一份夹具断言）：表里发现页搜得到的每个键都过得了
    /// 校验并原样进查询，分辨率档 `512x+` 带着加号。
    #[test]
    fn every_modrinth_category_key_passes_validation() {
        let tags: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../../crates/petalfall-modplatform/tests/fixtures/modrinth-tag-category.json"
        ))
        .unwrap();
        let keys: Vec<&str> = tags
            .iter()
            .filter(|t| t["project_type"] != "minecraft_java_server")
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&"512x+"));
        for key in keys {
            let (query, _, _) = parse_search(SearchArgs {
                categories: vec![key.to_owned()],
                ..args()
            })
            .unwrap_or_else(|err| panic!("分类 {key} 被拒：{}", err.message));
            assert_eq!(query.categories, vec![key]);
        }
    }

    /// 出参里的跳过原因与平台名都能被前端原样理解：序列化名钉死。
    #[test]
    fn skipped_platform_serializes_with_snake_case_reason() {
        let skipped = SkippedPlatform {
            platform: Platform::CurseForge,
            reason: petalfall_core::SkipReason::CategoryUnmapped,
            categories: vec!["gui".into()],
        };
        assert_eq!(
            serde_json::to_value(skipped).unwrap(),
            serde_json::json!({"platform": "curseforge", "reason": "category_unmapped", "categories": ["gui"]})
        );
        for (reason, name) in [
            (petalfall_core::SkipReason::Filtered, "filtered"),
            (petalfall_core::SkipReason::KeyMissing, "key_missing"),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), name);
        }
    }

    /// 当前目录 `root/.minecraft` 里放一个实例「生存」，门面的平台接口指向 `base`；另给一个别处的游戏目录，当作
    /// 任务发起时的目录。返回门面、实例目录、别处目录的临时目录（随它删）与它的路径文本。
    fn switched_away(
        root: &std::path::Path,
        base: &str,
    ) -> (Facade, std::path::PathBuf, tempfile::TempDir, String) {
        let version_dir = root.join(".minecraft").join("versions").join("生存");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let expected = elsewhere.path().join(".minecraft").display().to_string();
        (facade_in(root, base), version_dir, elsewhere, expected)
    }

    /// 切换目录后重试装 Mod：报 game_dir_changed，当前目录里同名实例的 mods 目录都没建、盘上什么都没动，平台
    /// 一次没问；实例与任务 id 随之放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_mod_retried_after_switching_directories_is_refused() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/s1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "s1", "project_id": "sodium", "name": "sodium", "version_number": "1.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "game_versions": ["1.21"], "loaders": [], "dependencies": [],
                "files": [{"hashes": {}, "url": format!("{}/sodium-s1.jar", server.uri()),
                           "filename": "sodium-s1.jar", "primary": true, "size": 4}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/sodium-s1.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"aaaa".to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"id": "sodium", "title": "Sodium", "description": "d", "project_type": "mod", "downloads": 1}
            ])))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let (facade, version_dir, _a, expected) = switched_away(dir.path(), &server.uri());
        let before = disk_state(dir.path());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let target = || ModTarget {
            game_dir: &expected,
            version_id: "生存",
            platform: Platform::Modrinth,
            project_id: "sodium",
            mod_version_id: "s1",
            as_dependency: false,
        };

        let err = install_mod_with(&facade, &registry, &locks, "mod#1", target(), &sink)
            .await
            .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        assert!(!version_dir.join("mods").exists());
        assert_eq!(disk_state(dir.path()), before);
        assert!(server.received_requests().await.unwrap().is_empty());
        // 同名实例此刻正被改名也先报目录换了：核对在占锁之前，不让新目录里的占用盖过它。
        let renaming = locks.acquire("生存", InstanceActivity::Renaming).unwrap();
        let err = install_mod_with(&facade, &registry, &locks, "mod#1", target(), &sink)
            .await
            .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        drop(renaming);
        drop(registry.register("mod#1").unwrap());
        drop(locks.acquire("生存", InstanceActivity::Modifying).unwrap());
    }

    /// 切换目录后重试装资源包：报 game_dir_changed，当前目录里同名实例的 resourcepacks 目录都没建、盘上什么都没动，
    /// 平台一次没问；实例与任务 id 随之放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_resource_retried_after_switching_directories_is_refused() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/rp1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "rp1", "project_id": "faithful", "name": "32x", "version_number": "1.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "files": [{"hashes": {}, "url": format!("{}/Faithful.zip", server.uri()),
                           "filename": "Faithful.zip", "primary": true, "size": 4}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/Faithful.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"pack".to_vec()))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let (facade, version_dir, _a, expected) = switched_away(dir.path(), &server.uri());
        let before = disk_state(dir.path());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let args = || InstallResourceArgs {
            game_dir: &expected,
            version_id: "生存",
            resource_type: "resource_pack",
            world: None,
            platform: "modrinth",
            project_id: "faithful",
            file_version_id: "rp1",
        };

        let err = install_resource_with(
            &facade,
            &registry,
            &locks,
            "rp#1",
            args(),
            NeverDispose,
            &sink,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        assert!(!version_dir.join("resourcepacks").exists());
        assert_eq!(disk_state(dir.path()), before);
        assert!(server.received_requests().await.unwrap().is_empty());
        // 同名实例此刻正被改名也先报目录换了：核对在占锁之前，不让新目录里的占用盖过它。
        let renaming = locks.acquire("生存", InstanceActivity::Renaming).unwrap();
        let err = install_resource_with(
            &facade,
            &registry,
            &locks,
            "rp#1",
            args(),
            NeverDispose,
            &sink,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        drop(renaming);
        drop(registry.register("rp#1").unwrap());
        drop(locks.acquire("生存", InstanceActivity::Modifying).unwrap());
    }
}
