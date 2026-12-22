//! 整合包：预览本地整合包文件、不下载整包读平台整合包的清单摘要，把平台或本地整合包导入为新实例；
//! 认领用户手动下载的受限文件；把实例导出为 Modrinth `.mrpack`。

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use petalfall_core::data_format::GuardMode;
use petalfall_core::modpack::BundledJar;
use petalfall_core::{
    is_safe_file_name, BlockedFile, BundleReason, ClaimReport, DiscardedImport, EventSink,
    ExportBundledMod, ExportExtra, ExportMatch, GameSessions, ImportSelection, InstanceDirCreated,
    InstanceModpack, LeftOut, MarkerError, MarkerSettlement, ModpackExportOptions,
    ModpackExportOutcome, ModpackExportPreview, ModpackExportTarget, ModpackInstallOutcome,
    ModpackPreview, ModpackSource, ModpackSummary, ModpackUpdateCheck, PackFileAvailability,
    PackFileOrigin, PackFormat, PackLoader, PackModEntry, Petalfall,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Manager, State};

use crate::commands::discover::parse_platform;
use crate::commands::error::code;
use crate::commands::instances::{
    drop_namesake_pins, ensure_saves_settled_for_reading, ChainGuard, ExportedFiles,
    InstanceActivity, InstanceLocks,
};
use crate::commands::launch::RunningGame;
use crate::commands::pack_gate::{
    active_revocations_and_switches, ensure_source_allowed, instance_platform_binding,
};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::revocation::RevocationState;
use crate::tasks::TaskRegistry;

/// 前端传来的整合包来源：`{ kind: "platform", platform, project_id, version_id }` 或
/// `{ kind: "file", path }`（路径来自系统文件对话框）。
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModpackSourceArg {
    Platform {
        platform: String,
        project_id: String,
        version_id: String,
    },
    File {
        path: String,
    },
}

/// 本地整合包预览 DTO。
#[derive(Debug, Serialize)]
pub struct ModpackPreviewDto {
    pub format: PackFormat,
    pub name: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    /// 导入要下载的远程文件数，与 `remote_bytes` 同一批文件：落点被覆盖层盖住的不算。
    pub remote_files: usize,
    /// 导入后落进 mods/ 的 Mod 数，与平台摘要同一口径。
    pub mod_files: usize,
    /// 导入要下载的远程文件总字节数，落点被覆盖层盖住的不算；平台没给齐每个文件的大小时为 `null`。
    pub remote_bytes: Option<u64>,
    pub override_files: usize,
    pub override_bytes: u64,
    /// 导入后落进 mods/ 的每个文件；条数等于 `mod_files`。
    pub mods: Vec<PackModDto>,
    /// 不直接落进 mods/ 的可选文件（资源包、光影、配置）。
    pub optional_extras: Vec<PackModDto>,
    /// 覆盖层里随包自带的全部 jar（任意深度），按落点不分大小写排序；`mods` 里覆盖层的那几项也在其中。
    pub bundled_jars: Vec<BundledJarDto>,
    /// 要到 CurseForge 网页手动下载、还没认领到的文件；不为空时导入会以 distribution_blocked 失败。
    pub blocked_files: Vec<BlockedFileDto>,
    /// 包里写着、导入时不采用的内容，每项 `{ kind }`，组件另带 `name`：jvm_args、game_args、commands、update_server、
    /// component（装不了的组件）、customized（对组件的自定义修改）。
    pub left_out: Vec<LeftOut>,
}

/// 覆盖层里随包自带的一个 jar，未经平台验证。
#[derive(Debug, Serialize)]
pub struct BundledJarDto {
    /// 相对实例目录的落点，正斜杠分隔。
    pub path: String,
    /// 解压后的字节数。
    pub size: u64,
    /// 落点直接在 mods/ 下，会被加载器加载。
    pub loaded: bool,
}

impl From<BundledJar> for BundledJarDto {
    fn from(jar: BundledJar) -> Self {
        Self {
            path: jar.path,
            size: jar.size,
            loaded: jar.loaded,
        }
    }
}

/// 预览里列出的一个整合包文件。
#[derive(Debug, Serialize)]
pub struct PackModDto {
    /// 相对实例目录的落点，正斜杠分隔；取消勾选可选文件时原样放进 excludedOptional。
    pub path: String,
    pub file_name: String,
    pub origin: PackFileOrigin,
    pub optional: bool,
    pub project_id: Option<u32>,
    pub file_id: Option<u32>,
    pub availability: PackFileAvailability,
}

impl From<PackModEntry> for PackModDto {
    fn from(entry: PackModEntry) -> Self {
        Self {
            path: entry.path,
            file_name: entry.file_name,
            origin: entry.origin,
            optional: entry.optional,
            project_id: entry.project_id,
            file_id: entry.file_id,
            availability: entry.availability,
        }
    }
}

/// 一个要到 CurseForge 网页手动下载的文件。预览、distribution_blocked 错误的 detail.files 与认领命令的
/// 入参共用这一个形状：前端从错误或预览里拿到清单，原样交回认领。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedFileDto {
    pub project_id: u32,
    pub file_id: u32,
    pub file_name: String,
    pub web_url: String,
    /// 相对实例目录的落点，正斜杠分隔，如 `mods/foo.jar`。
    pub destination: String,
    pub sha1: Option<String>,
    /// 平台的 fileFingerprint；0 表示平台没给。
    pub fingerprint: u64,
    pub size: Option<u64>,
}

impl From<&BlockedFile> for BlockedFileDto {
    fn from(file: &BlockedFile) -> Self {
        Self {
            project_id: file.project_id,
            file_id: file.file_id,
            file_name: file.file_name.clone(),
            web_url: file.web_url.clone(),
            destination: file.destination.clone(),
            sha1: file.sha1.clone(),
            fingerprint: file.fingerprint,
            size: file.size,
        }
    }
}

impl From<BlockedFileDto> for BlockedFile {
    fn from(file: BlockedFileDto) -> Self {
        Self {
            project_id: file.project_id,
            file_id: file.file_id,
            file_name: file.file_name,
            web_url: file.web_url,
            destination: file.destination,
            sha1: file.sha1,
            fingerprint: file.fingerprint,
            size: file.size,
        }
    }
}

/// 认领结果 DTO。
#[derive(Debug, Serialize)]
pub struct ClaimReportDto {
    pub claimed: Vec<ClaimedFileDto>,
    /// 没找到的文件 id，按入参顺序。
    pub missing: Vec<u32>,
}

/// 认领到的一个文件。
#[derive(Debug, Serialize)]
pub struct ClaimedFileDto {
    pub file_id: u32,
    /// 认领自哪个文件；之前已经认领过的给暂存位里的路径。
    pub source_path: String,
}

/// 平台整合包版本的清单摘要 DTO。
#[derive(Debug, Serialize)]
pub struct ModpackSummaryDto {
    pub format: PackFormat,
    pub name: String,
    pub version: Option<String>,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    /// 整合包文件本身的字节数。
    pub pack_bytes: u64,
    /// 导入时要另外下载的远程文件数，与 `remote_bytes` 同一批文件：落点被覆盖层盖住的不算。
    pub remote_files: usize,
    /// 导入后落进 mods/ 的 Mod 数，与本地预览同一口径；CurseForge 的远程文件按工程大类认。
    pub mod_files: usize,
    /// 导入要下载的远程文件总字节数，落点被覆盖层盖住的不算；平台没给齐每个文件的大小时为 `null`。
    pub remote_bytes: Option<u64>,
    pub override_files: usize,
    pub override_bytes: u64,
    /// 覆盖层里随包自带的全部 jar，与本地预览同一口径。
    pub bundled_jars: Vec<BundledJarDto>,
}

/// 平台整合包某个版本的清单摘要（Mod 数、要下载的字节）。只按范围读包末尾的目录与清单条目，
/// 不下载整包；服务器不支持范围读取、包不是可读的 zip 或缺清单时报 `remote_pack_unreadable`，
/// 清单用了解不开的压缩方式时报 `modpack_unsupported_compression`。
/// CurseForge 另问批量文件与批量工程两个接口，没配 API key 时报 CurseForge 源被禁用的同一个错误。
/// 整合包文件本身不允许启动器直接下载时，认领过就读暂存副本，没认领过报 `distribution_blocked`，
/// detail.files 里只有这个包。
#[tauri::command]
pub async fn summarize_platform_modpack(
    platform: String,
    project_id: String,
    version_id: String,
    facade: State<'_, Facade>,
) -> Result<ModpackSummaryDto, CommandError> {
    let platform = parse_platform(&platform)?;
    let project_id = non_blank("project_id", &project_id)?;
    let version_id = non_blank("version_id", &version_id)?;
    let petalfall = facade.snapshot().await;
    Ok(summary_dto(
        petalfall
            .summarize_platform_modpack(platform, project_id, version_id)
            .await?,
    ))
}

fn summary_dto(summary: ModpackSummary) -> ModpackSummaryDto {
    ModpackSummaryDto {
        format: summary.format,
        name: summary.name,
        version: summary.version,
        minecraft: summary.minecraft,
        loader: summary.loader,
        pack_bytes: summary.pack_bytes,
        remote_files: summary.remote_files,
        mod_files: summary.mod_files,
        remote_bytes: summary.remote_bytes,
        override_files: summary.override_files,
        override_bytes: summary.override_bytes,
        bundled_jars: summary
            .bundled_jars
            .into_iter()
            .map(BundledJarDto::from)
            .collect(),
    }
}

/// 整合包实例在平台上有没有新版本。不占实例、不登记任务；当前版本被撤下或发布后被改过时
/// 记进实例的 `subscription.json`，此外不写文件。远程开关 `stop_source` 停用对应平台时报
/// `pack_updates_suspended`；命中吊销列表的候选版本不作为更新推荐。
/// 实例不存在报 `version_not_installed`；平台请求失败照常报错，网络层失败带 `detail.network`。
#[tauri::command]
pub async fn check_modpack_update(
    app: AppHandle,
    version_id: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<ModpackUpdateCheck, CommandError> {
    check_modpack_update_with(
        &facade,
        &revocations,
        &app.package_info().version,
        &version_id,
    )
    .await
}

pub(crate) async fn check_modpack_update_with(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    version_id: &str,
) -> Result<ModpackUpdateCheck, CommandError> {
    let version_id = non_blank("version_id", version_id)?;
    let petalfall = facade.snapshot().await;
    let binding = instance_platform_binding(&petalfall, version_id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_source_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;

    let mut check = petalfall.check_modpack_update(version_id).await?;
    if let (Some(list), Some((platform, project_id))) = (revocation_list.as_deref(), binding) {
        if let ModpackUpdateCheck::Checked {
            newer, other_line, ..
        } = &mut check
        {
            let project_revoked = list
                .projects
                .iter()
                .any(|entry| entry.platform == platform && entry.project_id == project_id);
            if project_revoked {
                *newer = None;
                *other_line = None;
            } else {
                if newer
                    .as_ref()
                    .is_some_and(|v| list.is_version_revoked(platform, &project_id, &v.version_id))
                {
                    *newer = None;
                }
                if other_line
                    .as_ref()
                    .is_some_and(|v| list.is_version_revoked(platform, &project_id, &v.version_id))
                {
                    *other_line = None;
                }
            }
        }
    }
    Ok(check)
}

/// 整合包导入结果 DTO。
#[derive(Debug, Serialize)]
pub struct ModpackInstallOutcomeDto {
    /// 新实例的版本 id（即实例名）。
    pub version_id: String,
    pub version_dir: String,
    pub modpack: InstanceModpack,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

/// 读本地整合包的清单与条目表，供导入前确认（不解压）。CurseForge 清单有远程文件时另问批量文件与
/// 批量工程两个接口来数 Mod、算下载量，没配 API key 时报 CurseForge 源被禁用的同一个错误。
#[tauri::command]
pub async fn preview_modpack(
    path: String,
    facade: State<'_, Facade>,
) -> Result<ModpackPreviewDto, CommandError> {
    preview_modpack_with(&facade, &path).await
}

pub(crate) async fn preview_modpack_with(
    facade: &Facade,
    path: &str,
) -> Result<ModpackPreviewDto, CommandError> {
    let path = non_blank("path", path)?;
    let petalfall = facade.snapshot().await;
    Ok(preview_dto(
        petalfall.preview_modpack_file(Path::new(path)).await?,
    ))
}

/// 长任务：把整合包导入为新实例。`name` 缺省用整合包自己的名字；`excluded_optional` 是取消勾选的
/// 可选文件（预览里的 `path`），缺省与空数组相同：前端旧任务日志里没有这个键，重试时原样传参。进度经
/// core-event 推送并带 `task_id`，可用 cancel_task 取消；失败或取消后不留半成品实例。
///
/// 实例名一定下来（平台整合包要先下载完才知道清单里的名字）就以「安装」占住，直到导入结束、半成品
/// 清理完：这期间启动、改名、删除这个实例都报 `instance_busy`，列表里它的 activity 为 installing。
/// 整合包要求的原版与加载器版本同时以 inherited 占住，启动、删除、改名、补全它们报 `instance_busy`
/// （detail.used_by 为实例名）；它们自己开着游戏时导入报 `instance_busy`（detail.id 为那个版本），这时写不动
/// 原版的 natives，加载器目录也不该被重写。
///
/// 清单与包里的文件在建实例目录之前就查：包里的文件落在实例自己的版本文件上报 `modpack_unsafe_path`
/// （detail.path），要装原版或加载器的那个版本目录名下已经有一个别的版本报 `modpack_base_occupied`
/// （detail.id、detail.inherited_by），出路都写在错误原文里。后一种占住名字之后还会再查一遍，那时游戏目录原本
/// 不在的话已经建出来了。
///
/// 动手之前先核对当前游戏目录的数据格式记号：目录被更新的落樱用过报 `game_dir_data_too_new`，记号读不懂报
/// `data_format_unreadable`，这时平台整合包不下载、平台接口不问。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn install_modpack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    source: ModpackSourceArg,
    name: Option<String>,
    excluded_optional: Option<Vec<String>>,
    expected_pack_hash: Option<String>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackInstallOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = install_modpack_with_hash(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        source,
        name.as_deref(),
        excluded_optional,
        expected_pack_hash,
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn install_modpack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    source: ModpackSourceArg,
    name: Option<&str>,
    excluded_optional: Option<Vec<String>>,
    events: &EventSink,
) -> Result<ModpackInstallOutcomeDto, CommandError> {
    install_modpack_with_hash(
        facade,
        tasks,
        locks,
        task_id,
        game_dir,
        source,
        name,
        excluded_optional,
        None,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_modpack_with_hash(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    source: ModpackSourceArg,
    name: Option<&str>,
    excluded_optional: Option<Vec<String>>,
    expected_pack_hash: Option<String>,
    events: &EventSink,
) -> Result<ModpackInstallOutcomeDto, CommandError> {
    // 先解析全部入参再登记任务：参数非法不该占用任务 id。是不是包里的可选文件要读了包才知道，由准备
    // 一步判（不是的报 invalid_argument）。
    let source = parse_source(source)?;
    let selection = parse_selection(excluded_optional, expected_pack_hash)?;
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    // 占用守卫与实例名放在导入的 future 之外：取消宽限期满时 run 会丢弃 future，实例名得一直占到下面
    // 按名字清理完半成品，否则清理前的空档里别的命令就能动这个目录。一起留着的还有「实例目录是不是这次导入
    // 建的」的记号：future 被丢弃之后只有它说得清名下的目录归谁。
    let reserved: Mutex<Option<(String, ChainGuard, InstanceDirCreated)>> = Mutex::new(None);
    let result = task
        .run(async {
            // 准备阶段不核对游戏目录：平台整合包要整个下载到缓存，CurseForge 的包还要问平台接口，到导入那一步才被拒
            // 就白下了一遍，每次重试都再下一遍。所以动手之前先核对；目录原本不在时照常往下，导入建好目录后自己补记号。
            petalfall.guard_game_dir(GuardMode::Use).await?;
            let prepared = petalfall
                .prepare_modpack(&source, name, &selection, Some(events))
                .await?;
            // 导入把原版与加载器装进它们的自然版本目录，导入出的实例继承前者、抄自后者；实例 JSON 要到它们都
            // 装完才写出来，删除与改名动手时的依赖检查扫不到，所以这里按将要写的 id 一并占住。
            let natural = prepared.natural_versions();
            let guard = match locks.acquire_with_bases(
                prepared.name(),
                InstanceActivity::Installing,
                &natural,
            ) {
                Ok(guard) => guard,
                Err(busy) => {
                    prepared.discard().await;
                    return Err(busy);
                }
            };
            // 准备阶段查重与占住之间，别的命令可能抢先建了同名实例：占住之后再查一遍，撞上就趁早报重名。
            // 这一遍只是为了早点报：它按目录列表比名字，看不出名字是另一个目录的别名，也挡不住之后才冒出来的
            // 目录，失败时删不删只看导入有没有建出目录。
            if let Err(taken) = petalfall.ensure_modpack_name_free(prepared.name()).await {
                prepared.discard().await;
                return Err(taken.into());
            }
            *reserved.lock().expect("整合包导入的占用槽锁已中毒") =
                Some((prepared.name().to_owned(), guard, prepared.dir_created()));
            Ok(petalfall
                .import_modpack(prepared, task_id, Some(events))
                .await?)
        })
        .await;
    match result {
        Ok(outcome) => {
            // 导入成功说明实例目录是这次建的；失败时半成品删掉了的由下面连选中一起清。
            // 占用守卫还留在 reserved 里，按导入所在的游戏目录清，理由同下面的清理。
            drop_namesake_pins(facade, petalfall.game_dir(), &outcome.version_id, task_id).await;
            Ok(outcome_dto(outcome))
        }
        Err(err) => {
            let import = reserved
                .lock()
                .expect("整合包导入的占用槽锁已中毒")
                .as_ref()
                .map(|(name, _, created)| (name.clone(), created.clone()));
            // 实例目录不是这次导入建的（还没走到建目录就失败了，或名下已经有别人的目录、建的时候撞上）：没有
            // 半成品要清，名下的目录与配置里对这个名字的引用都不动，discard_failed_import 返回假。
            // 占用守卫还留在 reserved 里：清配置时别的命令不能用这个名字新建实例，清掉的只会是旧引用。守卫按
            // 名字的字面比，挡不住名字的另一种写法，所以删目录不靠它，只认 created。
            if let Some((name, created)) = import {
                if discard_failed_import(&petalfall, &name, &created, task_id, &err).await {
                    forget_discarded_import(facade, petalfall.game_dir(), &name, task_id).await;
                }
            }
            Err(err)
        }
    }
}

/// 导入失败后按名字删掉半成品。导入自己的失败路径已经删过一次，这里兜住三种情况：取消宽限期满时
/// 导入的 future 被丢弃、清理代码没机会跑；实例目录建成了、未完成标记却没写下，导入自己不删；删目录
/// 失败（文件被杀毒软件等占用）。还是删不掉就把未完成标记落成这次导入的结局，列表里显示导入已经失败或
/// 取消，而不是一直停在进行中，用户可以自己删。清理的问题只记日志：返回给前端的仍是导入本身的错误，用户
/// 要看到的是导入为什么没成。
///
/// 这次导入没建出实例目录（`created` 没置位）时什么都不做：名下的目录不是这次建的，不删，也不改它的标记。
///
/// 返回要不要接着清配置里对这个名字的引用：这次导入建出过实例目录、现在已不在（这里删掉了，或导入自己删过了）
/// 为真；没建出目录的为假，引用是别人的；删不掉、改记结局的也为假，它还列在实例库里。
pub(crate) async fn discard_failed_import(
    petalfall: &Petalfall,
    name: &str,
    created: &InstanceDirCreated,
    task_id: &str,
    err: &CommandError,
) -> bool {
    let cleanup = match petalfall.discard_modpack_import(name, created).await {
        Ok(DiscardedImport::Removed) => {
            tracing::info!(task_id, name, "已删除导入未完成的实例");
            return true;
        }
        Ok(DiscardedImport::AlreadyGone) => return true,
        Ok(DiscardedImport::NotCreated) => return false,
        Err(cleanup) => cleanup,
    };
    tracing::error!(task_id, name, error = %cleanup, "删除导入未完成的实例失败，改为记下导入的结局");
    let settlement = if err.is_cancelled() {
        MarkerSettlement::Cancelled
    } else {
        MarkerSettlement::Failed(MarkerError {
            code: err.code.to_owned(),
            message: err.message.clone(),
        })
    };
    if let Err(settle) = petalfall
        .settle_modpack_import(name, task_id, settlement)
        .await
    {
        tracing::error!(task_id, name, error = %settle, "记录导入未完成标记失败");
    }
    false
}

/// 半成品已不在，去掉配置里对这个名字的引用（侧栏固定、当前选中、固定服务器记住的实例）。导入不会自动固定，这些
/// 引用是在启动器之外删掉的同名旧实例留下的，或是导入途中记下的；留着的话之后再建或再导入同名实例，它一出现就是
/// 已固定、已选中。core 的丢弃只处理文件：导入跑在门面快照上，配置只能在门面上改。
///
/// 按导入所在的游戏目录 `game_dir` 清：后端不拦导入途中切换当前目录，切走之后那个目录的固定与选中收在
/// `parked_directories` 里，当前目录里同名的引用是那边另一个实例的。[`Petalfall::forget_moved_instance`]
/// 正是按这个规则分开处理的。
///
/// 落盘失败只记日志，规则同 [`discard_failed_import`]：门面没换进改动，返回给前端的仍是导入本身的错误。
pub(crate) async fn forget_discarded_import(
    facade: &Facade,
    game_dir: &Path,
    name: &str,
    task_id: &str,
) {
    match facade
        .update_if_changed(|petalfall| petalfall.forget_moved_instance(name, game_dir))
        .await
    {
        Ok(true) => tracing::info!(task_id, name, "已从配置里去掉导入未完成的实例"),
        Ok(false) => {}
        Err(err) => tracing::error!(
            task_id,
            name,
            error = %petalfall_base::error_with_causes(&err),
            "导入未完成的实例已删掉，配置里对它的引用没能清掉"
        ),
    }
}

/// 启动时后台清一次平台整合包下载缓存的残留，不拦启动：导入时也会清，但用户之后不再导入的话，导入没成时留进
/// 重试位的包会一直占着缓存。清不掉 core 那边记日志。
pub fn sweep_pack_caches_in_background(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let petalfall = app.state::<Facade>().snapshot().await;
        petalfall.sweep_pack_caches().await;
    });
}

fn parse_selection(
    excluded: Option<Vec<String>>,
    expected_pack_hash: Option<String>,
) -> Result<ImportSelection, CommandError> {
    let excluded_optional = excluded
        .unwrap_or_default()
        .into_iter()
        .map(|path| {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                Err(CommandError::invalid_argument(
                    "excludedOptional 中有空路径",
                ))
            } else {
                Ok(trimmed.to_owned())
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let expected_pack_hash = match expected_pack_hash {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(CommandError::invalid_argument("expectedPackHash 不能为空"));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    Ok(ImportSelection {
        excluded_optional,
        expected_pack_hash,
    })
}

/// 从用户选的文件夹里认领手动下载好的受限文件（`files` 取自预览或 distribution_blocked 错误的清单），
/// 校验通过的复制进暂存位，之后的导入直接用。只看文件夹顶层；不联网、不占实例，不是长任务。
/// 文件夹不存在或不是文件夹报 io，detail.path 为所选文件夹。
#[tauri::command]
pub async fn claim_blocked_files(
    folder: String,
    files: Vec<BlockedFileDto>,
    facade: State<'_, Facade>,
) -> Result<ClaimReportDto, CommandError> {
    claim_blocked_files_with(&facade, &folder, files).await
}

pub(crate) async fn claim_blocked_files_with(
    facade: &Facade,
    folder: &str,
    files: Vec<BlockedFileDto>,
) -> Result<ClaimReportDto, CommandError> {
    let folder = non_blank("folder", folder)?;
    let files = validate_claim_files(files)?;
    let petalfall = facade.snapshot().await;
    Ok(claim_dto(
        petalfall
            .claim_blocked_files(Path::new(folder), &files)
            .await?,
    ))
}

/// 两条认领命令共用的清单校验：不能为空，文件名必须是单个文件名，file_id 不能重复（结果按 file_id 报告）。
fn validate_claim_files(files: Vec<BlockedFileDto>) -> Result<Vec<BlockedFile>, CommandError> {
    if files.is_empty() {
        return Err(CommandError::invalid_argument("files 不能为空"));
    }
    let mut seen = HashSet::with_capacity(files.len());
    for file in &files {
        if !is_safe_file_name(&file.file_name) {
            return Err(CommandError::invalid_argument(format!(
                "file_name 不是单个文件名：{}",
                file.file_name
            )));
        }
        if !seen.insert(file.file_id) {
            return Err(CommandError::invalid_argument(format!(
                "file_id 重复：{}",
                file.file_id
            )));
        }
    }
    Ok(files.into_iter().map(BlockedFile::from).collect())
}

fn claim_dto(report: ClaimReport) -> ClaimReportDto {
    ClaimReportDto {
        claimed: report
            .claimed
            .into_iter()
            .map(|claimed| ClaimedFileDto {
                file_id: claimed.file_id,
                source_path: claimed.source.display().to_string(),
            })
            .collect(),
        missing: report.missing,
    }
}

/// 系统的下载文件夹（Windows 上是 FOLDERID_Downloads），受限文件清单选文件夹时默认定位到这里。
#[tauri::command]
pub async fn downloads_folder(app: AppHandle) -> Result<String, CommandError> {
    downloads_folder_from(app.path().download_dir())
}

/// 「自动识别下载文件夹中的 CurseForge 文件」开着时，前端在手动下载清单打开期间定期调它。
/// 只看系统的下载文件夹、只认清单上的文件名与哈希，命中的复制进暂存位，出参同 claim_blocked_files。
/// 入参校验同 claim_blocked_files；设置关着报 invalid_argument，不读下载文件夹；找不到系统下载文件夹报 io。
#[tauri::command]
pub async fn claim_blocked_files_from_downloads(
    files: Vec<BlockedFileDto>,
    app: AppHandle,
    facade: State<'_, Facade>,
) -> Result<ClaimReportDto, CommandError> {
    claim_from_downloads_with(&facade, app.path().download_dir(), files).await
}

/// 顺序：校验入参，看设置，取下载文件夹，认领。`downloads` 是 `app.path().download_dir()` 的原始结果，测试直接传。
pub(crate) async fn claim_from_downloads_with(
    facade: &Facade,
    downloads: tauri::Result<PathBuf>,
    files: Vec<BlockedFileDto>,
) -> Result<ClaimReportDto, CommandError> {
    let files = validate_claim_files(files)?;
    let petalfall = facade.snapshot().await;
    if !petalfall.config().watch_downloads_for_curseforge_files {
        return Err(CommandError::invalid_argument(
            "未开启 watch_downloads_for_curseforge_files",
        ));
    }
    let downloads = downloads_dir_from(downloads)?;
    Ok(claim_dto(
        petalfall
            .claim_listed_from_downloads(&downloads, &files)
            .await?,
    ))
}

fn downloads_folder_from(resolved: tauri::Result<PathBuf>) -> Result<String, CommandError> {
    downloads_dir_from(resolved).map(|dir| dir.display().to_string())
}

/// 取不到时报 io；认领与打开文件夹直接用路径本身，不经显示用的字符串转一道。
pub(crate) fn downloads_dir_from(
    resolved: tauri::Result<PathBuf>,
) -> Result<PathBuf, CommandError> {
    resolved.map_err(|err| {
        CommandError::new(code::IO, "未找到系统的下载文件夹")
            .with_detail(serde_json::json!({ "causes": [err.to_string()] }))
    })
}

fn parse_source(source: ModpackSourceArg) -> Result<ModpackSource, CommandError> {
    match source {
        ModpackSourceArg::Platform {
            platform,
            project_id,
            version_id,
        } => Ok(ModpackSource::Platform {
            platform: parse_platform(&platform)?,
            project_id: non_blank("project_id", &project_id)?.to_owned(),
            version_id: non_blank("version_id", &version_id)?.to_owned(),
        }),
        ModpackSourceArg::File { path } => Ok(ModpackSource::File {
            path: PathBuf::from(non_blank("path", &path)?),
        }),
    }
}

fn non_blank<'a>(field: &str, value: &'a str) -> Result<&'a str, CommandError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CommandError::invalid_argument(format!("{field} 不能为空")));
    }
    Ok(trimmed)
}

fn preview_dto(preview: ModpackPreview) -> ModpackPreviewDto {
    ModpackPreviewDto {
        format: preview.format,
        name: preview.name,
        version: preview.version,
        summary: preview.summary,
        author: preview.author,
        minecraft: preview.minecraft,
        loader: preview.loader,
        remote_files: preview.remote_files,
        mod_files: preview.mod_files,
        remote_bytes: preview.remote_bytes,
        override_files: preview.override_files,
        override_bytes: preview.override_bytes,
        mods: preview.mods.into_iter().map(PackModDto::from).collect(),
        optional_extras: preview
            .optional_extras
            .into_iter()
            .map(PackModDto::from)
            .collect(),
        bundled_jars: preview
            .bundled_jars
            .into_iter()
            .map(BundledJarDto::from)
            .collect(),
        blocked_files: preview
            .blocked_files
            .iter()
            .map(BlockedFileDto::from)
            .collect(),
        left_out: preview.left_out,
    }
}

fn outcome_dto(outcome: ModpackInstallOutcome) -> ModpackInstallOutcomeDto {
    ModpackInstallOutcomeDto {
        version_id: outcome.version_id,
        version_dir: outcome.version_dir.display().to_string(),
        modpack: outcome.modpack,
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

// ---------------------------------------------------------------- 导出整合包

/// 整合包名称的最大字符数：Modrinth 上整合包名的常见长度上限，界面输入框同一限制。
const EXPORT_NAME_MAX_CHARS: usize = 64;
/// 整合包版本号的最大字符数。
const EXPORT_VERSION_MAX_CHARS: usize = 32;
/// 简介的最大字符数。
const EXPORT_SUMMARY_MAX_CHARS: usize = 256;

/// 导出预览 DTO。
#[derive(Debug, Serialize)]
pub struct ModpackExportPreviewDto {
    pub name: String,
    pub version: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub indexed: Vec<ExportIndexedModDto>,
    pub bundled: Vec<ExportBundledModDto>,
    pub disabled: Vec<ExportBundledModDto>,
    pub extras: Vec<ExportExtraStatDto>,
    pub mod_skipped: Vec<String>,
    pub disabled_skipped: Vec<String>,
}

/// 只写进索引的 Mod。
#[derive(Debug, Serialize)]
pub struct ExportIndexedModDto {
    pub file_name: String,
    pub path: String,
    pub size: u64,
    pub project_id: String,
    pub version_id: String,
    pub title: Option<String>,
    pub matched_by: ExportMatch,
}

/// 文件要打包进去的 Mod。
#[derive(Debug, Serialize)]
pub struct ExportBundledModDto {
    pub file_name: String,
    pub path: String,
    pub size: u64,
    pub reason: BundleReason,
}

/// 一个额外项的文件数与字节数。
#[derive(Debug, Serialize)]
pub struct ExportExtraStatDto {
    pub extra: ExportExtra,
    pub files: u64,
    pub bytes: u64,
    pub default_selected: bool,
    pub skipped: Vec<String>,
}

/// 导出结果 DTO。
#[derive(Debug, Serialize)]
pub struct ModpackExportOutcomeDto {
    pub path: String,
    pub name: String,
    pub version: String,
    pub bytes: u64,
    pub indexed_files: usize,
    pub override_files: usize,
    pub bundled_mods: Vec<String>,
    pub disabled_mods: usize,
    pub skipped: Vec<String>,
}

/// 前端传来的导出选项。嵌套对象的键与 DTO 一样用 snake_case；写错的键直接失败，不被悄悄忽略。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModpackExportOptionsArg {
    /// 保存对话框给出的绝对路径，扩展名必须是 .mrpack。
    pub destination: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub summary: Option<String>,
    /// 额外项的 serde 名。
    pub extras: Vec<String>,
    pub include_disabled: bool,
}

/// 导出前的预览：能不能导出、默认名称与版本、哪些 Mod 走索引、哪些要打包、各额外项的大小。
/// 只读，不占实例锁、不登记任务；要联网问 Modrinth。
#[tauri::command]
pub async fn preview_modpack_export(
    id: String,
    facade: State<'_, Facade>,
) -> Result<ModpackExportPreviewDto, CommandError> {
    preview_modpack_export_with(&facade, &id).await
}

pub(crate) async fn preview_modpack_export_with(
    facade: &Facade,
    id: &str,
) -> Result<ModpackExportPreviewDto, CommandError> {
    let id = export_id(id)?;
    let petalfall = facade.snapshot().await;
    Ok(export_preview_dto(
        petalfall.preview_modpack_export(id).await?,
    ))
}

/// 长任务：把实例导出为 `.mrpack`。进度经 core-event 推送并带 `task_id`，可用 cancel_task 取消；
/// 失败或取消时不留临时文件，已有的同名目标文件不动。
///
/// 导出期间实例以「改动中」占住：游戏照常运行、Mod 照常可改（读的是此刻的文件），改名、补全、
/// 删除报 `instance_busy`。勾了存档时存档要先安定下来：游戏启动中、运行中，备份或恢复进行中，共用
/// 这份存档的别的实例开着游戏时都报 `instance_busy`，导出期间也不能启动这个实例。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_modpack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    options: ModpackExportOptionsArg,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
    exports: State<'_, ExportedFiles>,
) -> Result<ModpackExportOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = export_modpack_with(
        &facade,
        &tasks,
        &locks,
        running.sessions(),
        &task_id,
        &game_dir,
        &id,
        options,
        events.sink(),
    )
    .await;
    events.finish().await;
    // 完成通知上的「打开所在文件夹」要定位它
    if let Ok(done) = &outcome {
        exports.record(Path::new(&done.path));
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn export_modpack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    task_id: &str,
    game_dir: &str,
    id: &str,
    options: ModpackExportOptionsArg,
    events: &EventSink,
) -> Result<ModpackExportOutcomeDto, CommandError> {
    // 参数在占锁、登记任务之前全部校验：非法调用不该占用任务 id。
    let id = export_id(id)?;
    let (destination, options) = parse_export_options(options).await?;
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let _guard = locks.acquire(id, InstanceActivity::Modifying)?;
    let includes_saves = options.extras.contains(&ExportExtra::Saves);
    // 勾了存档时记下「存档正被整份读走」，恢复存档与启动游戏要等它读完；先记下再查，与那两边先占后查对称，
    // 两边同时发起时至少有一方会被挡住。被拒时记录随返回撤销。
    let _reading = includes_saves.then(|| locks.read_saves(id));
    // 没勾存档的导出不碰 saves，与运行和备份都兼容。勾了就要等存档安定下来，否则包里是半截的。
    if includes_saves {
        ensure_saves_settled_for_reading(&snapshot, locks, sessions, id).await?;
    }
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    // 落点放在任务的 future 之外：取消宽限期满时 run 会丢弃 future，临时文件仍要在这里清掉。
    let target = ModpackExportTarget::new(destination);
    let result = task
        .run(async {
            Ok(petalfall
                .export_modpack(id, &options, &target, Some(events))
                .await?)
        })
        .await;
    match result {
        Ok(outcome) => Ok(export_outcome_dto(outcome)),
        Err(err) => {
            target.discard().await;
            Err(err)
        }
    }
}

fn invalid_export_field(field: &str, rule: &str, message: impl Into<String>) -> CommandError {
    CommandError::invalid_argument(message).with_detail(json!({ "field": field, "rule": rule }))
}

fn export_text_too_long(field: &str, label: &str, max: usize) -> CommandError {
    CommandError::invalid_argument(format!("{label}最多 {max} 个字符"))
        .with_detail(json!({ "field": field, "rule": "too_long", "max": max }))
}

fn export_id(id: &str) -> Result<&str, CommandError> {
    if id.trim().is_empty() {
        return Err(invalid_export_field("id", "empty", "实例 id 不能为空"));
    }
    Ok(id)
}

/// 名称与版本号：去掉首尾空白后非空、不超长、不含控制字符。
fn export_text(field: &str, label: &str, raw: &str, max: usize) -> Result<String, CommandError> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(invalid_export_field(
            field,
            "empty",
            format!("{label}不能为空"),
        ));
    }
    if value.chars().count() > max {
        return Err(export_text_too_long(field, label, max));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid_export_field(
            field,
            "control_char",
            format!("{label}不能含控制字符"),
        ));
    }
    Ok(value.to_owned())
}

async fn parse_export_options(
    options: ModpackExportOptionsArg,
) -> Result<(PathBuf, ModpackExportOptions), CommandError> {
    // 不叫 name：那是实例名，同名的 rule 在别的界面语言里要写成另一句。
    let name = export_text("pack_name", "名称", &options.name, EXPORT_NAME_MAX_CHARS)?;
    let version = export_text(
        "version",
        "版本号",
        &options.version,
        EXPORT_VERSION_MAX_CHARS,
    )?;
    let summary = match options.summary.as_deref().map(str::trim) {
        Some(summary) if summary.chars().count() > EXPORT_SUMMARY_MAX_CHARS => {
            return Err(export_text_too_long(
                "summary",
                "简介",
                EXPORT_SUMMARY_MAX_CHARS,
            ));
        }
        Some("") | None => None,
        Some(summary) => Some(summary.to_owned()),
    };
    let mut extras: Vec<ExportExtra> = Vec::with_capacity(options.extras.len());
    for raw in &options.extras {
        let Some(extra) = ExportExtra::parse(raw) else {
            return Err(
                CommandError::invalid_argument(format!("无法识别的打包项 {raw}"))
                    .with_detail(json!({ "field": "extras", "rule": "unknown", "value": raw })),
            );
        };
        if !extras.contains(&extra) {
            extras.push(extra);
        }
    }
    let destination = export_destination(&options.destination).await?;
    Ok((
        destination,
        ModpackExportOptions {
            name,
            version,
            summary,
            extras,
            include_disabled: options.include_disabled,
        },
    ))
}

/// 目标路径来自系统保存对话框，这里仍按不可信输入校验：绝对路径、扩展名 .mrpack、父目录存在、
/// 自身不是已有的目录。
async fn export_destination(raw: &str) -> Result<PathBuf, CommandError> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(invalid_export_field(
            "destination",
            "relative",
            "导出位置必须是完整路径",
        ));
    }
    let is_mrpack = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mrpack"));
    if !is_mrpack {
        return Err(invalid_export_field(
            "destination",
            "extension",
            "导出的文件扩展名必须是 .mrpack",
        ));
    }
    let parent_is_dir = match path.parent() {
        Some(parent) => tokio::fs::metadata(parent)
            .await
            .is_ok_and(|meta| meta.is_dir()),
        None => false,
    };
    if !parent_is_dir {
        return Err(invalid_export_field(
            "destination",
            "parent_missing",
            "导出位置所在的文件夹不存在",
        ));
    }
    if tokio::fs::metadata(&path)
        .await
        .is_ok_and(|meta| meta.is_dir())
    {
        return Err(invalid_export_field(
            "destination",
            "is_directory",
            "导出位置是一个已有的文件夹",
        ));
    }
    Ok(path)
}

fn export_preview_dto(preview: ModpackExportPreview) -> ModpackExportPreviewDto {
    let bundled = |m: ExportBundledMod| ExportBundledModDto {
        file_name: m.file_name,
        path: m.path,
        size: m.size,
        reason: m.reason,
    };
    ModpackExportPreviewDto {
        name: preview.name,
        version: preview.version,
        minecraft: preview.minecraft,
        loader: preview.loader,
        indexed: preview
            .indexed
            .into_iter()
            .map(|m| ExportIndexedModDto {
                file_name: m.file_name,
                path: m.path,
                size: m.size,
                project_id: m.project_id,
                version_id: m.version_id,
                title: m.title,
                matched_by: m.matched_by,
            })
            .collect(),
        bundled: preview.bundled.into_iter().map(bundled).collect(),
        disabled: preview.disabled.into_iter().map(bundled).collect(),
        extras: preview
            .extras
            .into_iter()
            .map(|s| ExportExtraStatDto {
                extra: s.extra,
                files: s.files,
                bytes: s.bytes,
                default_selected: s.default_selected,
                skipped: s.skipped,
            })
            .collect(),
        mod_skipped: preview.mod_skipped,
        disabled_skipped: preview.disabled_skipped,
    }
}

fn export_outcome_dto(outcome: ModpackExportOutcome) -> ModpackExportOutcomeDto {
    ModpackExportOutcomeDto {
        path: outcome.path.display().to_string(),
        name: outcome.name,
        version: outcome.version,
        bytes: outcome.bytes,
        indexed_files: outcome.indexed_files,
        override_files: outcome.override_files,
        bundled_mods: outcome.bundled_mods,
        disabled_mods: outcome.disabled_mods,
        skipped: outcome.skipped,
    }
}

#[cfg(test)]
mod tests;
