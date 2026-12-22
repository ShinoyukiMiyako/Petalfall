//! 版本清单、实例安装、补全与默认设置。

use super::*;

/// 新建某个游戏版本前要知道的 Java 与下载体积。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VersionRequirementsDto {
    pub java_major: u32,
    /// 全新下载的字节数（客户端、本机适用的库、资源索引与资源文件、日志配置），不含 Java 与加载器、
    /// 不扣除本地已有的文件；版本 JSON 有一项没标大小时为 null。
    pub download_bytes: Option<u64>,
}

/// 装上的加载器。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledLoaderDto {
    /// fabric / quilt / forge / neoforge。
    pub kind: &'static str,
    pub version: String,
}

/// 默认设置里的一个文件。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TemplateFileDto {
    pub name: &'static str,
    pub size: u64,
}

/// 默认设置的现状。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TemplateInfoDto {
    pub present: bool,
    /// 按白名单顺序。
    pub files: Vec<TemplateFileDto>,
    /// 从哪个实例保存来的；文件是手放进数据目录的为 null。
    pub source_instance: Option<String>,
    /// 保存的时刻（Unix 毫秒）。
    pub saved_at: Option<u64>,
    /// 配置里是否开着「新建实例时沿用默认设置」。
    pub enabled: bool,
}

impl From<TemplateInfo> for TemplateInfoDto {
    fn from(info: TemplateInfo) -> Self {
        Self {
            present: info.present(),
            files: info
                .files
                .into_iter()
                .map(|file| TemplateFileDto {
                    name: file.name,
                    size: file.size,
                })
                .collect(),
            source_instance: info.source_instance,
            saved_at: info.saved_at,
            enabled: info.enabled,
        }
    }
}

/// 套默认设置的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TemplateOutcomeDto {
    Applied {
        copied: Vec<&'static str>,
        kept: Vec<&'static str>,
        left_to_mods: Vec<&'static str>,
    },
    Skipped {
        reason: TemplateSkip,
    },
}

impl From<TemplateOutcome> for TemplateOutcomeDto {
    fn from(outcome: TemplateOutcome) -> Self {
        match outcome {
            TemplateOutcome::Applied {
                copied,
                kept,
                left_to_mods,
            } => Self::Applied {
                copied,
                kept,
                left_to_mods,
            },
            TemplateOutcome::Skipped(reason) => Self::Skipped { reason },
        }
    }
}

/// 新建实例的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstallResultDto {
    pub id: String,
    pub mc_version: String,
    pub loader: Option<InstalledLoaderDto>,
    pub libraries: usize,
    pub assets: usize,
    pub natives: u32,
    /// 套默认设置的结果；没请求套用时为 null。
    pub template: Option<TemplateOutcomeDto>,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

/// 补全的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RepairResultDto {
    /// 是否按记下的安装内容重装（新建没装完的实例）。
    pub reinstalled: bool,
    pub libraries: usize,
    pub assets: usize,
    pub natives: u32,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

/// 一个可选的加载器版本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoaderVersionDto {
    pub version: String,
    pub stable: bool,
}

/// 一个可选的 OptiFine 正式版。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptiFineBuildDto {
    /// 版本号，如 `HD_U_I6`；新建时原样交回。
    pub edition: String,
    /// 查询时给了加载器与版本才有：这一版能不能与它一起安装。
    pub loader_fit: Option<LoaderFitDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderFitDto {
    Fits,
    /// 要求的加载器版本比所选的新。
    NeedsNewer,
    /// 这一版不支持所选的加载器。
    Unsupported,
}

/// 版本清单里的单个版本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ManifestVersionDto {
    pub id: String,
    /// release / snapshot / old_beta / old_alpha。
    pub release_type: String,
    pub release_time: String,
    /// 可以装在这个版本上的加载器（fabric / quilt / forge / neoforge 的子集，固定顺序）。
    pub loaders: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LatestDto {
    pub release: String,
    pub snapshot: String,
}

/// 拉不到支持列表的加载器：加载器加上与命令错误同形状的错误码、正文与细节，界面按码给出当前语言的说法。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoaderErrorDto {
    pub loader: &'static str,
    #[serde(flatten)]
    pub error: CommandError,
}

/// 版本清单与各版本支持的加载器。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ManifestDto {
    pub latest: LatestDto,
    pub versions: Vec<ManifestVersionDto>,
    /// 拉不到、也没有缓存的加载器；它们不会出现在任何版本的 loaders 里。
    pub loader_errors: Vec<LoaderErrorDto>,
    /// 有数据来自离线缓存时，最旧那份缓存的时刻（Unix 毫秒）；全部新鲜时为 null。
    pub stale_since: Option<u64>,
    /// 退回缓存的原因，与命令错误同形状。
    pub fetch_error: Option<CommandError>,
}

pub(super) fn install_result_dto(outcome: InstanceInstallOutcome) -> InstallResultDto {
    InstallResultDto {
        id: outcome.id,
        mc_version: outcome.mc_version,
        loader: outcome.loader.map(|l| InstalledLoaderDto {
            kind: l.choice.key(),
            version: l.version,
        }),
        libraries: outcome.libraries,
        assets: outcome.assets,
        natives: outcome.natives,
        template: outcome.template.map(TemplateOutcomeDto::from),
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

pub(super) fn repair_result_dto(outcome: RepairOutcome) -> RepairResultDto {
    RepairResultDto {
        reinstalled: outcome.reinstalled,
        libraries: outcome.libraries,
        assets: outcome.assets,
        natives: outcome.natives,
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

pub(super) fn manifest_dto(overview: ManifestOverview) -> ManifestDto {
    let ManifestOverview {
        manifest,
        loaders,
        loader_errors,
        stale_since,
        fetch_error,
    } = overview;
    ManifestDto {
        latest: LatestDto {
            release: manifest.latest.release,
            snapshot: manifest.latest.snapshot,
        },
        versions: manifest
            .versions
            .into_iter()
            .map(|v| ManifestVersionDto {
                loaders: loaders
                    .get(&v.id)
                    .map(|choices| choices.iter().map(|c| c.key()).collect())
                    .unwrap_or_default(),
                id: v.id,
                release_type: v.release_type,
                release_time: v.release_time,
            })
            .collect(),
        loader_errors: loader_errors
            .into_iter()
            .map(|(choice, error)| LoaderErrorDto {
                loader: choice.key(),
                error: CommandError::describe(&error),
            })
            .collect(),
        stale_since,
        fetch_error: fetch_error.as_ref().map(CommandError::describe),
    }
}

pub(crate) fn parse_loader_choice(name: &str) -> Result<LoaderChoice, CommandError> {
    LoaderChoice::from_key(name).ok_or_else(|| {
        invalid_field(
            "loader",
            "unknown",
            format!("未知加载器 {name}（支持 fabric/quilt/forge/neoforge）"),
        )
    })
}

// ---------------------------------------------------------------- 新建与补全

/// 新建实例：把原版 `id`（可选叠加加载器）安装为名为 `target_name` 的实例。长任务：进度经 core-event
/// 推送并带 `task_id`，可经 `cancel_task(taskId)` 取消，取消后实例目录整个删掉。
///
/// 名称不合法（含不分大小写重名）、加载器未知、Forge / NeoForge 没给版本号时报 `invalid_argument`
/// 或 `loader_version_not_found`，此时不登记任务。失败时实例目录保留并记下失败原因（列表里显示为
/// 未完成，可经 `repair_instance` 重试）。
///
/// `use_template`（前端传 `useTemplate`）为 true 时，装好后把默认设置补进实例，结果在出参的 `template`
/// 里。缺省按 false：旧任务表里重放的新建任务没有这个键，前端新入队的任务一律显式传。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn install_version(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    loader: Option<String>,
    loader_version: Option<String>,
    target_name: String,
    use_template: Option<bool>,
    optifine: Option<String>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<InstallResultDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = install_version_with(
        &facade,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        InstallArgs {
            mc_version: id,
            loader,
            loader_version,
            target_name,
            use_template: use_template.unwrap_or(false),
            optifine,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

/// `install_version` 的参数。
pub(crate) struct InstallArgs {
    pub mc_version: String,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub target_name: String,
    pub use_template: bool,
    /// 一起安装的 OptiFine 版本号；没有加载器时单独安装，加载器是 Forge 或 NeoForge 时放进 mods。
    pub optifine: Option<String>,
}

pub(crate) async fn install_version_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: InstallArgs,
    events: &EventSink,
) -> Result<InstallResultDto, CommandError> {
    let request = InstanceRequest {
        mc_version: args.mc_version,
        loader: args
            .loader
            .as_deref()
            .map(parse_loader_choice)
            .transpose()?,
        loader_version: args.loader_version,
        use_template: args.use_template,
        optifine: args.optifine,
    };
    request.validate()?;
    let name = args.target_name;
    let petalfall = facade.snapshot().await;
    // 先于查重与占名：换了目录时该报的是目录换了，而不是新目录里恰好重名或被占着。
    ensure_game_dir(&petalfall, game_dir)?;
    petalfall
        .check_new_instance_name(&name)
        .await
        .map_err(instance_error)?;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(&name, InstanceActivity::Installing)?;
    let task = tasks.register(task_id)?;
    let petalfall = petalfall
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let marker = petalfall
        .create_instance_dir(&name, &request)
        .await
        .map_err(instance_error)?;
    let outcome = task
        .run(async {
            petalfall
                .install_instance(&name, &request, Some(events))
                .await
                .map_err(instance_error)
        })
        .await;
    // 不论成败：装失败、取消后没删掉的目录照样列在实例库里；删掉了的下面连选中一起清。按快照的目录清，理由同删除实例。
    drop_namesake_pins(facade, petalfall.game_dir(), &name, task_id).await;
    match outcome {
        Ok(outcome) => {
            petalfall
                .settle_instance_marker(&name, marker, MarkerSettlement::Succeeded)
                .await
                .map_err(instance_error)?;
            Ok(install_result_dto(outcome))
        }
        Err(err) if err.is_cancelled() => {
            match petalfall.abandon_instance(&name).await {
                // 目录删掉了，前端入队时选中的它、用户固定的它都得去掉，否则下次启动选中一个不存在的实例。
                // 按快照的目录清，理由同删除实例。清不掉只记日志：返回给前端的仍是取消本身。
                Ok(()) => {
                    if let Err(forget_err) = facade
                        .update_if_changed(|p| p.forget_moved_instance(&name, petalfall.game_dir()))
                        .await
                    {
                        tracing::error!(
                            task_id,
                            name,
                            error = %petalfall_base::error_with_causes(&forget_err),
                            "取消的新建实例已删掉，配置里对它的引用没能清掉"
                        );
                    }
                }
                Err(abandon_err) => {
                    tracing::warn!(name, error = %abandon_err, "取消后删除实例目录失败，改为记下已取消");
                    settle_quietly(&petalfall, &name, marker, MarkerSettlement::Cancelled).await;
                }
            }
            Err(err)
        }
        Err(err) => {
            settle_quietly(&petalfall, &name, marker, failed(&err)).await;
            Err(err)
        }
    }
}

/// 补全实例：新建没装完的照当初的内容重装，其余按现有版本 JSON 补齐缺失文件。长任务，可取消；
/// 结局写进未完成标记（成功即清除）。
///
/// `reinstall_loader`（前端传 `reinstallLoader`）为 true 时把版本 JSON 里读出的加载器原样重装一遍，版本号、
/// Mod、配置与存档不变；读不出能原样装回的内容时报 `instance_failed`。占用与补全相同。缺省按 false：
/// 旧任务表里重放的补全任务没有这个键。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它（切换目录后重试）就报
/// `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repair_instance(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    reinstall_loader: Option<bool>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<RepairResultDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = if reinstall_loader.unwrap_or(false) {
        reinstall_loader_with(
            &facade,
            &tasks,
            &locks,
            &task_id,
            &game_dir,
            &id,
            events.sink(),
        )
        .await
    } else {
        repair_instance_with(
            &facade,
            &tasks,
            &locks,
            &task_id,
            &game_dir,
            &id,
            events.sink(),
        )
        .await
    };
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn repair_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    events: &EventSink,
) -> Result<RepairResultDto, CommandError> {
    run_repair(facade, tasks, locks, task_id, game_dir, id, false, events).await
}

pub(crate) async fn reinstall_loader_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    events: &EventSink,
) -> Result<RepairResultDto, CommandError> {
    run_repair(facade, tasks, locks, task_id, game_dir, id, true, events).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_repair(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    reinstall_loader: bool,
    events: &EventSink,
) -> Result<RepairResultDto, CommandError> {
    let petalfall = facade.snapshot().await;
    // 先于占锁：换了目录时该报的是目录换了，而不是新目录里同名实例或它的基底在忙。
    ensure_game_dir(&petalfall, game_dir)?;
    // 传统布局的加载器实例把客户端 jar 与 natives 补进继承链根的目录：补全期间基底不能被删、改名、补全、移走或启动
    // （游戏映射着 natives，补到一半会报 IO 错误）。依赖检查只在删除、改名、移动动手那一刻扫一次，挡不住补全中途的这些操作。
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire_with_chain(id, InstanceActivity::Repairing, async {
            petalfall.repair_chain(id).await.map_err(instance_error)
        })
        .await?;
    let task = tasks.register(task_id)?;
    let petalfall = petalfall
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let begun = if reinstall_loader {
        petalfall.begin_loader_reinstall(id).await
    } else {
        petalfall.begin_repair(id).await
    };
    let (plan, marker) = begun.map_err(instance_error)?;
    let outcome = task
        .run(async {
            petalfall
                .repair_instance(id, &plan, Some(events))
                .await
                .map_err(instance_error)
        })
        .await;
    match outcome {
        Ok(outcome) => {
            petalfall
                .settle_instance_marker(id, marker, MarkerSettlement::Succeeded)
                .await
                .map_err(instance_error)?;
            Ok(repair_result_dto(outcome))
        }
        Err(err) => {
            let settlement = if err.is_cancelled() {
                MarkerSettlement::Cancelled
            } else {
                failed(&err)
            };
            settle_quietly(&petalfall, id, marker, settlement).await;
            Err(err)
        }
    }
}

pub(crate) fn failed(err: &CommandError) -> MarkerSettlement {
    MarkerSettlement::Failed(MarkerError {
        code: err.code.to_owned(),
        message: err.message.clone(),
    })
}

/// 失败与取消后记结局：这时要返回给前端的是任务本身的错误，记结局再失败只能留日志。
pub(crate) async fn settle_quietly(
    petalfall: &Petalfall,
    id: &str,
    marker: IncompleteMarker,
    settlement: MarkerSettlement,
) {
    if let Err(err) = petalfall
        .settle_instance_marker(id, marker, settlement)
        .await
    {
        tracing::error!(id, error = %err, "记录实例未完成标记失败");
    }
}

// ---------------------------------------------------------------- 新实例的默认设置

/// 默认设置（模板）的现状：有哪些文件、从哪个实例保存来的、配置里开没开。
#[tauri::command]
pub async fn template_info(facade: State<'_, Facade>) -> Result<TemplateInfoDto, CommandError> {
    template_info_with(&facade).await
}

pub(crate) async fn template_info_with(facade: &Facade) -> Result<TemplateInfoDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .template_info()
        .await
        .map_err(instance_error)?
        .into())
}

/// 把实例工作目录里的 options.txt、服务器列表等设置文件存成默认设置，整份替换旧的，返回新的状态。
///
/// 只读实例，但改名、删除、新建、补全期间实例目录会被挪走，所以以「改动」占住实例；游戏运行中可以
/// 保存，读的是此刻磁盘上的文件。实例里一个设置文件都没有时报 `template_source_empty`。
#[tauri::command]
pub async fn save_instance_as_template(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<TemplateInfoDto, CommandError> {
    save_instance_as_template_with(&facade, &locks, &id).await
}

pub(crate) async fn save_instance_as_template_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<TemplateInfoDto, CommandError> {
    // 先于占锁校验：不安全的 id 不该在互斥表里留下一行，报错形状与门面的 InvalidId 相同。
    if !is_safe_instance_id(id) {
        return Err(CoreError::from(InstanceError::InvalidId { id: id.to_owned() }).into());
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall
        .save_template_from_instance(id)
        .await
        .map_err(instance_error)?
        .into())
}

/// 清除默认设置；本来就没有也算成功。返回清除后的状态。
#[tauri::command]
pub async fn clear_template(facade: State<'_, Facade>) -> Result<TemplateInfoDto, CommandError> {
    clear_template_with(&facade).await
}

pub(crate) async fn clear_template_with(facade: &Facade) -> Result<TemplateInfoDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .clear_template()
        .await
        .map_err(instance_error)?
        .into())
}

// ---------------------------------------------------------------- 新建页的元数据

/// 版本清单，每个版本附带可安装的加载器。断网时退回上次的缓存，并给出缓存时刻与原因。
#[tauri::command]
pub async fn list_manifest(facade: State<'_, Facade>) -> Result<ManifestDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(manifest_dto(petalfall.manifest_overview().await?))
}

/// 某加载器对某游戏版本的全部可用版本，新的在前。
#[tauri::command]
pub async fn list_loader_versions(
    loader: String,
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<Vec<LoaderVersionDto>, CommandError> {
    let choice = parse_loader_choice(&loader)?;
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .list_loader_versions(choice, &mc_version)
        .await?
        .into_iter()
        .map(|v| LoaderVersionDto {
            version: v.version,
            stable: v.stable,
        })
        .collect())
}

/// 某游戏版本能安装的 OptiFine 正式版，新的在前。给了 `loader` 与 `loader_version` 时附上每一版能否与这个加载器版本
/// 一起安装；原版两项都不给。断网时退回上次的缓存，没有缓存时报错。
#[tauri::command]
pub async fn list_optifine_builds(
    mc_version: String,
    loader: Option<String>,
    loader_version: Option<String>,
    facade: State<'_, Facade>,
) -> Result<Vec<OptiFineBuildDto>, CommandError> {
    let loader = loader.as_deref().map(parse_loader_choice).transpose()?;
    let target = loader.map(LoaderChoice::kind).zip(loader_version);
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .list_optifine_builds(&mc_version)
        .await?
        .into_iter()
        .map(|build| OptiFineBuildDto {
            loader_fit: target.as_ref().map(|(kind, version)| {
                match build.forge.fit(*kind, version) {
                    LoaderFit::Fits => LoaderFitDto::Fits,
                    LoaderFit::NeedsNewer => LoaderFitDto::NeedsNewer,
                    LoaderFit::Unsupported => LoaderFitDto::Unsupported,
                }
            }),
            edition: build.edition,
        })
        .collect())
}

/// 新建这个游戏版本的实例需要的 Java 主版本。
#[tauri::command]
pub async fn required_java(
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<u32, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.required_java(&mc_version).await?)
}

/// 新建这个游戏版本的实例要的 Java 主版本与全新下载体积。版本清单不带这两项，每个版本取一次
/// 版本 JSON 后在进程内缓存，版本列表按选中行逐个查询即可。
#[tauri::command]
pub async fn version_requirements(
    mc_version: String,
    facade: State<'_, Facade>,
) -> Result<VersionRequirementsDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let requirements = petalfall.version_requirements(&mc_version).await?;
    Ok(VersionRequirementsDto {
        java_major: requirements.java_major,
        download_bytes: requirements.download_bytes,
    })
}
