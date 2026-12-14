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

/// 取不到时报 io；认领直接用路径本身，不经显示用的字符串转一道。
fn downloads_dir_from(resolved: tauri::Result<PathBuf>) -> Result<PathBuf, CommandError> {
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
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    use petalfall_core::{
        ConfigStore, CoreEvent, DownloadSourcePolicy, ParkedDirectory, Petalfall, PetalfallConfig,
        Platform,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};

    fn facade_in(dir: &Path, base: &str) -> Facade {
        let config = PetalfallConfig {
            game_directory: Some(dir.join(".minecraft")),
            download_source: DownloadSourcePolicy::OfficialFirst,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
            .unwrap()
            .with_platform_bases(base, base);
        Facade::new(petalfall)
    }

    fn file(path: &str) -> ModpackSourceArg {
        ModpackSourceArg::File {
            path: path.to_owned(),
        }
    }

    #[test]
    fn source_arguments_deserialize_from_tagged_objects() {
        let platform: ModpackSourceArg = serde_json::from_value(serde_json::json!({
            "kind": "platform", "platform": "curseforge", "project_id": "394468", "version_id": "5000"
        }))
        .unwrap();
        assert_eq!(
            parse_source(platform).unwrap(),
            ModpackSource::Platform {
                platform: Platform::CurseForge,
                project_id: "394468".into(),
                version_id: "5000".into(),
            }
        );
        let local: ModpackSourceArg =
            serde_json::from_value(serde_json::json!({"kind": "file", "path": " D:/包.mrpack "}))
                .unwrap();
        assert_eq!(
            parse_source(local).unwrap(),
            ModpackSource::File {
                path: PathBuf::from("D:/包.mrpack")
            }
        );
        assert!(serde_json::from_value::<ModpackSourceArg>(
            serde_json::json!({"kind": "url", "url": "https://x"})
        )
        .is_err());

        for bad in [
            ModpackSourceArg::Platform {
                platform: "curse_forge".into(),
                project_id: "1".into(),
                version_id: "2".into(),
            },
            ModpackSourceArg::Platform {
                platform: "modrinth".into(),
                project_id: " ".into(),
                version_id: "2".into(),
            },
            file(""),
        ] {
            assert_eq!(parse_source(bad).unwrap_err().code, code::INVALID_ARGUMENT);
        }
    }

    /// 平台摘要 DTO 把随包自带的 jar 原样按 snake_case 出线，顺序不变。
    #[test]
    fn summary_dto_carries_bundled_jars_on_the_wire() {
        let summary = ModpackSummary {
            format: PackFormat::Modrinth,
            name: "带 jar".into(),
            version: None,
            minecraft: "1.21.1".into(),
            loader: None,
            pack_bytes: 100,
            remote_files: 0,
            mod_files: 1,
            remote_bytes: Some(0),
            override_files: 2,
            override_bytes: 5,
            bundled_jars: vec![
                BundledJar {
                    path: "config/b.JAR".into(),
                    size: 2,
                    loaded: false,
                },
                BundledJar {
                    path: "mods/a.jar".into(),
                    size: 3,
                    loaded: true,
                },
            ],
        };
        let wire = serde_json::to_value(summary_dto(summary)).unwrap();
        assert_eq!(
            wire["bundled_jars"],
            serde_json::json!([
                {"path": "config/b.JAR", "size": 2, "loaded": false},
                {"path": "mods/a.jar", "size": 3, "loaded": true},
            ])
        );
    }

    #[tokio::test]
    async fn bad_arguments_are_rejected_before_registering() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let err = install_modpack_with(
            &facade,
            &registry,
            &InstanceLocks::default(),
            "mp",
            &current_game_dir(&facade).await,
            file("  "),
            None,
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert!(!registry.is_running("mp"));
    }

    /// 本地文件读不了或不是整合包时报对应的码与路径，任务随之注销。
    #[tokio::test]
    async fn unreadable_or_wrong_files_map_to_their_codes() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let missing = dir.path().join("不存在.mrpack");
        let err = install_modpack_with(
            &facade,
            &registry,
            &InstanceLocks::default(),
            "mp#1",
            &current_game_dir(&facade).await,
            file(&missing.display().to_string()),
            None,
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert_eq!(
            err.detail.unwrap()["path"],
            serde_json::json!(missing.display().to_string())
        );
        assert!(!registry.is_running("mp#1"));

        let jar = dir.path().join("mod.jar");
        std::fs::write(&jar, b"PK").unwrap();
        let err = preview_modpack_with(&facade, &jar.display().to_string())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::MODPACK_UNSUPPORTED_EXTENSION);

        let garbage = dir.path().join("坏.zip");
        std::fs::write(&garbage, b"not a zip").unwrap();
        let err = preview_modpack_with(&facade, &garbage.display().to_string())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::MODPACK_CORRUPT);
    }

    /// 导入失败后按实例名与这次导入建出目录的记号清掉半成品，不按标记里的任务 id 找。还没定下实例名就失败的导入
    /// 不碰游戏目录里的任何实例，哪怕别的目录带着同一个任务 id 的整合包标记。
    #[tokio::test]
    async fn import_failing_before_reserving_a_name_touches_no_instance() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let versions = dir.path().join(".minecraft").join("versions");
        let other = versions.join("别人的");
        petalfall_core::MarkerStore::for_version_dir(&other)
            .save(&petalfall_core::IncompleteMarker::pending(
                petalfall_core::IncompleteKind::Modpack {
                    task_id: "mp#2".to_owned(),
                },
                1,
            ))
            .await
            .unwrap();

        let missing = dir.path().join("missing.mrpack");
        let err = install_modpack_with(
            &facade,
            &registry,
            &InstanceLocks::default(),
            "mp#2",
            &current_game_dir(&facade).await,
            file(&missing.display().to_string()),
            None,
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert!(other.is_dir());
    }

    /// 系统盘上的临时目录：系统盘默认生成 8.3 短名，测试用的临时目录却常被指到不生成短名的数据盘上。
    /// 找不到系统的临时目录就用默认的。
    fn tempdir_on_the_system_drive() -> tempfile::TempDir {
        std::env::var_os("LOCALAPPDATA")
            .map(|local| PathBuf::from(local).join("Temp"))
            .filter(|temp| temp.is_dir())
            .and_then(|temp| tempfile::tempdir_in(temp).ok())
            .unwrap_or_else(|| tempfile::tempdir().unwrap())
    }

    /// 实例名是另一个实例的 8.3 短名：在生成短名的卷上（系统盘默认如此）`ALLTHE~1` 指向「All the Mods 10」，
    /// 按目录列表查重看不出来，建目录时才撞上。导入报重名，被别名指到的那个实例连同存档原样留着：失败清理只删
    /// 这次导入建出来的目录。配置里按这个名字记着的侧栏固定与当前选中也原样留着：它们指的是那个实例。
    ///
    /// 卷不生成短名时这个名字不指向任何目录，前提不成立，不测（用例照样记为通过）。不挑卷的是下面拿「Σ」造
    /// 撞名的那一条；不挑平台的是直接调清理的那一条，与 core 的
    /// `only_a_directory_the_import_created_is_ever_discarded`。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_named_after_another_instances_short_name_leaves_that_instance_alone() {
        let server = MockServer::start().await;
        let dir = tempdir_on_the_system_drive();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["ALLTHE~1".to_owned()],
                selected_version: Some("ALLTHE~1".to_owned()),
                ..PetalfallConfig::default()
            },
        );
        let versions = dir.path().join(".minecraft").join("versions");
        let level = versions
            .join("All the Mods 10")
            .join("saves")
            .join("世界")
            .join("level.dat");
        std::fs::create_dir_all(level.parent().unwrap()).unwrap();
        std::fs::write(&level, b"level").unwrap();
        if !versions.join("ALLTHE~1").is_dir() {
            eprintln!("这个卷不生成 8.3 短名，前提不成立，跳过");
            return;
        }

        let err = import_vanilla_as(&facade, dir.path(), "test", "ALLTHE~1")
            .await
            .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_NAME_INVALID);
        assert_eq!(err.detail.unwrap()["rule"], serde_json::json!("duplicate"));
        assert_eq!(std::fs::read(&level).unwrap(), b"level");
        assert_eq!(
            std::fs::read_dir(&versions)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ["All the Mods 10"]
        );
        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["ALLTHE~1"]);
        assert_eq!(config.selected_version.as_deref(), Some("ALLTHE~1"));
        assert!(saved_config(dir.path()).await.is_none(), "配置没变，不落盘");
    }

    /// 名下的目录不是这次导入建的：导入报重名之后，那个目录连同存档原样留着，配置里按这个名字记着的侧栏固定与
    /// 当前选中也不动。撞名的造法：查重按整串小写比，认不出「ΟΔΟΣ」与「ΟΔΟσ」是同一个名字，不分大小写的文件
    /// 系统却认，建目录时才撞上。文件系统区分大小写时它们是两个目录，前提不成立，不测。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_colliding_with_someone_elses_directory_leaves_its_pin_and_selection_alone() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["ΟΔΟσ".to_owned(), "生存".to_owned()],
                selected_version: Some("ΟΔΟσ".to_owned()),
                ..PetalfallConfig::default()
            },
        );
        let versions = dir.path().join(".minecraft").join("versions");
        let level = versions
            .join("ΟΔΟΣ")
            .join("saves")
            .join("世界")
            .join("level.dat");
        std::fs::create_dir_all(level.parent().unwrap()).unwrap();
        std::fs::write(&level, b"level").unwrap();
        if !versions.join("ΟΔΟσ").is_dir() {
            eprintln!("这个文件系统区分大小写，前提不成立，跳过");
            return;
        }

        let err = import_vanilla_as(&facade, dir.path(), "test", "ΟΔΟσ")
            .await
            .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_NAME_INVALID);
        assert_eq!(err.detail.unwrap()["rule"], serde_json::json!("duplicate"));
        assert_eq!(std::fs::read(&level).unwrap(), b"level");
        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["ΟΔΟσ", "生存"]);
        assert_eq!(config.selected_version.as_deref(), Some("ΟΔΟσ"));
        assert!(saved_config(dir.path()).await.is_none(), "配置没变，不落盘");
    }

    /// 这次导入没建出实例目录时，失败清理什么都不做，返回假：名下那个目录是别人的，不删，它的未完成标记也不改，
    /// 调用方不去清配置里对这个名字的引用。
    #[tokio::test]
    async fn cleanup_after_an_import_that_created_no_directory_touches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let petalfall = facade.snapshot().await;
        let theirs = dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("别人的");
        let marker = petalfall_core::MarkerStore::for_version_dir(&theirs);
        marker
            .save(&petalfall_core::IncompleteMarker::pending(
                petalfall_core::IncompleteKind::Modpack {
                    task_id: "mp#theirs".to_owned(),
                },
                1,
            ))
            .await
            .unwrap();
        let before = std::fs::read(marker.path()).unwrap();
        let err = CommandError::invalid_argument("导入没成");

        let not_created = InstanceDirCreated::default();
        assert!(!discard_failed_import(&petalfall, "别人的", &not_created, "mp#1", &err).await);
        assert_eq!(std::fs::read(marker.path()).unwrap(), before);
    }

    /// 只装原版 test、没有远程文件与覆盖文件的本地整合包。
    fn write_vanilla_pack(dest: &Path) {
        write_vanilla_pack_on(dest, "test");
    }

    /// 只装原版 `minecraft`、没有远程文件与覆盖文件的本地整合包。
    fn write_vanilla_pack_on(dest: &Path, minecraft: &str) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "测试包",
            "files": [], "dependencies": {"minecraft": minecraft}
        });
        writer.write_all(index.to_string().as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    /// 只装原版与 Fabric 0.15.0、没有远程文件与覆盖文件的本地整合包。
    fn write_fabric_pack(dest: &Path, minecraft: &str) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "Fabric 包",
            "files": [], "dependencies": {"minecraft": minecraft, "fabric-loader": "0.15.0"}
        });
        writer.write_all(index.to_string().as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    /// 预览 DTO 带上 mod_files（snake_case），数的是落进 mods/ 的远程文件加上覆盖层 mods/ 下的 .jar。
    #[tokio::test]
    async fn preview_reports_the_mod_count_under_its_wire_name() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let pack = dir.path().join("带 Mod.mrpack");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("modrinth.index.json", options).unwrap();
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "带 Mod",
            "dependencies": {"minecraft": "1.21.1"},
            "files": [{ "path": "mods/sodium.jar", "hashes": { "sha1": "a".repeat(40) },
                        "downloads": ["https://cdn.modrinth.com/sodium.jar"], "fileSize": 4096 }]
        });
        writer.write_all(index.to_string().as_bytes()).unwrap();
        for name in ["overrides/mods/extra.jar", "overrides/mods/notes.txt"] {
            writer.start_file(name, options).unwrap();
            writer.write_all(b"x").unwrap();
        }
        writer.finish().unwrap();

        let dto = preview_modpack_with(&facade, &pack.display().to_string())
            .await
            .unwrap();
        let wire = serde_json::to_value(&dto).unwrap();
        assert_eq!(wire["mod_files"], serde_json::json!(2));
        assert_eq!(wire["remote_bytes"], serde_json::json!(4096));
        assert_eq!(wire["override_files"], serde_json::json!(2));
    }

    /// 测试里走不到真正的删除：实例被占着时删除命令必须在动目录之前就拒绝。
    struct NeverDispose;

    impl petalfall_core::Disposer for NeverDispose {
        fn dispose(&self, dir: &Path) -> Result<(), petalfall_core::InstanceError> {
            panic!("导入中的实例不该被删除：{}", dir.display());
        }
    }

    /// 目标实例名正被别的事占着（例如同名改名进行中）时，导入在建目录前以 instance_busy 拒绝，
    /// 不留下实例目录，别人的占用原样保留。
    #[tokio::test]
    async fn import_into_a_busy_name_is_refused_before_creating_anything() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let _held = locks.acquire("撞名", InstanceActivity::Renaming).unwrap();

        let err = install_modpack_with(
            &facade,
            &registry,
            &locks,
            "mp-busy",
            &current_game_dir(&facade).await,
            file(&pack.display().to_string()),
            Some(" 撞名 "),
            None,
            &sink,
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail.unwrap()["activity"],
            serde_json::json!("renaming")
        );
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("撞名")
            .exists());
        assert!(!registry.is_running("mp-busy"));
        assert_eq!(locks.activity("撞名"), Some(InstanceActivity::Renaming));
    }

    /// 整合包要的原版自己开着游戏时，导入在建目录前以 instance_busy 拒绝，detail 说的是原版在运行：游戏映射着
    /// natives，放它过去的话写到 natives 才报 IO 错误，还要清理半成品。
    #[tokio::test]
    async fn import_onto_a_base_running_its_own_game_is_refused_before_creating_anything() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let _game = locks.acquire("test", InstanceActivity::Running).unwrap();

        let err = install_modpack_with(
            &facade,
            &registry,
            &locks,
            "mp-base-running",
            &current_game_dir(&facade).await,
            file(&pack.display().to_string()),
            Some("周末联机"),
            None,
            &sink,
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail.unwrap(),
            serde_json::json!({ "id": "test", "activity": "running" })
        );
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("周末联机")
            .exists());
        assert_eq!(locks.activity("周末联机"), None, "实例名的占用随之放开");
        assert_eq!(locks.activity("test"), Some(InstanceActivity::Running));
    }

    /// 整合包要的加载器版本自己开着游戏时同样在建目录前拒绝，detail 说的是它在运行：导入要重写这个目录。
    /// 已占到的实例名与原版随之放开。
    #[tokio::test]
    async fn import_onto_a_loader_version_running_its_own_game_is_refused_before_creating_anything()
    {
        const LOADER: &str = "fabric-loader-0.15.0-test";
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let pack = dir.path().join("fabric.mrpack");
        write_fabric_pack(&pack, "test");
        let _game = locks.acquire(LOADER, InstanceActivity::Running).unwrap();

        let err = install_modpack_with(
            &facade,
            &registry,
            &locks,
            "mp-loader-running",
            &current_game_dir(&facade).await,
            file(&pack.display().to_string()),
            Some("周末联机"),
            None,
            &sink,
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail.unwrap(),
            serde_json::json!({ "id": LOADER, "activity": "running" })
        );
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("周末联机")
            .exists());
        assert_eq!(locks.activity("周末联机"), None);
        assert_eq!(locks.activity("test"), None);
        assert_eq!(locks.activity(LOADER), Some(InstanceActivity::Running));
    }

    /// 导入进行中实例名一直以「安装」占着：列表里 activity 为 installing，删除与改名报 instance_busy，
    /// 目录不动；取消后半成品删掉，占用随之释放。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_holds_the_instance_name_until_it_is_cleaned_up() {
        use crate::commands::instances::{
            delete_instance_with, list_instances_with, rename_instance_with,
        };

        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        // 原版 JSON 迟迟不来：导入停在「实例目录已建好、游戏还没装完」的中途。
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"id":"test","type":"release","mainClass":"M"}"#)
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            game_directory: Some(dir.path().join(".minecraft")),
            download_source: DownloadSourcePolicy::OfficialFirst,
            version_list_source: DownloadSourcePolicy::OfficialFirst,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(
            config,
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap()
        .with_manifest_url(format!("{base}/manifest.json"))
        .with_platform_bases(&base, &base);
        let facade = std::sync::Arc::new(Facade::new(petalfall));
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let install = tokio::spawn({
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            let source = file(&pack.display().to_string());
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                install_modpack_with(
                    &f,
                    &r,
                    &l,
                    "mp-hold",
                    &current_game_dir(&f).await,
                    source,
                    Some("导入中"),
                    None,
                    &sink,
                )
                .await
            }
        });

        let instance = dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("导入中");
        let marker = petalfall_core::MarkerStore::for_version_dir(&instance)
            .path()
            .to_path_buf();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.is_file() {
            assert!(Instant::now() < deadline, "导入没有建出实例目录");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(locks.activity("导入中"), Some(InstanceActivity::Installing));
        let listed = list_instances_with(
            &facade,
            &locks,
            &crate::commands::instances::test_textures(),
        )
        .await
        .unwrap();
        let entry = listed.iter().find(|i| i.id == "导入中").unwrap();
        assert_eq!(entry.activity, Some(InstanceActivity::Installing));
        let err = delete_instance_with(&facade, &locks, "导入中", NeverDispose)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail.unwrap()["activity"],
            serde_json::json!("installing")
        );
        let err = rename_instance_with(&facade, &locks, "导入中", "改名")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert!(instance.is_dir());
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("改名")
            .exists());

        assert!(registry.cancel("mp-hold"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert!(!instance.exists(), "取消后半成品应删掉");
        assert_eq!(locks.activity("导入中"), None);
    }

    /// 版本清单只列原版 test，它的 JSON 迟迟不来：导入停在「实例目录已建好、游戏还没装完」的中途。
    async fn mount_stalled_vanilla(server: &MockServer) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"id":"test","type":"release","mainClass":"M"}"#)
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(server)
            .await;
    }

    /// 导入用的门面：游戏目录在 `dir/.minecraft`，版本清单走模拟端点，侧栏固定等其余配置取自 `config`。
    fn importing_facade(
        dir: &Path,
        server: &MockServer,
        config: PetalfallConfig,
    ) -> std::sync::Arc<Facade> {
        let config = PetalfallConfig {
            game_directory: Some(dir.join(".minecraft")),
            download_source: DownloadSourcePolicy::OfficialFirst,
            version_list_source: DownloadSourcePolicy::OfficialFirst,
            ..config
        };
        let petalfall = Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
            .unwrap()
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_platform_bases(server.uri(), server.uri());
        std::sync::Arc::new(Facade::new(petalfall))
    }

    /// 落盘的配置；一次都没写过时为 None。
    async fn saved_config(dir: &Path) -> Option<PetalfallConfig> {
        let path = dir.join("config.json");
        if !path.exists() {
            return None;
        }
        Some(ConfigStore::at(path).load().await.unwrap())
    }

    /// 导入一个只装原版 `minecraft` 的整合包，实例名 `name`。
    async fn import_vanilla_as(
        facade: &Facade,
        dir: &Path,
        minecraft: &str,
        name: &str,
    ) -> Result<ModpackInstallOutcomeDto, CommandError> {
        let pack = dir.join("pack.mrpack");
        write_vanilla_pack_on(&pack, minecraft);
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        install_modpack_with(
            facade,
            &TaskRegistry::default(),
            &InstanceLocks::default(),
            "mp-pins",
            &current_game_dir(facade).await,
            file(&pack.display().to_string()),
            Some(name),
            None,
            &sink,
        )
        .await
    }

    /// 在后台开始导入一个只装原版 test 的整合包（任务 id 为 `task_id`），等它建好实例目录 `name`。
    async fn start_stalled_import(
        facade: &std::sync::Arc<Facade>,
        registry: &std::sync::Arc<TaskRegistry>,
        dir: &Path,
        task_id: &'static str,
        name: &'static str,
    ) -> tokio::task::JoinHandle<Result<ModpackInstallOutcomeDto, CommandError>> {
        let pack = dir.join("pack.mrpack");
        write_vanilla_pack(&pack);
        let install = tokio::spawn({
            let (f, r) = (facade.clone(), registry.clone());
            let source = file(&pack.display().to_string());
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                install_modpack_with(
                    &f,
                    &r,
                    &InstanceLocks::default(),
                    task_id,
                    &current_game_dir(&f).await,
                    source,
                    Some(name),
                    None,
                    &sink,
                )
                .await
            }
        });
        let instance = dir.join(".minecraft").join("versions").join(name);
        let marker = petalfall_core::MarkerStore::for_version_dir(&instance);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.path().is_file() {
            assert!(Instant::now() < deadline, "导入没有建出实例目录");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        install
    }

    /// 配置里留着与导入同名的旧固定（同名实例早先在启动器之外删掉了），导入失败、半成品删掉后：门面与落盘的配置里
    /// 这个名字的固定与当前选中都去掉，别的固定原样留着。留着的话之后再建或再导入同名实例，它一出现就是已固定。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_import_forgets_the_old_pin_on_its_name() {
        let server = MockServer::start().await;
        mount_stalled_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["周末联机".to_owned(), "生存".to_owned()],
                selected_version: Some("周末联机".to_owned()),
                ..PetalfallConfig::default()
            },
        );

        // 清单里没有这个版本：实例目录建好之后装游戏失败。
        let err = import_vanilla_as(&facade, dir.path(), "no-such-version", "周末联机")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTALL_FAILED);
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("周末联机")
            .exists());

        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["生存"]);
        assert_eq!(config.selected_version, None);
        let saved = saved_config(dir.path()).await.expect("配置有变化，应落盘");
        assert_eq!(saved.sidebar_pins, ["生存"]);
        assert_eq!(saved.selected_version, None);
    }

    /// 配置里留着与导入同名的旧固定（同名实例早先在启动器之外删掉了），导入成功后：门面与落盘的配置里这个名字的固定去掉，
    /// 别的固定原样，当前选中不动。留着的话新导入的实例一出现就是已固定。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn successful_import_drops_the_old_pin_on_its_name_but_keeps_the_selection() {
        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"id":"test","type":"release","mainClass":"M"}"#),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["周末联机".to_owned(), "生存".to_owned()],
                selected_version: Some("周末联机".to_owned()),
                ..PetalfallConfig::default()
            },
        );

        let outcome = import_vanilla_as(&facade, dir.path(), "test", "周末联机")
            .await
            .unwrap();
        assert_eq!(outcome.version_id, "周末联机");
        assert!(dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("周末联机")
            .join("周末联机.json")
            .is_file());

        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["生存"]);
        assert_eq!(config.selected_version.as_deref(), Some("周末联机"));
        let saved = saved_config(dir.path()).await.expect("配置有变化，应落盘");
        assert_eq!(saved.sidebar_pins, ["生存"]);
        assert_eq!(saved.selected_version.as_deref(), Some("周末联机"));
    }

    /// 同上，导入在实例目录建好之后被取消。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_import_forgets_the_old_pin_on_its_name() {
        let server = MockServer::start().await;
        mount_stalled_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["生存".to_owned(), "导入中".to_owned()],
                ..PetalfallConfig::default()
            },
        );
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let install =
            start_stalled_import(&facade, &registry, dir.path(), "mp-pin", "导入中").await;

        assert!(registry.cancel("mp-pin"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("导入中")
            .exists());

        assert_eq!(facade.read().await.config().sidebar_pins, ["生存"]);
        let saved = saved_config(dir.path()).await.expect("固定有变化，应落盘");
        assert_eq!(saved.sidebar_pins, ["生存"]);
    }

    /// 名字本来就不在配置里：导入失败后配置不动，也不落盘。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_import_of_an_unpinned_name_leaves_the_config_alone() {
        let server = MockServer::start().await;
        mount_stalled_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["生存".to_owned()],
                selected_version: Some("生存".to_owned()),
                ..PetalfallConfig::default()
            },
        );

        let err = import_vanilla_as(&facade, dir.path(), "no-such-version", "周末联机")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTALL_FAILED);

        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["生存"]);
        assert_eq!(config.selected_version.as_deref(), Some("生存"));
        assert!(
            saved_config(dir.path()).await.is_none(),
            "配置没有变化，不该落盘"
        );
    }

    /// 去掉旧固定时配置落不了盘（配置文件的位置被同名文件夹占着）：返回给前端的仍是导入本身的错误，门面不换进
    /// 没存上的改动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_import_whose_pin_cannot_be_saved_still_reports_the_import_error() {
        let server = MockServer::start().await;
        mount_stalled_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("config.json")).unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["周末联机".to_owned(), "生存".to_owned()],
                ..PetalfallConfig::default()
            },
        );

        let err = import_vanilla_as(&facade, dir.path(), "no-such-version", "周末联机")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTALL_FAILED);
        assert_eq!(
            facade.read().await.config().sidebar_pins,
            ["周末联机", "生存"]
        );
        assert!(dir.path().join("config.json").is_dir());
    }

    /// 导入途中切换了当前游戏目录（后端不拦）：只清导入所在目录收起来的那份固定，切过去的目录里同名的固定是那边
    /// 另一个实例的，原样留着。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_cancelled_after_switching_directories_forgets_only_its_own_directory_pin() {
        let server = MockServer::start().await;
        mount_stalled_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("另一个目录");
        std::fs::create_dir_all(other.join("versions").join("导入中")).unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["导入中".to_owned(), "生存".to_owned()],
                parked_directories: vec![ParkedDirectory {
                    path: other.clone(),
                    sidebar_pins: vec!["导入中".to_owned()],
                    selected_version: Some("导入中".to_owned()),
                }],
                ..PetalfallConfig::default()
            },
        );
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let install =
            start_stalled_import(&facade, &registry, dir.path(), "mp-switch", "导入中").await;
        crate::commands::config::set_game_directory_with(&facade, &other.display().to_string())
            .await
            .unwrap();

        assert!(registry.cancel("mp-switch"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);

        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["导入中"], "切过去的目录里的固定不动");
        assert_eq!(config.selected_version.as_deref(), Some("导入中"));
        let parked = [ParkedDirectory {
            path: dir.path().join(".minecraft"),
            sidebar_pins: vec!["生存".to_owned()],
            selected_version: None,
        }];
        assert_eq!(config.parked_directories, parked);
        let saved = saved_config(dir.path()).await.unwrap();
        assert_eq!(saved.sidebar_pins, ["导入中"]);
        assert_eq!(saved.parked_directories, parked);
    }

    /// 导入一个 Fabric 1.20.1 整合包：实例 JSON 还没写出来（原版还在下载）时，盘上已有的原版 1.20.1 与加载器
    /// 版本目录就以「被使用」占着，删除、改名、补全它们都以 instance_busy 拒绝，detail 指出正在用它们的实例；
    /// 另一个用同一加载器的整合包照常导入，两边都只是往这些目录里写同样的东西。导入结束（这里是取消）后放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn importing_a_fabric_pack_holds_its_natural_versions_until_the_import_ends() {
        use crate::commands::instances::{
            delete_instance_with, list_instances_with, rename_instance_with, repair_instance_with,
        };
        const LOADER: &str = "fabric-loader-0.15.0-1.20.1";

        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"1.20.1","snapshot":"1.20.1"}},
                    "versions":[{{"id":"1.20.1","type":"release","url":"{base}/1.20.1.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/1.20.1.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"id":"1.20.1","type":"release","mainClass":"M"}"#)
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            game_directory: Some(dir.path().join(".minecraft")),
            download_source: DownloadSourcePolicy::OfficialFirst,
            version_list_source: DownloadSourcePolicy::OfficialFirst,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(
            config,
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap()
        .with_manifest_url(format!("{base}/manifest.json"))
        .with_platform_bases(&base, &base);
        let facade = std::sync::Arc::new(Facade::new(petalfall));
        // 用户手里已有的原版与加载器版本：导入把它们装进这两个自然版本目录，导入出的实例继承前者、照抄后者的
        // 版本 JSON。
        let versions = dir.path().join(".minecraft").join("versions");
        for (id, json) in [
            (
                "1.20.1",
                r#"{"id":"1.20.1","type":"release","mainClass":"M"}"#,
            ),
            (
                LOADER,
                r#"{"id":"fabric-loader-0.15.0-1.20.1","inheritsFrom":"1.20.1","mainClass":"Knot"}"#,
            ),
        ] {
            std::fs::create_dir_all(versions.join(id)).unwrap();
            std::fs::write(versions.join(id).join(format!("{id}.json")), json).unwrap();
        }
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let pack = dir.path().join("fabric.mrpack");
        write_fabric_pack(&pack, "1.20.1");
        let spawn_import = |task: &'static str, name: &'static str| {
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            let source = file(&pack.display().to_string());
            tokio::spawn(async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                install_modpack_with(
                    &f,
                    &r,
                    &l,
                    task,
                    &current_game_dir(&f).await,
                    source,
                    Some(name),
                    None,
                    &sink,
                )
                .await
            })
        };
        let wait_for_dir = |name: &str| {
            let marker = petalfall_core::MarkerStore::for_version_dir(&versions.join(name))
                .path()
                .to_path_buf();
            async move {
                let deadline = Instant::now() + Duration::from_secs(10);
                while !marker.is_file() {
                    assert!(Instant::now() < deadline, "导入没有建出实例目录");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        };
        let install = spawn_import("mp-base", "导入中");
        wait_for_dir("导入中").await;

        let listed = list_instances_with(
            &facade,
            &locks,
            &crate::commands::instances::test_textures(),
        )
        .await
        .unwrap();
        for (id, new_name) in [("1.20.1", "原版"), (LOADER, "加载器")] {
            let in_use =
                serde_json::json!({ "id": id, "activity": "inherited", "used_by": "导入中" });
            assert_eq!(locks.activity(id), Some(InstanceActivity::Inherited));
            let entry = listed.iter().find(|i| i.id == id).unwrap();
            assert_eq!(entry.activity, Some(InstanceActivity::Inherited));
            assert_eq!(entry.used_by.as_deref(), Some("导入中"));
            let err = delete_instance_with(&facade, &locks, id, NeverDispose)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert_eq!(err.detail.unwrap(), in_use);
            let err = rename_instance_with(&facade, &locks, id, new_name)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert_eq!(err.detail.unwrap(), in_use);
            let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
            let err = repair_instance_with(
                &facade,
                &registry,
                &locks,
                "r-base",
                &current_game_dir(&facade).await,
                id,
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY);
            assert_eq!(err.detail.unwrap(), in_use);
            assert!(!registry.is_running("r-base"));
            assert!(versions.join(id).join(format!("{id}.json")).is_file());
        }

        let second = spawn_import("mp-same-loader", "同加载器");
        wait_for_dir("同加载器").await;

        assert!(registry.cancel("mp-base"));
        assert!(registry.cancel("mp-same-loader"));
        for import in [install, second] {
            let err = import.await.unwrap().unwrap_err();
            assert_eq!(err.code, code::CANCELLED);
        }
        assert_eq!(locks.activity("1.20.1"), None, "导入结束后基底放开");
        assert_eq!(locks.activity(LOADER), None, "导入结束后加载器版本放开");
        assert_eq!(locks.activity("导入中"), None);
    }

    /// 半成品里有删不掉的文件（见 [`Undeletable`]）：导入照样以取消返回、放开实例名，未完成标记落成「已取消」
    /// 而不是一直停在进行中；它还列在实例库里，配置里对它的固定也留着；占用解除后能正常删除。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn undeletable_half_import_is_settled_instead_of_left_pending() {
        use crate::commands::instances::{delete_instance_with, list_instances_with};

        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"id":"test","type":"release","mainClass":"M"}"#)
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            game_directory: Some(dir.path().join(".minecraft")),
            download_source: DownloadSourcePolicy::OfficialFirst,
            version_list_source: DownloadSourcePolicy::OfficialFirst,
            sidebar_pins: vec!["删不掉".to_owned()],
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(
            config,
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap()
        .with_manifest_url(format!("{base}/manifest.json"))
        .with_platform_bases(&base, &base);
        let facade = std::sync::Arc::new(Facade::new(petalfall));
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let install = tokio::spawn({
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            let source = file(&pack.display().to_string());
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                install_modpack_with(
                    &f,
                    &r,
                    &l,
                    "mp-locked",
                    &current_game_dir(&f).await,
                    source,
                    Some("删不掉"),
                    None,
                    &sink,
                )
                .await
            }
        });
        let instance = dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("删不掉");
        let marker = petalfall_core::MarkerStore::for_version_dir(&instance);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.path().is_file() {
            assert!(Instant::now() < deadline, "导入没有建出实例目录");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let held = Undeletable::plant(&instance);

        assert!(registry.cancel("mp-locked"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert!(instance.is_dir(), "文件被占着，半成品还在");
        assert_eq!(locks.activity("删不掉"), None, "导入结束后实例名放开");
        let listed = list_instances_with(
            &facade,
            &locks,
            &crate::commands::instances::test_textures(),
        )
        .await
        .unwrap();
        let entry = listed.iter().find(|i| i.id == "删不掉").unwrap();
        let incomplete = entry.incomplete.as_ref().expect("应带未完成标记");
        assert_eq!(incomplete.kind, "modpack");
        assert_eq!(incomplete.outcome, "cancelled");
        assert_eq!(facade.read().await.config().sidebar_pins, ["删不掉"]);
        assert!(saved_config(dir.path()).await.is_none());

        held.release();
        let deleted = delete_instance_with(&facade, &locks, "删不掉", RemoveDir)
            .await
            .unwrap();
        assert!(deleted.existed);
        assert!(!instance.exists());
    }

    /// 导入自己没删掉半成品（取消后清理时有文件删不掉），随后又删得掉了：这里接着删掉半成品，并去掉配置里对这个名字的
    /// 固定、当前选中与固定服务器记住的实例。导入的清理失败时 core 记一条错误日志，借它在这里动手之前放开占用，
    /// 不靠等时间凑先后。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn half_import_the_import_left_behind_is_deleted_here_and_forgotten() {
        use tracing::instrument::WithSubscriber;
        use tracing_subscriber::layer::SubscriberExt;

        let server = MockServer::start().await;
        mount_stalled_vanilla(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(
            dir.path(),
            &server,
            PetalfallConfig {
                sidebar_pins: vec!["生存".to_owned(), "导入中".to_owned()],
                selected_version: Some("导入中".to_owned()),
                pinned_servers: vec![petalfall_core::PinnedServer {
                    name: "晨星".to_owned(),
                    address: "play.example".to_owned(),
                    instance: Some("导入中".to_owned()),
                }],
                ..PetalfallConfig::default()
            },
        );
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let instance = dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("导入中");
        let release = ReleaseOnCleanupError::new(&instance);
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let install = tokio::spawn({
            let (f, r) = (facade.clone(), registry.clone());
            let source = file(&pack.display().to_string());
            let subscriber = tracing_subscriber::registry().with(release.clone());
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                install_modpack_with(
                    &f,
                    &r,
                    &InstanceLocks::default(),
                    "mp-late",
                    &current_game_dir(&f).await,
                    source,
                    Some("导入中"),
                    None,
                    &sink,
                )
                .await
            }
            .with_subscriber(subscriber)
        });
        let marker = petalfall_core::MarkerStore::for_version_dir(&instance);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.path().is_file() {
            assert!(Instant::now() < deadline, "导入没有建出实例目录");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        release.hold(Undeletable::plant(&instance));

        assert!(registry.cancel("mp-late"));
        let err = install.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert_eq!(
            release.dir_at_release(),
            Some(true),
            "导入自己的清理应先失败，那时半成品还在"
        );
        assert!(!instance.exists(), "占用解除后这里应删掉半成品");

        let config = facade.read().await.config().clone();
        assert_eq!(config.sidebar_pins, ["生存"]);
        assert_eq!(config.selected_version, None);
        assert_eq!(config.pinned_servers[0].instance, None);
        let saved = saved_config(dir.path()).await.expect("配置有变化，应落盘");
        assert_eq!(saved.sidebar_pins, ["生存"]);
        assert_eq!(saved.selected_version, None);
        assert_eq!(saved.pinned_servers[0].instance, None);
    }

    /// 导入自己清理半成品失败时（core 记的那条错误日志）放开测试造的删不掉的文件，并记下半成品那一刻还在不在。
    #[derive(Clone)]
    struct ReleaseOnCleanupError {
        dir: PathBuf,
        held: std::sync::Arc<Mutex<Option<Undeletable>>>,
        dir_at_release: std::sync::Arc<Mutex<Option<bool>>>,
    }

    impl ReleaseOnCleanupError {
        fn new(dir: &Path) -> Self {
            // 先过收日志的闸门（见 crate::tests::Captured::new）：只登记了这一个调度器时，并行的用例先在别的线程走到
            // core 那条错误日志，它就被全局缓存成不启用，这里收不到、占用一直不放。
            crate::tests::Captured::new();
            Self {
                dir: dir.to_path_buf(),
                held: std::sync::Arc::default(),
                dir_at_release: std::sync::Arc::default(),
            }
        }

        fn hold(&self, held: Undeletable) {
            *self.held.lock().unwrap() = Some(held);
        }

        fn dir_at_release(&self) -> Option<bool> {
            *self.dir_at_release.lock().unwrap()
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ReleaseOnCleanupError {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let meta = event.metadata();
            if *meta.level() != tracing::Level::ERROR || meta.target() != "petalfall_core::modpack"
            {
                return;
            }
            if let Some(held) = self.held.lock().unwrap().take() {
                held.release();
                *self.dir_at_release.lock().unwrap() = Some(self.dir.is_dir());
            }
        }
    }

    /// 实例目录里一个删不掉的文件，[`Undeletable::release`] 之后才删得掉。Windows 上用不许别人删除的打开方式占着它；
    /// Unix 上打开着的文件挡不住删除，改把它放进去掉了写权限的子目录。
    struct Undeletable {
        #[cfg(windows)]
        file: std::fs::File,
        #[cfg(unix)]
        dir: PathBuf,
    }

    impl Undeletable {
        #[cfg(windows)]
        fn plant(instance: &Path) -> Self {
            use std::os::windows::fs::OpenOptionsExt;
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .share_mode(0)
                .open(instance.join("占着.log"))
                .unwrap();
            Self { file }
        }

        #[cfg(unix)]
        fn plant(instance: &Path) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = instance.join("占着");
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("占着.log"), b"").unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            // root 不受目录权限约束，这样造不出删不掉的文件，用例的前提就不成立。
            assert!(
                std::fs::write(dir.join("探测"), b"").is_err(),
                "去掉写权限的目录里仍能建文件（以 root 运行？），造不出删不掉的半成品"
            );
            Self { dir }
        }

        #[cfg(windows)]
        fn release(self) {
            drop(self.file);
        }

        #[cfg(unix)]
        fn release(self) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// 测试里不往用户回收站塞东西：直接删掉。
    struct RemoveDir;

    impl petalfall_core::Disposer for RemoveDir {
        fn dispose(&self, dir: &Path) -> Result<(), petalfall_core::InstanceError> {
            std::fs::remove_dir_all(dir).map_err(|source| petalfall_core::InstanceError::Io {
                path: dir.to_path_buf(),
                source,
            })
        }
    }

    /// 发出响应头与 64 KiB 后保持连接不再发送，模拟慢到卡住的下载源。
    fn stalling_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || stall(stream));
            }
        });
        format!("http://{addr}")
    }

    fn stall(mut stream: TcpStream) {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).map_or(true, |n| n == 0) {
                return;
            }
            head.push(byte[0]);
        }
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(&[b'x'; 64 * 1024]);
        let _ = stream.flush();
        std::thread::sleep(Duration::from_secs(60));
    }

    /// 平台整合包下载卡住时取消：立即以 cancelled 返回，事件都带本任务 id，任务注销，
    /// 游戏目录里没有建出实例。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelling_a_stalled_platform_download_returns_at_once() {
        let server = MockServer::start().await;
        let slow = stalling_server();
        Mock::given(method("GET"))
            .and(path("/version/pv1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "pv1", "project_id": "proj", "name": "1.0", "version_number": "1.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "files": [{"hashes": {}, "url": format!("{slow}/pack.mrpack"),
                           "filename": "pack.mrpack", "primary": true, "size": 1048576}]
            })))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = std::sync::Arc::new(facade_in(dir.path(), &server.uri()));
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let delivered = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = delivered.clone();
        let forwarder =
            CoreEventForwarder::spawn(Some("mp-slow".into()), move |p| log.lock().unwrap().push(p));
        let sink = forwarder.sink().clone();
        let (f, r) = (facade.clone(), registry.clone());
        let install = tokio::spawn(async move {
            let source = ModpackSourceArg::Platform {
                platform: "modrinth".into(),
                project_id: "proj".into(),
                version_id: "pv1".into(),
            };
            install_modpack_with(
                &f,
                &r,
                &InstanceLocks::default(),
                "mp-slow",
                &current_game_dir(&f).await,
                source,
                None,
                None,
                &sink,
            )
            .await
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while !delivered
            .lock()
            .unwrap()
            .iter()
            .any(|p| matches!(&p.event, crate::events::CoreEventKind::Download { bytes, .. } if *bytes > 0))
        {
            assert!(Instant::now() < deadline, "整合包下载没有开始");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert!(registry.cancel("mp-slow"));
        let err = install.await.unwrap().unwrap_err();
        forwarder.finish().await;

        assert_eq!(err.code, code::CANCELLED);
        assert!(!registry.is_running("mp-slow"));
        assert!(!dir.path().join(".minecraft").join("versions").exists());
        assert!(delivered
            .lock()
            .unwrap()
            .iter()
            .all(|p| p.task_id.as_deref() == Some("mp-slow")));
    }

    /// 游戏目录记着比这一版大的数据格式号时导入平台整合包：动手之前就以 game_dir_data_too_new 拒绝，不问版本接口、
    /// 不下载整合包，模拟端点一个请求都没收到；任务注销，游戏目录里只有原来的记号。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn importing_a_platform_pack_into_a_newer_game_dir_downloads_nothing() {
        use petalfall_core::data_format::DATA_FORMAT;

        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let built = dir.path().join("built.mrpack");
        write_vanilla_pack(&built);
        let bytes = std::fs::read(&built).unwrap();
        Mock::given(method("GET"))
            .and(path("/version/pv-newer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "pv-newer", "project_id": "proj", "name": "1.0", "version_number": "1.0",
                "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
                "files": [{"hashes": {}, "url": format!("{}/pack.mrpack", server.uri()),
                           "filename": "pack.mrpack", "primary": true, "size": bytes.len()}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/pack.mrpack"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = dir.path().join(".minecraft");
        let stamp = game_dir.join(".petalfall").join("data-format.json");
        let newer = format!(r#"{{"data_format":{}}}"#, DATA_FORMAT + 1);
        std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
        std::fs::write(&stamp, &newer).unwrap();
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let err = install_modpack_with(
            &facade,
            &registry,
            &InstanceLocks::default(),
            "mp-newer",
            &current_game_dir(&facade).await,
            ModpackSourceArg::Platform {
                platform: "modrinth".into(),
                project_id: "proj".into(),
                version_id: "pv-newer".into(),
            },
            None,
            None,
            &sink,
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, code::GAME_DIR_DATA_TOO_NEW);
        let detail = err.detail.unwrap();
        assert_eq!(
            detail["path"],
            serde_json::json!(game_dir.display().to_string())
        );
        assert_eq!(
            (&detail["found"], &detail["supported"]),
            (
                &serde_json::json!(DATA_FORMAT + 1),
                &serde_json::json!(DATA_FORMAT)
            )
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 0);
        assert!(!registry.is_running("mp-newer"));
        let entries: Vec<_> = std::fs::read_dir(&game_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [".petalfall"]);
        assert_eq!(std::fs::read_to_string(&stamp).unwrap(), newer);
    }

    /// 预览 DTO 的 Mod 清单、其他可选文件与受限清单都按 snake_case 出线；可选 Mod 标 optional，覆盖层的 jar
    /// 标 override / bundled，Modrinth 文件没有工程与文件 id。
    #[tokio::test]
    async fn preview_lists_mods_and_optional_extras_on_the_wire() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let pack = dir.path().join("可选.mrpack");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("modrinth.index.json", options).unwrap();
        let file = |path: &str, optional: bool| {
            let mut entry = serde_json::json!({
                "path": path, "hashes": { "sha1": "a".repeat(40) },
                "downloads": [format!("https://cdn.modrinth.com/{path}")], "fileSize": 10
            });
            if optional {
                entry["env"] = serde_json::json!({"client": "optional", "server": "optional"});
            }
            entry
        };
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "可选",
            "dependencies": {"minecraft": "1.21.1"},
            "files": [
                file("mods/optional-helper.jar", true),
                file("mods/sodium.jar", false),
                file("resourcepacks/optional-pack.zip", true),
            ]
        });
        writer.write_all(index.to_string().as_bytes()).unwrap();
        writer
            .start_file("overrides/mods/extra.jar", options)
            .unwrap();
        writer.write_all(b"x").unwrap();
        writer.finish().unwrap();

        let dto = preview_modpack_with(&facade, &pack.display().to_string())
            .await
            .unwrap();
        let wire = serde_json::to_value(&dto).unwrap();
        assert_eq!(wire["mod_files"], serde_json::json!(3));
        assert_eq!(
            wire["mods"],
            serde_json::json!([
                {"path": "mods/extra.jar", "file_name": "extra.jar", "origin": "override",
                 "optional": false, "project_id": null, "file_id": null, "availability": "bundled"},
                {"path": "mods/optional-helper.jar", "file_name": "optional-helper.jar",
                 "origin": "remote", "optional": true, "project_id": null, "file_id": null,
                 "availability": "download"},
                {"path": "mods/sodium.jar", "file_name": "sodium.jar", "origin": "remote",
                 "optional": false, "project_id": null, "file_id": null, "availability": "download"},
            ])
        );
        assert_eq!(
            wire["optional_extras"],
            serde_json::json!([
                {"path": "resourcepacks/optional-pack.zip", "file_name": "optional-pack.zip",
                 "origin": "remote", "optional": true, "project_id": null, "file_id": null,
                 "availability": "download"},
            ])
        );
        assert_eq!(
            wire["bundled_jars"],
            serde_json::json!([{"path": "mods/extra.jar", "size": 1, "loaded": true}])
        );
        assert_eq!(wire["blocked_files"], serde_json::json!([]));
    }

    /// excludedOptional 里有空路径时在登记任务前拒绝；不是包里可选文件的路径由准备一步判成 invalid_argument，
    /// detail.path 指出是哪一个，任务随之注销、不建实例。缺省（旧任务日志重试）与空数组等价。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn excluded_optional_paths_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let registry = TaskRegistry::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let source = || file(&pack.display().to_string());

        for blank in ["", "  "] {
            let err = install_modpack_with(
                &facade,
                &registry,
                &InstanceLocks::default(),
                "mp-blank",
                &current_game_dir(&facade).await,
                source(),
                None,
                Some(vec!["mods/a.jar".into(), blank.into()]),
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT);
            assert_eq!(err.message, "excludedOptional 中有空路径");
            assert!(!registry.is_running("mp-blank"));
        }

        let err = install_modpack_with(
            &facade,
            &registry,
            &InstanceLocks::default(),
            "mp-required",
            &current_game_dir(&facade).await,
            source(),
            Some("必需"),
            Some(vec![" mods/core.jar ".into()]),
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(
            err.detail.unwrap()["path"],
            serde_json::json!("mods/core.jar")
        );
        assert!(!registry.is_running("mp-required"));
        assert!(!dir
            .path()
            .join(".minecraft")
            .join("versions")
            .join("必需")
            .exists());

        assert_eq!(
            parse_selection(None, None).unwrap(),
            ImportSelection::default()
        );
        assert_eq!(
            parse_selection(Some(Vec::new()), None).unwrap(),
            ImportSelection::default()
        );
    }

    /// `sha1` 是夹具内容的 SHA-1（本 crate 不依赖哈希库，按内容预先算好）。
    fn blocked_dto(file_id: u32, name: &str, sha1: &str, size: u64) -> BlockedFileDto {
        BlockedFileDto {
            project_id: 900_000 + file_id,
            file_id,
            file_name: name.to_owned(),
            web_url: format!("https://www.curseforge.com/minecraft/mc-mods/x/files/{file_id}"),
            destination: format!("mods/{name}"),
            sha1: Some(sha1.to_owned()),
            fingerprint: 0,
            size: Some(size),
        }
    }

    /// 认领命令先校验参数（文件夹为空、清单为空、文件名带路径成分、文件 id 重复都是 invalid_argument）；
    /// 文件夹不存在报 io 带 detail.path；找到的给出来源路径，没找到的按入参顺序列在 missing。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn claim_blocked_files_validates_and_reports_by_file_id() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let downloads = dir.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join("blocked-a.jar"), b"jar-a").unwrap();
        let a = blocked_dto(
            5_000_001,
            "blocked-a.jar",
            "ca16bb89ffa31a9c71fb59414f585c31f79383c2",
            5,
        );
        let b = blocked_dto(
            5_000_002,
            "blocked-b.jar",
            "7562836de93744b9abe78a5f343b67a70c15a3ba",
            5,
        );
        let folder = downloads.display().to_string();

        for (label, folder, files) in [
            ("空文件夹", " ".to_owned(), vec![a.clone()]),
            ("空清单", folder.clone(), Vec::new()),
            (
                "文件名带路径",
                folder.clone(),
                vec![BlockedFileDto {
                    file_name: "../evil.jar".into(),
                    ..a.clone()
                }],
            ),
            ("文件 id 重复", folder.clone(), vec![a.clone(), a.clone()]),
        ] {
            let err = claim_blocked_files_with(&facade, &folder, files)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{label}");
        }

        let gone = dir.path().join("不存在");
        let err = claim_blocked_files_with(&facade, &gone.display().to_string(), vec![a.clone()])
            .await
            .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert_eq!(err.message, "所选文件夹不存在");
        assert_eq!(
            err.detail.unwrap()["path"],
            serde_json::json!(gone.display().to_string())
        );

        let report = claim_blocked_files_with(&facade, &folder, vec![b.clone(), a.clone()])
            .await
            .unwrap();
        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "claimed": [{
                    "file_id": 5_000_001,
                    "source_path": downloads.join("blocked-a.jar").display().to_string()
                }],
                "missing": [5_000_002]
            })
        );
        assert_eq!(
            std::fs::read(
                dir.path()
                    .join("cache")
                    .join("modpacks")
                    .join("claims")
                    .join("curseforge-5000001")
                    .join("blocked-a.jar")
            )
            .unwrap(),
            b"jar-a"
        );
    }

    /// 自动识别先校验参数再看设置：关着报 invalid_argument、暂存位不出现；开着时按 file_id 报告，来源是下载
    /// 文件夹里那份（浏览器加了编号的也认）；系统下载文件夹取不到报 io。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn claim_from_downloads_checks_the_setting_and_reports_by_file_id() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let downloads = dir.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join("Blocked-A (1).jar"), b"jar-a").unwrap();
        let a = blocked_dto(
            5_000_001,
            "blocked-a.jar",
            "ca16bb89ffa31a9c71fb59414f585c31f79383c2",
            5,
        );
        let b = blocked_dto(
            5_000_002,
            "blocked-b.jar",
            "7562836de93744b9abe78a5f343b67a70c15a3ba",
            5,
        );
        let slot = dir
            .path()
            .join("cache")
            .join("modpacks")
            .join("claims")
            .join("curseforge-5000001")
            .join("blocked-a.jar");

        // 关着时入参不对也先报入参。
        let err = claim_from_downloads_with(&facade, Ok(downloads.clone()), Vec::new())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "files 不能为空");

        let err = claim_from_downloads_with(&facade, Ok(downloads.clone()), vec![a.clone()])
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, "未开启 watch_downloads_for_curseforge_files");
        assert!(!slot.exists());

        facade
            .update(|petalfall| {
                petalfall.set_watch_downloads_for_curseforge_files(true);
                Ok::<_, CommandError>(())
            })
            .await
            .unwrap();

        for (label, files) in [
            ("空清单", Vec::new()),
            (
                "文件名带路径",
                vec![BlockedFileDto {
                    file_name: "../evil.jar".into(),
                    ..a.clone()
                }],
            ),
            ("文件 id 重复", vec![a.clone(), a.clone()]),
        ] {
            let err = claim_from_downloads_with(&facade, Ok(downloads.clone()), files)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{label}");
        }

        let err =
            claim_from_downloads_with(&facade, Err(tauri::Error::UnknownPath), vec![a.clone()])
                .await
                .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert_eq!(err.message, "未找到系统的下载文件夹");
        assert!(!slot.exists());

        let report = claim_from_downloads_with(&facade, Ok(downloads.clone()), vec![b, a])
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::json!({
                "claimed": [{
                    "file_id": 5_000_001,
                    "source_path": downloads.join("Blocked-A (1).jar").display().to_string()
                }],
                "missing": [5_000_002]
            })
        );
        assert_eq!(std::fs::read(&slot).unwrap(), b"jar-a");
        assert_eq!(
            std::fs::read(downloads.join("Blocked-A (1).jar")).unwrap(),
            b"jar-a",
            "原文件不动"
        );
    }

    /// 前端交回的清单按 snake_case 字段解析，与 distribution_blocked 的 detail.files 同一形状。
    #[test]
    fn blocked_file_dto_round_trips_its_wire_shape() {
        let wire = serde_json::json!({
            "project_id": 900_001, "file_id": 5_000_001, "file_name": "blocked-a.jar",
            "web_url": "https://www.curseforge.com/minecraft/mc-mods/blocked-a/files/5000001",
            "destination": "mods/blocked-a.jar", "sha1": null, "fingerprint": 0, "size": 1024
        });
        let dto: BlockedFileDto = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(dto.file_id, 5_000_001);
        assert_eq!(dto.size, Some(1024));
        assert_eq!(serde_json::to_value(&dto).unwrap(), wire);
        let core = BlockedFile::from(dto.clone());
        assert_eq!(BlockedFileDto::from(&core), dto);
    }

    /// 系统下载文件夹取不到时报 io，带固定文案与原因。
    #[test]
    fn downloads_folder_failure_is_an_io_error() {
        assert_eq!(
            downloads_folder_from(Ok(PathBuf::from("C:/Users/Player/Downloads"))).unwrap(),
            PathBuf::from("C:/Users/Player/Downloads")
                .display()
                .to_string()
        );
        let err = downloads_folder_from(Err(tauri::Error::UnknownPath)).unwrap_err();
        assert_eq!(err.code, code::IO);
        assert_eq!(err.message, "未找到系统的下载文件夹");
        assert_eq!(
            err.detail,
            Some(serde_json::json!({ "causes": ["unknown path"] }))
        );
    }

    // ---------------------------------------------------------------- 导出整合包

    const EXPORT_ID: &str = "导出用";

    /// 一个隔离的 Fabric 实例，mods 里一个没有卷宗的 jar（要按哈希问 Modrinth），config 里一个文件。
    fn export_instance(root: &Path) -> PathBuf {
        let dir = root.join(".minecraft").join("versions").join(EXPORT_ID);
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::write(
            dir.join(format!("{EXPORT_ID}.json")),
            format!(
                r#"{{"id":"{EXPORT_ID}","inheritsFrom":"1.21.1","type":"release",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.9"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("mods").join("local.jar"), b"local jar bytes").unwrap();
        std::fs::write(dir.join("config").join("a.toml"), b"a = 1").unwrap();
        dir
    }

    fn export_args(destination: &Path) -> ModpackExportOptionsArg {
        ModpackExportOptionsArg {
            destination: destination.display().to_string(),
            name: " 樱花林 ".into(),
            version: "1.0.0".into(),
            summary: Some("  ".into()),
            extras: vec!["config".into(), "config".into()],
            include_disabled: false,
        }
    }

    fn part_files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".part.mrpack"))
            .collect()
    }

    #[test]
    fn export_options_keep_nested_snake_case_keys_and_refuse_unknown_ones() {
        let parsed: ModpackExportOptionsArg = serde_json::from_value(serde_json::json!({
            "destination": "D:/a.mrpack", "name": "n", "version": "1",
            "extras": ["saves"], "include_disabled": true
        }))
        .unwrap();
        assert_eq!(parsed.summary, None);
        assert!(parsed.include_disabled);
        for bad in [
            serde_json::json!({"destination": "D:/a.mrpack", "name": "n", "version": "1",
                "extras": [], "includeDisabled": true}),
            serde_json::json!({"destination": "D:/a.mrpack", "name": "n", "version": "1",
                "extras": [], "include_disabled": true, "author": "x"}),
        ] {
            assert!(serde_json::from_value::<ModpackExportOptionsArg>(bad).is_err());
        }
    }

    /// 每条参数规则各报 invalid_argument 与对应的 field / rule；参数非法时不占实例、不占任务 id。
    #[tokio::test]
    async fn bad_export_arguments_are_rejected_before_locking_or_registering() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        export_instance(dir.path());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let good = dir.path().join("out.mrpack");
        std::fs::create_dir_all(dir.path().join("已有文件夹.mrpack")).unwrap();

        let with = |edit: &dyn Fn(&mut ModpackExportOptionsArg)| {
            let mut args = export_args(&good);
            edit(&mut args);
            args
        };
        let cases: Vec<(&str, ModpackExportOptionsArg, &str, &str)> = vec![
            (
                EXPORT_ID,
                with(&|a| a.name = " \t ".into()),
                "pack_name",
                "empty",
            ),
            (
                EXPORT_ID,
                with(&|a| a.name = "樱".repeat(65)),
                "pack_name",
                "too_long",
            ),
            (
                EXPORT_ID,
                with(&|a| a.name = "a\u{7}b".into()),
                "pack_name",
                "control_char",
            ),
            (
                EXPORT_ID,
                with(&|a| a.version = "".into()),
                "version",
                "empty",
            ),
            (
                EXPORT_ID,
                with(&|a| a.version = "1".repeat(33)),
                "version",
                "too_long",
            ),
            (
                EXPORT_ID,
                with(&|a| a.version = "1.0\u{8}1".into()),
                "version",
                "control_char",
            ),
            (
                EXPORT_ID,
                with(&|a| a.summary = Some("字".repeat(257))),
                "summary",
                "too_long",
            ),
            (
                EXPORT_ID,
                with(&|a| a.extras = vec!["mods".into()]),
                "extras",
                "unknown",
            ),
            (
                EXPORT_ID,
                with(&|a| a.destination = "out.mrpack".into()),
                "destination",
                "relative",
            ),
            (
                EXPORT_ID,
                with(&|a| a.destination = dir.path().join("out.zip").display().to_string()),
                "destination",
                "extension",
            ),
            (
                EXPORT_ID,
                with(&|a| {
                    a.destination = dir
                        .path()
                        .join("没有这个文件夹")
                        .join("out.mrpack")
                        .display()
                        .to_string()
                }),
                "destination",
                "parent_missing",
            ),
            (
                EXPORT_ID,
                with(&|a| {
                    a.destination = dir.path().join("已有文件夹.mrpack").display().to_string()
                }),
                "destination",
                "is_directory",
            ),
            ("  ", export_args(&good), "id", "empty"),
        ];
        for (id, args, field, rule) in cases {
            let err = export_modpack_with(
                &facade,
                &registry,
                &locks,
                &GameSessions::new(Some(1)),
                "ex-bad",
                &current_game_dir(&facade).await,
                id,
                args,
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{field}/{rule}");
            let detail = err.detail.unwrap();
            assert_eq!(detail["field"], field, "{field}/{rule}");
            assert_eq!(detail["rule"], rule, "{field}/{rule}");
            assert_eq!(detail["max"].is_u64(), rule == "too_long", "{field}/{rule}");
            assert!(!registry.is_running("ex-bad"));
            assert_eq!(locks.activity(EXPORT_ID), None);
            // 没占任务 id：同一个 id 随后照常登记得上。
            drop(registry.register("ex-bad").unwrap());
        }
        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-bad",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            with(&|a| a.extras = vec!["config".into(), "Saves".into()]),
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.detail.unwrap()["value"], "Saves");
        assert!(!good.exists());
    }

    /// 导出成功：DTO 字段按 snake_case 出线，名称与版本是去掉空白后的值，空白简介不写进清单；
    /// 预览同样能读出这个实例。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn export_writes_the_pack_and_reports_its_outcome() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let instance = export_instance(dir.path());
        std::fs::write(instance.join("mods").join("con.jar"), b"reserved").unwrap();
        std::fs::write(instance.join("mods").join("aux.jar.disabled"), b"reserved").unwrap();
        std::fs::write(instance.join("config").join("nul.json"), b"reserved").unwrap();
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let preview = preview_modpack_export_with(&facade, EXPORT_ID)
            .await
            .unwrap();
        let wire = serde_json::to_value(&preview).unwrap();
        assert_eq!(wire["name"], EXPORT_ID);
        assert_eq!(wire["version"], "1.0.0");
        assert_eq!(wire["minecraft"], "1.21.1");
        assert_eq!(
            wire["loader"],
            serde_json::json!({"kind": "fabric", "version": "0.16.9"})
        );
        assert_eq!(wire["bundled"][0]["file_name"], "local.jar");
        assert_eq!(wire["bundled"][0]["reason"], "unlisted");
        assert_eq!(wire["extras"][0]["extra"], "config");
        assert_eq!(wire["extras"][0]["files"], 1);
        assert_eq!(wire["extras"][0]["default_selected"], true);
        assert_eq!(
            wire["extras"][0]["skipped"],
            serde_json::json!(["config/nul.json"])
        );
        assert_eq!(wire["extras"][9]["extra"], "saves");
        assert_eq!(wire["extras"][9]["skipped"], serde_json::json!([]));
        assert_eq!(wire["mod_skipped"], serde_json::json!(["mods/con.jar"]));
        assert_eq!(
            wire["disabled_skipped"],
            serde_json::json!(["mods/aux.jar.disabled"])
        );

        let destination = dir.path().join("樱花林 1.0.0.mrpack");
        let outcome = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-ok",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            export_args(&destination),
            &sink,
        )
        .await
        .unwrap();
        let wire = serde_json::to_value(&outcome).unwrap();
        assert_eq!(wire["path"], destination.display().to_string());
        assert_eq!(wire["name"], "樱花林");
        assert_eq!(wire["indexed_files"], 0);
        assert_eq!(wire["override_files"], 2);
        assert_eq!(wire["bundled_mods"], serde_json::json!(["local.jar"]));
        assert_eq!(wire["disabled_mods"], 0);
        assert_eq!(
            wire["bytes"],
            serde_json::json!(std::fs::metadata(&destination).unwrap().len())
        );
        assert!(part_files(dir.path()).is_empty());
        assert!(!registry.is_running("ex-ok"));
        assert_eq!(locks.activity(EXPORT_ID), None);
    }

    /// 平台迟迟不回时取消：立即以 cancelled 返回，目标与临时文件都不存在，任务与实例都放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelling_while_modrinth_is_slow_returns_at_once() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({}))
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = std::sync::Arc::new(facade_in(dir.path(), &server.uri()));
        export_instance(dir.path());
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let destination = dir.path().join("慢.mrpack");
        let export = tokio::spawn({
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            let args = export_args(&destination);
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                export_modpack_with(
                    &f,
                    &r,
                    &l,
                    &GameSessions::new(Some(1)),
                    "ex-slow",
                    &current_game_dir(&f).await,
                    EXPORT_ID,
                    args,
                    &sink,
                )
                .await
            }
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while server.received_requests().await.unwrap().is_empty() {
            assert!(Instant::now() < deadline, "导出没有开始问 Modrinth");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(locks.activity(EXPORT_ID), Some(InstanceActivity::Modifying));

        assert!(registry.cancel("ex-slow"));
        let err = export.await.unwrap().unwrap_err();
        assert_eq!(err.code, code::CANCELLED);
        assert!(!destination.exists());
        assert!(part_files(dir.path()).is_empty());
        assert!(!registry.is_running("ex-slow"));
        assert_eq!(locks.activity(EXPORT_ID), None);
    }

    /// 导出占的是「改动中」：改名被拦并报 modifying，装 Mod（同为改动中）照常放行。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn export_holds_the_instance_as_modifying() {
        use crate::commands::instances::rename_instance_with;

        let server = MockServer::start().await;
        // 在取消之前都等不到回音，下面几步落在导出进行中不取决于它们跑得多快。
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({}))
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = std::sync::Arc::new(facade_in(dir.path(), &server.uri()));
        let instance = export_instance(dir.path());
        let registry = std::sync::Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();
        let export = tokio::spawn({
            let (f, r, l) = (facade.clone(), registry.clone(), locks.clone());
            let args = export_args(&dir.path().join("占用.mrpack"));
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                export_modpack_with(
                    &f,
                    &r,
                    &l,
                    &GameSessions::new(Some(1)),
                    "ex-hold",
                    &current_game_dir(&f).await,
                    EXPORT_ID,
                    args,
                    &sink,
                )
                .await
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while server.received_requests().await.unwrap().is_empty() {
            assert!(Instant::now() < deadline, "导出没有开始问 Modrinth");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let err = rename_instance_with(&facade, &locks, EXPORT_ID, "改名")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], "modifying");
        assert!(instance.is_dir());
        let installing_mod = locks
            .acquire(EXPORT_ID, InstanceActivity::Modifying)
            .expect("导出期间仍能改 Mod");
        drop(installing_mod);
        let Err(repair) = locks.acquire(EXPORT_ID, InstanceActivity::Repairing) else {
            panic!("导出期间补全应被拦下");
        };
        assert_eq!(repair.code, code::INSTANCE_BUSY);

        assert!(registry.cancel("ex-hold"));
        assert_eq!(export.await.unwrap().unwrap_err().code, code::CANCELLED);
        assert_eq!(locks.activity(EXPORT_ID), None);
    }

    /// 存档备份或恢复占着实例时导出报 instance_busy（activity 为 backing_up），不登记任务、不写文件；
    /// 被拒的那一次不留下「改动中」，备份结束后照常能导出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn export_waits_for_a_world_backup_or_restore() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        export_instance(dir.path());
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let destination = dir.path().join("备份中.mrpack");
        let with_saves = || {
            let mut args = export_args(&destination);
            args.extras = vec!["saves".into()];
            args
        };

        let backing_up = locks
            .acquire(EXPORT_ID, InstanceActivity::BackingUp)
            .unwrap();
        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-backup",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            with_saves(),
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], "backing_up");
        assert!(!registry.is_running("ex-backup"));
        assert!(!destination.exists());
        assert!(server.received_requests().await.unwrap().is_empty());
        assert_eq!(locks.activity(EXPORT_ID), Some(InstanceActivity::BackingUp));

        // 没勾存档的导出不碰 saves，备份在做也照常：和先导出再备份一样可以并行。
        export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-no-saves",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            export_args(&destination),
            &sink,
        )
        .await
        .unwrap();
        assert!(destination.is_file());
        std::fs::remove_file(&destination).unwrap();

        drop(backing_up);
        assert_eq!(locks.activity(EXPORT_ID), None);

        export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-after",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            with_saves(),
            &sink,
        )
        .await
        .unwrap();
        assert!(destination.is_file());
    }

    /// 勾了存档时，游戏开着存档随时在写，包里会是半截：启动中、运行中报 instance_busy；没勾存档的导出不碰
    /// saves，与运行和备份都兼容。不隔离的实例还要看别的实例：占着游戏的实例也不隔离时共用这份存档。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn export_with_saves_waits_for_the_game() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        export_instance(dir.path());
        let game = dir.path().join(".minecraft");
        for id in ["共用甲", "共用乙"] {
            let version = game.join("versions").join(id);
            std::fs::create_dir_all(&version).unwrap();
            std::fs::write(
                version.join(format!("{id}.json")),
                format!(
                    r#"{{"id":"{id}","clientVersion":"1.21.1","type":"release","mainClass":"M"}}"#
                ),
            )
            .unwrap();
        }
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let destination = dir.path().join("运行中.mrpack");
        let args = |saves: bool| {
            let mut args = export_args(&destination);
            if saves {
                args.extras = vec!["saves".into()];
            }
            args
        };

        for activity in [InstanceActivity::Launching, InstanceActivity::Running] {
            let held = locks.acquire(EXPORT_ID, activity).unwrap();
            let err = export_modpack_with(
                &facade,
                &registry,
                &locks,
                &GameSessions::new(Some(1)),
                "ex-running",
                &current_game_dir(&facade).await,
                EXPORT_ID,
                args(true),
                &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY, "{activity:?}");
            assert_eq!(
                err.detail,
                Some(json!({ "id": EXPORT_ID, "activity": activity })),
            );
            assert!(!registry.is_running("ex-running"));
            assert!(!destination.exists());
            assert_eq!(locks.activity(EXPORT_ID), Some(activity));
            assert!(locks.reading_saves().is_empty(), "被拒时记录随之撤销");
            drop(held);
        }

        let running = locks.acquire(EXPORT_ID, InstanceActivity::Running).unwrap();
        export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-no-saves",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            args(false),
            &sink,
        )
        .await
        .unwrap();
        assert!(destination.is_file());
        std::fs::remove_file(&destination).unwrap();
        drop(running);

        let sessions = GameSessions::new(Some(1));
        let reservation = sessions
            .reserve_loading("t-共用甲", "共用甲", &game)
            .unwrap();
        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &sessions,
            "ex-shared-game",
            &current_game_dir(&facade).await,
            "共用乙",
            args(true),
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail,
            Some(json!({ "id": "共用甲", "activity": "launching" }))
        );
        assert!(!destination.exists());
        drop(reservation);

        let writing = locks.write_saves(EXPORT_ID);
        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-writing",
            &current_game_dir(&facade).await,
            EXPORT_ID,
            args(true),
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail,
            Some(json!({ "id": EXPORT_ID, "activity": "modifying" }))
        );
        assert!(err.message.contains("装数据包"), "{}", err.message);
        assert!(!destination.exists());
        drop(writing);
    }

    /// 不隔离的实例共用游戏目录的 saves：另一个不隔离的实例正在备份或恢复存档时，导出同样报 instance_busy，
    /// detail 指向那个实例，不登记任务、不写文件；隔离的实例在备份不挡。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn export_of_a_shared_instance_waits_for_another_shared_backup() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        export_instance(dir.path());
        let game = dir.path().join(".minecraft");
        for id in ["共用甲", "共用乙"] {
            let version = game.join("versions").join(id);
            std::fs::create_dir_all(&version).unwrap();
            std::fs::write(
                version.join(format!("{id}.json")),
                format!(
                    r#"{{"id":"{id}","clientVersion":"1.21.1","type":"release","mainClass":"M"}}"#
                ),
            )
            .unwrap();
        }
        std::fs::create_dir_all(game.join("saves").join("共用").join("region")).unwrap();
        std::fs::write(game.join("saves").join("共用").join("level.dat"), b"level").unwrap();
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let destination = dir.path().join("共用 1.0.0.mrpack");
        let args = || {
            let mut args = export_args(&destination);
            args.extras = vec!["saves".into()];
            args
        };

        let backing_up = locks
            .acquire("共用甲", InstanceActivity::BackingUp)
            .unwrap();
        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-shared",
            &current_game_dir(&facade).await,
            "共用乙",
            args(),
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(
            err.detail,
            Some(json!({ "id": "共用甲", "activity": "backing_up" }))
        );
        assert!(!registry.is_running("ex-shared"));
        assert!(!destination.exists());
        assert_eq!(locks.activity("共用乙"), None);
        drop(backing_up);

        let isolated = locks
            .acquire(EXPORT_ID, InstanceActivity::BackingUp)
            .unwrap();
        let outcome = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex-shared",
            &current_game_dir(&facade).await,
            "共用乙",
            args(),
            &sink,
        )
        .await
        .unwrap();
        drop(isolated);
        assert_eq!(outcome.override_files, 1, "共用存档里的 level.dat");
        assert!(destination.is_file());
    }

    /// 前端要调的保存对话框授予在能力文件里。「在文件夹里选中」改走后端的 reveal_in_folder：opener 的
    /// reveal_item_in_dir 不受路径范围约束，页面里注入的脚本就能让资源管理器定位到任意路径，WebView 不拿它，
    /// 也不拿连它一起授予的 opener:default。
    #[test]
    fn capability_grants_the_save_dialog_but_not_reveal_in_folder() {
        let cap: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/default.json")).unwrap();
        let granted: Vec<&str> = cap["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        assert!(
            granted.contains(&"dialog:allow-save"),
            "能力文件缺少 dialog:allow-save"
        );
        for unneeded in ["opener:default", "opener:allow-reveal-item-in-dir"] {
            assert!(
                !granted.contains(&unneeded),
                "WebView 不该拿到 {unneeded}：它会放行不受路径范围约束的 reveal_item_in_dir"
            );
        }
    }

    // ---------------------------------------------------------------- 切换游戏目录之后重试

    /// 任务发起时的游戏目录：另一个临时目录下的 .minecraft，与门面的当前目录不同。
    fn elsewhere() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join(".minecraft").display().to_string();
        (dir, game_dir)
    }

    /// 切换目录后重试导入：报 game_dir_changed，当前目录里不建出这个名字的实例、别的实例原样，盘上什么都没动，版本
    /// 清单一次没问；实例名与任务 id 随之放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_retried_after_switching_directories_is_refused() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = importing_facade(dir.path(), &server, PetalfallConfig::default());
        let versions = dir.path().join(".minecraft").join("versions");
        std::fs::create_dir_all(versions.join("生存")).unwrap();
        std::fs::write(
            versions.join("生存").join("生存.json"),
            r#"{"id":"生存","type":"release","mainClass":"m"}"#,
        )
        .unwrap();
        let pack = dir.path().join("pack.mrpack");
        write_vanilla_pack(&pack);
        let before = disk_state(dir.path());
        let (_a, expected) = elsewhere();
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let err = install_modpack_with(
            &facade,
            &registry,
            &locks,
            "mp",
            &expected,
            file(&pack.display().to_string()),
            Some("周末联机"),
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        assert!(!versions.join("周末联机").exists());
        assert_eq!(disk_state(dir.path()), before);
        assert!(server.received_requests().await.unwrap().is_empty());
        // 同一个任务 id 此刻还登记着也先报目录换了：核对在登记任务之前，不让任务冲突盖过它。
        let held = registry.register("mp").unwrap();
        let err = install_modpack_with(
            &facade,
            &registry,
            &locks,
            "mp",
            &expected,
            file(&pack.display().to_string()),
            Some("周末联机"),
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        drop(held);
        drop(registry.register("mp").unwrap());
        drop(
            locks
                .acquire("周末联机", InstanceActivity::Installing)
                .unwrap(),
        );
    }

    /// 切换目录后重试导出整合包：报 game_dir_changed，落点文件与临时文件都不存在，盘上什么都没动，Modrinth 一次
    /// 没问；实例与任务 id 随之放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn export_retried_after_switching_directories_is_refused() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        export_instance(dir.path());
        let destination = dir.path().join("樱花林 1.0.0.mrpack");
        let before = disk_state(dir.path());
        let (_a, expected) = elsewhere();
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex",
            &expected,
            EXPORT_ID,
            export_args(&destination),
            &sink,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        assert!(!destination.exists());
        assert!(part_files(dir.path()).is_empty());
        assert_eq!(disk_state(dir.path()), before);
        assert!(server.received_requests().await.unwrap().is_empty());
        // 同名实例此刻正被改名也先报目录换了：核对在占锁之前，不让新目录里的占用盖过它。
        let renaming = locks
            .acquire(EXPORT_ID, InstanceActivity::Renaming)
            .unwrap();
        let err = export_modpack_with(
            &facade,
            &registry,
            &locks,
            &GameSessions::new(Some(1)),
            "ex",
            &expected,
            EXPORT_ID,
            export_args(&destination),
            &sink,
        )
        .await
        .unwrap_err();
        assert_game_dir_changed(&err, &expected, &dir.path().join(".minecraft"));
        drop(renaming);
        drop(registry.register("ex").unwrap());
        drop(
            locks
                .acquire(EXPORT_ID, InstanceActivity::Modifying)
                .unwrap(),
        );
    }

    #[test]
    fn parse_selection_forwards_expected_pack_hash_and_rejects_blank() {
        let none = parse_selection(None, None).unwrap();
        assert!(none.excluded_optional.is_empty());
        assert_eq!(none.expected_pack_hash, None);

        let with_hash = parse_selection(
            Some(vec![" mods/opt.jar ".into()]),
            Some("  0123456789abcdef0123456789abcdef  ".into()),
        )
        .unwrap();
        assert_eq!(with_hash.excluded_optional, vec!["mods/opt.jar"]);
        assert_eq!(
            with_hash.expected_pack_hash.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );

        let err = parse_selection(None, Some("   ".into())).unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
    }

    #[test]
    fn update_check_serializes_unreachable_and_platform_malware_shapes() {
        let unreachable = ModpackUpdateCheck::Unreachable {
            checked_at_ms: 1_700_000_000_000,
            reason: petalfall_core::modpack_follow::UnreachableReason::KeyRejected,
        };
        assert_eq!(
            serde_json::to_value(&unreachable).unwrap(),
            json!({
                "kind": "unreachable",
                "checked_at_ms": 1_700_000_000_000_u64,
                "reason": "key_rejected",
            })
        );

        let malware = ModpackUpdateCheck::PlatformMalware {
            checked_at_ms: 1_700_000_000_123,
            version_id: "5512345".into(),
        };
        assert_eq!(
            serde_json::to_value(&malware).unwrap(),
            json!({
                "kind": "platform_malware",
                "checked_at_ms": 1_700_000_000_123_u64,
                "version_id": "5512345",
            })
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_modpack_update_honors_stop_source_and_filters_revoked_candidates() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/Sakura01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": "VerRevoked",
                    "project_id": "Sakura01",
                    "name": "樱花 1.1.0",
                    "version_number": "1.1.0",
                    "version_type": "release",
                    "game_versions": ["1.21.1"],
                    "loaders": ["fabric"],
                    "date_published": "2026-02-01T00:00:00Z",
                    "status": "listed",
                    "files": [{
                        "hashes": { "sha1": "cc".repeat(20), "sha512": "dd".repeat(64) },
                        "url": "https://cdn.modrinth.com/v2.mrpack",
                        "filename": "v2.mrpack",
                        "primary": true,
                        "size": 100
                    }]
                },
                {
                    "id": "Ver12345",
                    "project_id": "Sakura01",
                    "name": "樱花 1.0.0",
                    "version_number": "1.0.0",
                    "version_type": "release",
                    "game_versions": ["1.21.1"],
                    "loaders": ["fabric"],
                    "date_published": "2026-01-01T00:00:00Z",
                    "status": "listed",
                    "files": [{
                        "hashes": { "sha1": "aa".repeat(20), "sha512": "bb".repeat(64) },
                        "url": "https://cdn.modrinth.com/v1.mrpack",
                        "filename": "v1.mrpack",
                        "primary": true,
                        "size": 100
                    }]
                }
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = facade.snapshot().await.game_dir().to_path_buf();
        let inst_dir = game_dir.join("versions").join("樱花");
        std::fs::create_dir_all(inst_dir.join(".petalfall")).unwrap();
        std::fs::write(
            inst_dir.join("樱花.json"),
            serde_json::to_vec(&json!({ "id": "樱花", "type": "release" })).unwrap(),
        )
        .unwrap();
        std::fs::write(
            inst_dir.join(".petalfall").join("modpack.json"),
            serde_json::to_vec(&InstanceModpack {
                schema: 1,
                format: PackFormat::Modrinth,
                platform: Some(petalfall_core::Platform::Modrinth),
                project_id: Some("Sakura01".into()),
                version_id: Some("Ver12345".into()),
                name: "樱花整合包".into(),
                version: Some("1.0.0".into()),
                minecraft: "1.21.1".into(),
                loader: Some(PackLoader {
                    kind: petalfall_core::PackLoaderKind::Fabric,
                    version: "0.16.10".into(),
                }),
                remote_files: 0,
                override_files: 0,
                installed_at: 1_700_000_000_000,
                recommended_ram_mb: None,
                source_format: None,
            })
            .unwrap(),
        )
        .unwrap();

        let ver = semver::Version::new(1, 0, 0);
        // stop_source(Modrinth) 生效时直接拒绝，不请求平台。
        let stop_modrinth = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 1,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: Vec::new(),
                signer_keys: Vec::new(),
                switches: vec![petalfall_core::RevocationKillSwitch {
                    level: petalfall_core::SwitchLevel::StopSource(
                        petalfall_core::Platform::Modrinth,
                    ),
                    from: None,
                    to: None,
                }],
            },
            Some(1_700_000_000_000),
        );
        let err = check_modpack_update_with(&facade, &stop_modrinth, &ver, "樱花")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::PACK_UPDATES_SUSPENDED);
        assert_eq!(
            err.detail.unwrap(),
            json!({ "scope": "source", "platform": "modrinth" })
        );
        assert!(server.received_requests().await.unwrap().is_empty());

        // 仅目标新版本被吊销时，不把它作为更新推荐给界面。
        let revoked_newer = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 2,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: vec![petalfall_core::RevokedVersion {
                    platform: petalfall_core::Platform::Modrinth,
                    project_id: "Sakura01".into(),
                    version_id: "VerRevoked".into(),
                }],
                hashes: Vec::new(),
                signer_keys: Vec::new(),
                switches: Vec::new(),
            },
            Some(1_700_000_000_000),
        );
        let checked = check_modpack_update_with(&facade, &revoked_newer, &ver, "樱花")
            .await
            .unwrap();
        assert!(matches!(
            checked,
            ModpackUpdateCheck::Checked {
                newer: None,
                current_listed: true,
                ..
            }
        ));
    }
}
