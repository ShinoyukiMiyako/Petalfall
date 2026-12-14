//! 升级游戏版本：预检、执行、读升级记录与回滚升级。执行是长任务，进度经 core-event 推送并带 `task_id`；取消时
//! 按升级记录退回到升级前，退回做完才返回。回滚升级是普通命令。

use std::collections::HashSet;
use std::num::NonZeroUsize;

use petalfall_core::{
    EventSink, GameSessions, LookupFailure, MigrationChoice, ModMigration, ModMigrationItem,
    ModSource, ModVersionInfo, RecordedBackup, RevertOutcome, UpgradeOutcome, UpgradePreview,
    UpgradeRecord, UpgradeRequest, UpgradeStage, UpgradeTarget,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::commands::error::upgrade_blocker_json;
use crate::commands::instance_clone::{clone_preview_dto, ClonePreviewDto};
use crate::commands::instances::{
    check_world, ensure_shared_saves_readable, install_spec_dto, instance_error, invalid_field,
    parse_loader_choice, InstallSpecDto, InstanceActivity, InstanceLocks,
};
use crate::commands::launch::RunningGame;
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 升级目标。嵌套字段 snake_case。
#[derive(Debug, Clone, Deserialize)]
pub struct UpgradeTargetArg {
    pub mc_version: String,
    /// fabric / quilt / forge / neoforge；原版为 null。
    pub loader: Option<String>,
    pub loader_version: Option<String>,
}

/// 玩家对一个 Mod 的选择：更新到 `mod_version_id`。
#[derive(Debug, Clone, Deserialize)]
pub struct MigrationChoiceArg {
    pub file_name: String,
    pub mod_version_id: String,
}

/// 一个 Mod 没查出结果的原因。`error` 与命令错误同形状。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LookupFailureDto {
    /// 平台上的版本过多，没能全部读取，读到的部分里没有适配目标的。
    Truncated,
    Error {
        error: CommandError,
    },
}

/// 一个 Mod 迁到目标上的结论，各项的含义见 [`ModMigration`]。
// 一次预检每个 Mod 一条，随即序列化给前端，不值得为体积差把版本装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModMigrationDto {
    Keep,
    Migrate {
        to: ModVersionInfo,
        unverified: bool,
    },
    Unadapted,
    Unidentified,
    LookupFailed {
        reason: LookupFailureDto,
    },
}

/// 预检里的一行 Mod。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModMigrationItemDto {
    pub file_name: String,
    pub enabled: bool,
    pub title: Option<String>,
    pub source: Option<ModSource>,
    /// 这个 jar 是 OptiFine 本身，见 [`ModMigrationItem::optifine`]。
    pub optifine: bool,
    pub migration: ModMigrationDto,
}

/// 升级前的预检结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpgradePreviewDto {
    pub id: String,
    /// 当前装的是什么；读不出来为 null。
    pub current: Option<InstallSpecDto>,
    pub target: InstallSpecDto,
    pub isolated: bool,
    /// saves 下的存档文件夹名，就地升级前逐个备份。
    pub worlds: Vec<String>,
    pub saves_bytes: u64,
    pub mods: Vec<ModMigrationItemDto>,
    /// 拦着升级的问题，每项形状同 [`upgrade_blocker_json`](crate::commands::error::upgrade_blocker_json)。
    pub blockers: Vec<Value>,
    /// 先复制再升级时，复制那一步的预检。
    pub clone: ClonePreviewDto,
}

/// 一个没能更新的 Mod：已停用。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModFailureDto {
    pub file_name: String,
    pub reason: String,
}

/// 一次升级的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpgradeOutcomeDto {
    pub id: String,
    pub from: InstallSpecDto,
    pub to: InstallSpecDto,
    pub backed_up: Vec<RecordedBackup>,
    /// 更新成了的 Mod（新文件名）。
    pub migrated: Vec<String>,
    /// 停用了的 Mod（停用后的文件名），含更新失败后停用的。
    pub disabled: Vec<String>,
    pub failed: Vec<ModFailureDto>,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

/// 实例最近一次升级的记录。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpgradeRecordDto {
    pub started_at: u64,
    pub from: InstallSpecDto,
    pub to: InstallSpecDto,
    pub stage: UpgradeStage,
    /// 这次升级更新了几个 Mod（记录里更新事件的条数）。
    pub migrated: usize,
    /// 这次停用了几个 Mod。
    pub disabled: usize,
    pub world_backups: Vec<RecordedBackup>,
}

/// 一次回滚升级的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RevertOutcomeDto {
    pub id: String,
    pub rolled_back: usize,
    pub removed: Vec<String>,
    pub enabled: Vec<String>,
}

/// 前端给的升级目标转成门面的类型；加载器键不认识或请求不合法报 invalid_argument。
pub(crate) fn upgrade_target(arg: &UpgradeTargetArg) -> Result<UpgradeTarget, CommandError> {
    let target = UpgradeTarget {
        mc_version: arg.mc_version.clone(),
        loader: arg.loader.as_deref().map(parse_loader_choice).transpose()?,
        loader_version: arg.loader_version.clone(),
    };
    // 与新建同一套不联网的校验：Forge / NeoForge 必须给版本号，版本号要能当路径段。
    target.request().validate()?;
    Ok(target)
}

/// 目标转给前端的形状，与安装记录、未完成标记里的写法一致（加载器为小写键）。
fn target_dto(target: &UpgradeTarget) -> InstallSpecDto {
    InstallSpecDto {
        mc_version: target.mc_version.clone(),
        loader: target.loader.map(|choice| choice.key().to_owned()),
        loader_version: target.loader_version.clone(),
        optifine: None,
    }
}

fn mod_migration_item_dto(item: ModMigrationItem) -> ModMigrationItemDto {
    let migration = match item.migration {
        ModMigration::Keep => ModMigrationDto::Keep,
        ModMigration::Migrate { to, unverified } => ModMigrationDto::Migrate { to, unverified },
        ModMigration::Unadapted => ModMigrationDto::Unadapted,
        ModMigration::Unidentified => ModMigrationDto::Unidentified,
        ModMigration::LookupFailed { reason } => ModMigrationDto::LookupFailed {
            reason: match reason {
                LookupFailure::Truncated => LookupFailureDto::Truncated,
                // 预检查询时已记过日志，这里只换形状。
                LookupFailure::Error(err) => LookupFailureDto::Error {
                    error: CommandError::describe(&err),
                },
            },
        },
    };
    ModMigrationItemDto {
        file_name: item.file_name,
        enabled: item.enabled,
        title: item.title,
        source: item.source,
        optifine: item.optifine,
        migration,
    }
}

fn upgrade_preview_dto(preview: UpgradePreview) -> UpgradePreviewDto {
    UpgradePreviewDto {
        id: preview.id,
        current: preview.current.as_ref().map(install_spec_dto),
        target: target_dto(&preview.target),
        isolated: preview.isolated,
        worlds: preview.worlds,
        saves_bytes: preview.saves_bytes,
        mods: preview
            .mods
            .into_iter()
            .map(mod_migration_item_dto)
            .collect(),
        blockers: preview.blockers.iter().map(upgrade_blocker_json).collect(),
        clone: clone_preview_dto(preview.clone),
    }
}

fn upgrade_outcome_dto(outcome: UpgradeOutcome) -> UpgradeOutcomeDto {
    UpgradeOutcomeDto {
        id: outcome.id,
        from: install_spec_dto(&outcome.from),
        to: install_spec_dto(&outcome.to),
        backed_up: outcome.backed_up,
        migrated: outcome.migrated,
        disabled: outcome.disabled,
        failed: outcome
            .failed
            .into_iter()
            .map(|failure| ModFailureDto {
                file_name: failure.file_name,
                reason: failure.reason,
            })
            .collect(),
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

fn upgrade_record_dto(record: UpgradeRecord) -> UpgradeRecordDto {
    UpgradeRecordDto {
        started_at: record.started_at,
        from: install_spec_dto(&record.from),
        to: install_spec_dto(&record.to),
        stage: record.stage,
        // 记录里的 migrated 是更新成了的新文件名，一个 Mod 一条；随更新装进来的依赖只在 events 里，不算。
        migrated: record.migrated.len(),
        disabled: record.disabled.len(),
        world_backups: record.world_backups,
    }
}

fn revert_outcome_dto(outcome: RevertOutcome) -> RevertOutcomeDto {
    RevertOutcomeDto {
        id: outcome.id,
        rolled_back: outcome.rolled_back,
        removed: outcome.removed,
        enabled: outcome.enabled,
    }
}

/// 要更新的 Mod 文件名互不相同，要停用的也互不相同，两份名单不相交：同一个文件更新两次或又更新又停用，后一步会
/// 找不到前一步换掉的文件，在迁移半途失败、整次退回。
fn check_choices(request: &UpgradeRequest) -> Result<(), CommandError> {
    let mut migrating = HashSet::new();
    for choice in &request.migrations {
        if !migrating.insert(choice.file_name.as_str()) {
            return Err(invalid_field(
                "migrations",
                "duplicate",
                format!("要更新的 Mod 中 {} 出现了不止一次", choice.file_name),
            ));
        }
    }
    let mut disabling = HashSet::new();
    for file_name in &request.disable {
        if !disabling.insert(file_name.as_str()) {
            return Err(invalid_field(
                "disable",
                "duplicate",
                format!("要停用的 Mod 中 {file_name} 出现了不止一次"),
            ));
        }
        if migrating.contains(file_name.as_str()) {
            return Err(invalid_field(
                "disable",
                "overlap",
                format!("Mod {file_name} 不能既更新又停用"),
            ));
        }
    }
    Ok(())
}

/// 升级前的预检（联网），不写盘、不占实例。target 不合法报 invalid_argument。
#[tauri::command]
pub async fn preview_instance_upgrade(
    id: String,
    target: UpgradeTargetArg,
    facade: State<'_, Facade>,
) -> Result<UpgradePreviewDto, CommandError> {
    let target = upgrade_target(&target)?;
    let preview = facade
        .snapshot()
        .await
        .preview_instance_upgrade(&id, &target)
        .await
        .map_err(instance_error)?;
    Ok(upgrade_preview_dto(preview))
}

/// 升级游戏版本（长任务）。migrations 的文件名重复、disable 有重复或与 migrations 相交报 invalid_argument
/// （detail.field 为 migrations 或 disable）；被拦下报 instance_upgrade_blocked；其余同 clone_instance。
///
/// `carry_worlds`（前端传 `carryWorlds`，可省）给了时，不隔离的实例先把共用存档里这几个（文件夹名）连同游戏设置
/// 文件复制进自己的目录、开启隔离，再升级，见 [`UpgradeRequest::carry_worlds`]。存档名不是单个路径段报
/// invalid_argument（detail.field 为 world）；占用规则同复制存档：别的不隔离实例开着游戏、或有实例正往共用存档里写
/// 时报 instance_busy。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn upgrade_instance(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    target: UpgradeTargetArg,
    migrations: Vec<MigrationChoiceArg>,
    disable: Vec<String>,
    backup_worlds: bool,
    carry_worlds: Option<Vec<String>>,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    running: State<'_, RunningGame>,
) -> Result<UpgradeOutcomeDto, CommandError> {
    let request = UpgradeRequest {
        id,
        target: upgrade_target(&target)?,
        migrations: migrations
            .into_iter()
            .map(|choice| MigrationChoice {
                file_name: choice.file_name,
                mod_version_id: choice.mod_version_id,
            })
            .collect(),
        disable,
        backup_worlds,
        carry_worlds,
    };
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = upgrade_instance_with(
        &facade,
        &tasks,
        &locks,
        running.sessions(),
        &task_id,
        &game_dir,
        request,
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn upgrade_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    sessions: &GameSessions,
    task_id: &str,
    game_dir: &str,
    request: UpgradeRequest,
    events: &EventSink,
) -> Result<UpgradeOutcomeDto, CommandError> {
    check_choices(&request)?;
    for world in request.carry_worlds.iter().flatten() {
        check_world(world)?;
    }
    let petalfall = facade.snapshot().await;
    // 先于占锁：换了目录时该报的是目录换了，而不是新目录里的同名实例在忙。
    ensure_game_dir(&petalfall, game_dir)?;
    // 只占实例自己：安装把版本 JSON、客户端 jar 与安装记录写进实例目录，不碰别的版本。
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(&request.id, InstanceActivity::Upgrading)?;
    // 转隔离要从共用存档里复制，别的不隔离实例同样用着它们。
    if request.carry_worlds.is_some() {
        ensure_shared_saves_readable(&petalfall, locks, sessions, &request.id).await?;
    }
    let task = tasks.register(task_id)?;
    let petalfall = petalfall
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    // 不走 TaskHandle::run：门面在各阶段自己看令牌，取消或失败时按升级记录退回、退回做完才返回。宽限期满丢弃 future
    // 会让退回停在半途，留下版本 JSON 已换、Mod 未动的实例，实例占用却已放开。
    let outcome = petalfall
        .upgrade_instance_files(&request, Some(events))
        .await
        .map_err(instance_error)?;
    Ok(upgrade_outcome_dto(outcome))
}

/// 实例最近一次升级的记录，没有为 null。
#[tauri::command]
pub async fn get_upgrade_record(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Option<UpgradeRecordDto>, CommandError> {
    get_upgrade_record_with(&facade, &id).await
}

async fn get_upgrade_record_with(
    facade: &Facade,
    id: &str,
) -> Result<Option<UpgradeRecordDto>, CommandError> {
    let record = facade
        .snapshot()
        .await
        .upgrade_record(id)
        .await
        .map_err(instance_error)?;
    Ok(record.map(upgrade_record_dto))
}

/// 回滚最近一次升级（普通命令，不是长任务）。实例以 upgrading 占住。
#[tauri::command]
pub async fn revert_instance_upgrade(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<RevertOutcomeDto, CommandError> {
    let outcome = revert_instance_upgrade_with(&facade, &locks, &id).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

async fn revert_instance_upgrade_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<RevertOutcomeDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Upgrading)?;
    let outcome = petalfall
        .revert_instance_upgrade(id)
        .await
        .map_err(instance_error)?;
    Ok(revert_outcome_dto(outcome))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use petalfall_core::{
        CoreError, CoreEvent, IncompleteOutcome, InstallSpec, IsolationPolicy, MarkerError,
        MarkerStore, Petalfall, PetalfallConfig,
    };
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::commands::error::code;
    use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};

    struct Env {
        dir: tempfile::TempDir,
        facade: Facade,
    }

    impl Env {
        /// 一个游戏目录、一个原版正式版实例 1.21.1。隔离策略关闭：原版实例不隔离。
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let game_dir = dir.path().join(".minecraft");
            let mut petalfall = Petalfall::open(
                PetalfallConfig {
                    game_directory: Some(game_dir.clone()),
                    ..PetalfallConfig::default()
                },
                dir.path().to_path_buf(),
                dir.path().join("config.json"),
            )
            .unwrap();
            petalfall.set_isolation_policy(IsolationPolicy::Disabled);
            let instance = game_dir.join("versions").join(ID);
            std::fs::create_dir_all(&instance).unwrap();
            std::fs::write(
                instance.join(format!("{ID}.json")),
                format!(r#"{{"id":"{ID}","type":"release","mainClass":"M"}}"#),
            )
            .unwrap();
            Self {
                facade: Facade::new(petalfall),
                dir,
            }
        }

        fn game_dir(&self) -> PathBuf {
            self.dir.path().join(".minecraft")
        }

        /// 全部实例目录的内容。门面核对游戏目录的数据格式记号时可能把记号写进游戏目录，所以走到门面的用例只比这里。
        fn versions(&self) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
            disk_state(&self.game_dir().join("versions"))
        }
    }

    const ID: &str = "1.21.1";

    /// 查询失败的原因带种类：列表被截断的没有参数，查询报错的带与命令错误同形状的 `error`。
    #[test]
    fn lookup_failures_reach_the_frontend_with_a_kind() {
        let json = |reason| {
            let item = ModMigrationItem {
                file_name: "jei.jar.disabled".to_owned(),
                enabled: false,
                title: Some("JEI".to_owned()),
                source: None,
                optifine: false,
                migration: ModMigration::LookupFailed { reason },
            };
            serde_json::to_value(mod_migration_item_dto(item)).unwrap()
        };
        assert_eq!(
            json(LookupFailure::Truncated),
            json!({
                "file_name": "jei.jar.disabled",
                "enabled": false,
                "title": "JEI",
                "source": null,
                "optifine": false,
                "migration": { "kind": "lookup_failed", "reason": { "kind": "truncated" } },
            })
        );
        let failed = json(LookupFailure::Error(CoreError::ConfigIo {
            path: PathBuf::from("D:/mc/a.json"),
            source: std::io::Error::other("磁盘故障"),
        }));
        let error = &failed["migration"]["reason"]["error"];
        assert_eq!(failed["migration"]["reason"]["kind"], "error");
        assert_eq!(error["code"], code::CONFIG_IO);
        assert_eq!(error["detail"]["causes"], json!(["磁盘故障"]));
    }

    fn request(migrations: &[&str], disable: &[&str]) -> UpgradeRequest {
        UpgradeRequest {
            id: ID.to_owned(),
            target: UpgradeTarget {
                mc_version: "1.21.4".to_owned(),
                loader: None,
                loader_version: None,
            },
            migrations: migrations
                .iter()
                .map(|file_name| MigrationChoice {
                    file_name: (*file_name).to_owned(),
                    mod_version_id: format!("v-{file_name}"),
                })
                .collect(),
            disable: disable.iter().map(|name| (*name).to_owned()).collect(),
            backup_worlds: true,
            carry_worlds: None,
        }
    }

    fn sink() -> (EventSink, tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) {
        tokio::sync::mpsc::unbounded_channel::<CoreEvent>()
    }

    async fn upgrade(
        env: &Env,
        tasks: &TaskRegistry,
        locks: &InstanceLocks,
        game_dir: &str,
        request: UpgradeRequest,
    ) -> Result<UpgradeOutcomeDto, CommandError> {
        let (events, _rx) = sink();
        upgrade_instance_with(
            &env.facade,
            tasks,
            locks,
            &GameSessions::new(None),
            "t",
            game_dir,
            request,
            &events,
        )
        .await
    }

    /// 同一个文件更新两次、停用两次、又更新又停用、要带走的存档名不是单个路径段：报 invalid_argument，detail 点出
    /// 哪一项、哪种问题；不登记任务、不占实例，盘上什么都没动。
    #[tokio::test]
    async fn conflicting_choices_are_rejected_before_anything_happens() {
        let env = Env::new();
        let game_dir = current_game_dir(&env.facade).await;
        let before = disk_state(env.dir.path());
        let (tasks, locks) = (TaskRegistry::default(), InstanceLocks::default());

        for (request, field, reason) in [
            (
                request(&["a.jar", "b.jar", "a.jar"], &[]),
                "migrations",
                "duplicate",
            ),
            (
                request(&["a.jar"], &["c.jar", "c.jar"]),
                "disable",
                "duplicate",
            ),
            (
                request(&["a.jar", "b.jar"], &["c.jar", "b.jar"]),
                "disable",
                "overlap",
            ),
            (
                UpgradeRequest {
                    carry_worlds: Some(vec!["家".into(), "../家".into()]),
                    ..request(&[], &[])
                },
                "world",
                "unsafe",
            ),
        ] {
            let err = upgrade(&env, &tasks, &locks, &game_dir, request)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
            assert_eq!(
                err.detail,
                Some(json!({ "field": field, "reason": reason })),
                "{err:?}"
            );
            assert_eq!(locks.activity(ID), None);
            assert!(!tasks.is_running("t"));
        }
        assert_eq!(disk_state(env.dir.path()), before);
    }

    /// 加载器键不认识：报 invalid_argument，detail 指向 loader。
    #[test]
    fn unknown_loader_is_rejected() {
        let err = upgrade_target(&UpgradeTargetArg {
            mc_version: "1.21.4".to_owned(),
            loader: Some("optifine".to_owned()),
            loader_version: Some("HD_U_J1".to_owned()),
        })
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(
            err.detail,
            Some(json!({ "field": "loader", "reason": "unknown" }))
        );
    }

    /// Forge 没给版本号、版本号不是单个路径段：与新建同样报 loader_version_not_found 与 install_unsafe_path；
    /// 合法的目标原样带回。
    #[test]
    fn target_is_validated_like_a_new_install() {
        let arg = |loader: Option<&str>, version: Option<&str>| UpgradeTargetArg {
            mc_version: "1.20.1".to_owned(),
            loader: loader.map(str::to_owned),
            loader_version: version.map(str::to_owned),
        };
        let err = upgrade_target(&arg(Some("forge"), None)).unwrap_err();
        assert_eq!(err.code, code::LOADER_VERSION_NOT_FOUND, "{err:?}");
        let err = upgrade_target(&arg(Some("neoforge"), Some("../47.1"))).unwrap_err();
        assert_eq!(err.code, code::INSTALL_UNSAFE_PATH, "{err:?}");

        let target = upgrade_target(&arg(Some("neoforge"), Some("47.1.106"))).unwrap();
        assert_eq!(
            target,
            UpgradeTarget {
                mc_version: "1.20.1".to_owned(),
                loader: Some(petalfall_core::LoaderChoice::NeoForge),
                loader_version: Some("47.1.106".to_owned()),
            }
        );
    }

    /// 实例在运行或在改动 Mod：升级与回滚升级都报 instance_busy，detail 带上挡路的那件事；不登记任务，盘上不动。
    #[tokio::test]
    async fn upgrade_and_revert_wait_for_other_work_on_the_instance() {
        let env = Env::new();
        let game_dir = current_game_dir(&env.facade).await;
        let before = disk_state(env.dir.path());
        let (tasks, locks) = (TaskRegistry::default(), InstanceLocks::default());

        for (activity, key) in [
            (InstanceActivity::Running, "running"),
            (InstanceActivity::Modifying, "modifying"),
        ] {
            let held = locks.acquire(ID, activity).unwrap();
            let err = upgrade(&env, &tasks, &locks, &game_dir, request(&[], &[]))
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY, "{err:?}");
            assert_eq!(err.detail, Some(json!({ "id": ID, "activity": key })));
            assert!(!tasks.is_running("t"));

            let err = revert_instance_upgrade_with(&env.facade, &locks, ID)
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INSTANCE_BUSY, "{err:?}");
            assert_eq!(err.detail, Some(json!({ "id": ID, "activity": key })));
            drop(held);
            assert_eq!(locks.activity(ID), None);
        }
        assert_eq!(disk_state(env.dir.path()), before);
    }

    /// 切换游戏目录后重试：报 game_dir_changed，不占实例、不登记任务，盘上不动。
    #[tokio::test]
    async fn upgrade_retried_after_switching_directories_is_refused() {
        let env = Env::new();
        let before = disk_state(env.dir.path());
        let other = tempfile::tempdir().unwrap();
        let expected = other.path().join(".minecraft").display().to_string();
        let (tasks, locks) = (TaskRegistry::default(), InstanceLocks::default());

        let err = upgrade(&env, &tasks, &locks, &expected, request(&["a.jar"], &[]))
            .await
            .unwrap_err();

        assert_game_dir_changed(&err, &expected, &env.game_dir());
        assert_eq!(locks.activity(ID), None);
        assert!(!tasks.is_running("t"));
        assert_eq!(disk_state(env.dir.path()), before);
    }

    /// 不隔离的实例：报 instance_upgrade_blocked，detail 为 { id, blocker: { kind: not_isolated } }；实例原样，
    /// 占用与任务随之放开。
    #[tokio::test]
    async fn non_isolated_instance_is_blocked() {
        let env = Env::new();
        let game_dir = current_game_dir(&env.facade).await;
        let before = env.versions();
        let (tasks, locks) = (TaskRegistry::default(), InstanceLocks::default());

        let err = upgrade(&env, &tasks, &locks, &game_dir, request(&[], &[]))
            .await
            .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_UPGRADE_BLOCKED, "{err:?}");
        assert_eq!(
            err.detail,
            Some(json!({ "id": ID, "blocker": { "kind": "not_isolated" } }))
        );
        assert_eq!(locks.activity(ID), None);
        assert!(!tasks.is_running("t"));
        assert_eq!(env.versions(), before);
    }

    /// 没升级过的实例：读记录为 null，回滚升级报 upgrade_not_revertible，detail 带 id 与原因。
    #[tokio::test]
    async fn instance_without_record_cannot_be_reverted() {
        let env = Env::new();
        let before = env.versions();
        let locks = InstanceLocks::default();

        assert_eq!(
            get_upgrade_record_with(&env.facade, ID).await.unwrap(),
            None
        );
        let err = revert_instance_upgrade_with(&env.facade, &locks, ID)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::UPGRADE_NOT_REVERTIBLE, "{err:?}");
        let detail = err.detail.unwrap();
        assert_eq!(detail["id"], json!(ID));
        assert!(
            detail["reason"].as_str().is_some_and(|r| !r.is_empty()),
            "{detail}"
        );
        assert_eq!(locks.activity(ID), None);
        assert_eq!(env.versions(), before);
    }

    /// 升级安装失败且退回也失败：命令错误归 instance_failed、正文带齐原失败与退回失败、未完成标记写成 Failed
    /// 且码与正文同命令错误完全一致，实例列表读到的也是这份 Failed 标记而不是 Pending。
    #[tokio::test]
    async fn upgrade_failure_with_failed_revert_settles_marker_matching_command_error() {
        struct BreakSnapshot(PathBuf);
        impl Respond for BreakSnapshot {
            fn respond(&self, _request: &Request) -> ResponseTemplate {
                let _ = std::fs::remove_file(&self.0);
                ResponseTemplate::new(500)
            }
        }

        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join(".minecraft");
        let mut petalfall = Petalfall::open(
            PetalfallConfig {
                game_directory: Some(game_dir.clone()),
                ..PetalfallConfig::default()
            },
            dir.path().to_path_buf(),
            dir.path().join("config.json"),
        )
        .unwrap()
        .with_manifest_url(format!("{}/manifest.json", server.uri()));
        petalfall.set_isolation_policy(IsolationPolicy::All);
        let instance = game_dir.join("versions").join(ID);
        std::fs::create_dir_all(&instance).unwrap();
        std::fs::write(
            instance.join(format!("{ID}.json")),
            format!(r#"{{"id":"{ID}","type":"release","clientVersion":"{ID}","mainClass":"M"}}"#),
        )
        .unwrap();
        std::fs::write(instance.join(format!("{ID}.jar")), b"client").unwrap();
        let snapshot_jar = instance
            .join(".petalfall")
            .join("upgrade")
            .join("client.jar");
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(BreakSnapshot(snapshot_jar))
            .mount(&server)
            .await;

        let env = Env {
            facade: Facade::new(petalfall),
            dir,
        };
        let current_dir = current_game_dir(&env.facade).await;
        let (tasks, locks) = (TaskRegistry::default(), InstanceLocks::default());

        let err = upgrade(&env, &tasks, &locks, &current_dir, request(&[], &[]))
            .await
            .unwrap_err();

        assert_eq!(err.code, code::INSTANCE_FAILED, "{err:?}");
        assert!(!err.is_cancelled());
        assert!(err.message.contains("manifest.json"), "{}", err.message);
        assert!(err.message.contains("client.jar"), "{}", err.message);
        let detail = err.detail.as_ref().expect("detail 应带退回失败与原因链");
        assert_eq!(detail["id"], json!(ID));
        assert!(detail["revert"]
            .as_str()
            .is_some_and(|text| text.contains("client.jar")));
        let marker = MarkerStore::for_version_dir(&instance)
            .load()
            .await
            .unwrap()
            .expect("退回失败时未完成标记仍留在盘上");
        assert_eq!(marker.outcome, IncompleteOutcome::Failed);
        assert_eq!(
            marker.error,
            Some(MarkerError {
                code: err.code.to_owned(),
                message: err.message.clone(),
            })
        );
        assert_eq!(locks.activity(ID), None);
        assert!(!tasks.is_running("t"));
    }

    /// 记录转给前端：更新与停用只给条数，安装内容不带 use_template，阶段与备份按前端约定的拼写。
    #[test]
    fn record_reaches_the_frontend_as_counts() {
        let spec = |mc: &str, loader: Option<&str>, version: Option<&str>| InstallSpec {
            mc_version: mc.to_owned(),
            loader: loader.map(str::to_owned),
            loader_version: version.map(str::to_owned),
            use_template: false,
            optifine: None,
        };
        let record = UpgradeRecord {
            version: 1,
            started_at: 1_764_000_000_000,
            from: spec("1.20.1", Some("fabric"), Some("0.15.11")),
            to: spec("1.21.1", Some("fabric"), Some("0.16.9")),
            stage: UpgradeStage::Migrating,
            history_mark: 4,
            events: vec!["e1".into(), "e2".into(), "e3".into()],
            migrated: vec!["sodium-0.6.jar".into(), "lithium-0.14.jar".into()],
            disabled: vec!["old.jar.disabled".into()],
            snapshot: Vec::new(),
            absent: Vec::new(),
            world_backups: vec![RecordedBackup {
                world: "生存".into(),
                file: "生存-20261202.zip".into(),
            }],
        };

        assert_eq!(
            serde_json::to_value(upgrade_record_dto(record)).unwrap(),
            json!({
                "started_at": 1_764_000_000_000u64,
                "from": { "mc_version": "1.20.1", "loader": "fabric", "loader_version": "0.15.11", "optifine": null },
                "to": { "mc_version": "1.21.1", "loader": "fabric", "loader_version": "0.16.9", "optifine": null },
                "stage": "migrating",
                "migrated": 2,
                "disabled": 1,
                "world_backups": [{ "world": "生存", "file": "生存-20261202.zip" }],
            })
        );
    }
}
