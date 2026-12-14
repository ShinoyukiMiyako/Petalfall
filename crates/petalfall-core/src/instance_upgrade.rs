//! 升级游戏版本：在已有实例上按新的游戏版本与加载器重装版本 JSON、客户端 jar 与安装记录，再按迁移预检的选择
//! 更新、停用 Mod。
//!
//! 动手之前把这三样存进升级记录的快照（[`crate::upgrade_record`]），安装失败或取消时照快照原样放回、Mod 不动；
//! 迁移写进 Mod 历史，事件 id 记进升级记录，整次回滚照记录退回。就地升级前逐个备份存档：存档一旦被新版本的
//! 游戏打开就升级了格式，回滚不动存档，备份是唯一的退路。
//!
//! 不隔离的实例与别的实例共用 mods 与 saves，不能单独升级；请求里带上要带走的存档时，先转成隔离再升级
//! （[`crate::upgrade_carry`]），原版实例装加载器就走这条路。

use std::fmt;
use std::path::{Path, PathBuf};

use petalfall_base::error_with_causes;
use petalfall_instance::{
    BackupKind, BrokenReason, FileFault, IncompleteKind, IncompleteMarker, IncompleteOutcome,
    InstallSpec, IsolationOverride, MarkerError, MarkerStore, VersionProbe, VersionScan,
    VersionSettingsStore, dir_footprint, discover_versions, list_worlds, probe_version,
};
use petalfall_version::identify_mc_version;

use crate::InstanceError;
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::event::{EventSink, InstallPhase};
use crate::facade::Petalfall;
use crate::instance_clone::{ClonePreview, NotReadyReason};
use crate::instance_install::{
    InstanceInstallOutcome, LoaderRefusal, PhaseAnnouncer, install_plan, now_millis,
    reinstallable_loader,
};
use crate::instances::{blocking_dependents, broken_reason_text, inheritance_root, read_marker};
use crate::mod_migration::{ModMigrationItem, UpgradeTarget};
use crate::modfs::{MODS_DIR, ledger_key, try_exists};
use crate::upgrade_record::{
    RecordedBackup, UpgradeRecord, UpgradeStage, begin_upgrade_record, save_upgrade_record,
};

/// 退回升级或清除未完成标记失败时写进未完成标记的错误码，与命令层对
/// [`CoreError::UpgradeRevertFailed`] 映射出的码（`instance_failed`）一致。
const UPGRADE_REVERT_FAILED_MARKER_CODE: &str = "instance_failed";

/// 读不出实例当前装的是什么。界面拿种类与参数按语言写句子，[`fmt::Display`] 是错误信息里的中文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurrentUnknownReason {
    /// 版本 JSON 用不了。
    Broken(BrokenReason),
    /// 装着的加载器读不出版本号。`loader` 是加载器显示名。
    LoaderVersion { loader: String },
    /// 游戏版本认不准：版本 JSON 里没写，只能从目录名里猜，不猜。
    GameVersion,
}

impl fmt::Display for CurrentUnknownReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CurrentUnknownReason::Broken(reason) => f.write_str(&broken_reason_text(reason)),
            CurrentUnknownReason::LoaderVersion { loader } => {
                write!(f, "无法读取 {loader} 的版本号")
            }
            CurrentUnknownReason::GameVersion => f.write_str("无法识别游戏版本号"),
        }
    }
}

/// 拦着升级的问题（不联网判定）。预检全列；执行前重新判定，遇到的第一个以
/// [`CoreError::InstanceUpgradeBlocked`](crate::CoreError::InstanceUpgradeBlocked) 报。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeBlocker {
    /// 实例有未完成标记，或版本 JSON 读不出来，先补全。
    NotReady { reason: NotReadyReason },
    /// 实例不隔离：mods、saves 在游戏目录根下，与其他实例共用。
    NotIsolated,
    /// 有别的实例以它为基底（`instances::blocking_dependents`）。
    HasDependents(Vec<String>),
    /// 装着 OptiFine 或 LiteLoader，升级装不回它们。`name` 是加载器显示名。
    ExternalLoader { name: String },
    /// 读不出当前的游戏版本或加载器版本号。
    CurrentUnknown { reason: CurrentUnknownReason },
    /// 目标与当前的游戏版本、加载器、加载器版本完全相同（目标没给加载器版本时不判）。
    SameAsCurrent,
}

impl fmt::Display for UpgradeBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpgradeBlocker::NotReady { reason } => write!(f, "实例需要先修复：{reason}"),
            UpgradeBlocker::NotIsolated => {
                f.write_str("实例未启用版本隔离，Mod 与存档和其他实例共用")
            }
            UpgradeBlocker::HasDependents(ids) => {
                write!(f, "被其他实例依赖：{}", ids.join("、"))
            }
            UpgradeBlocker::ExternalLoader { name } => write!(
                f,
                "已安装 {name}，升级只支持 Fabric、Quilt、Forge 与 NeoForge"
            ),
            UpgradeBlocker::CurrentUnknown { reason } => {
                write!(f, "无法读取当前的游戏版本或加载器：{reason}")
            }
            UpgradeBlocker::SameAsCurrent => f.write_str("目标与当前版本相同"),
        }
    }
}

/// 升级前的预检（含逐个 Mod 的结论），联网。
#[derive(Debug)]
pub struct UpgradePreview {
    pub id: String,
    /// 当前装的是什么；读不出来为 None（此时 blockers 里有 CurrentUnknown 或 ExternalLoader）。
    pub current: Option<InstallSpec>,
    pub target: UpgradeTarget,
    pub isolated: bool,
    /// saves 下读得出来的存档文件夹名，就地升级前逐个备份。
    pub worlds: Vec<String>,
    /// saves 的总字节数（估备份要的空间与时间）。
    pub saves_bytes: u64,
    pub mods: Vec<ModMigrationItem>,
    pub blockers: Vec<UpgradeBlocker>,
    /// 先复制再升级时，复制那一步的预检。
    pub clone: ClonePreview,
}

/// 玩家对一个 Mod 的选择：更新到 `mod_version_id`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationChoice {
    pub file_name: String,
    pub mod_version_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeRequest {
    pub id: String,
    pub target: UpgradeTarget,
    /// 要更新的 Mod，文件名互不相同。
    pub migrations: Vec<MigrationChoice>,
    /// 要停用的 Mod（磁盘文件名），与 migrations 不相交。
    pub disable: Vec<String>,
    /// 动手前逐个备份存档。就地升级为 true；在副本上升级为 false（原实例的存档就是备份）。
    pub backup_worlds: bool,
    /// 实例不隔离时先转成隔离：把共用 `saves` 下这几个存档（文件夹名，可以一个都不选）连同游戏设置文件（与切换隔离
    /// 同一张白名单）复制进实例自己的目录，隔离设为开启，再升级。这时不备份存档：共用目录里的原件不动，就是升级前的那一份。为 None 时
    /// 不隔离的实例照旧被拦下；实例已经隔离时不看。
    pub carry_worlds: Option<Vec<String>>,
}

/// 一个没能更新的 Mod：已停用，原因写给人看。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModFailure {
    pub file_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeOutcome {
    pub id: String,
    pub from: InstallSpec,
    pub to: InstallSpec,
    pub backed_up: Vec<RecordedBackup>,
    /// 更新成了的 Mod（新文件名）。
    pub migrated: Vec<String>,
    /// 停用了的 Mod（停用后的磁盘文件名），含玩家选的与更新失败后停用的。
    pub disabled: Vec<String>,
    /// 更新失败的 Mod，都已停用。升级前启用着的也记在 disabled 里；本就停用着的不进 disabled：disabled 是回滚时
    /// 要重新启用的名单，记进去会在回滚时把玩家自己停用的 Mod 启用。
    pub failed: Vec<ModFailure>,
    /// 没下完、先放过的资源文件数，启动前会再补。
    pub missing_assets: usize,
}

/// 不联网的那一段判定：预检与执行共用，执行时据此拿到升级前的规格与工作目录。
struct Inspection {
    /// 版本 JSON 读不出来、加载器认不出来时为 `None`（拦截项里有对应的一条）。
    current: Option<InstallSpec>,
    /// 版本 JSON 读不出来时定不了工作目录，为 `None`。
    working_dir: Option<PathBuf>,
    isolated: bool,
    blockers: Vec<UpgradeBlocker>,
}

/// 判定之后、动手之前定下来的几样：升级前的规格、迁移 Mod 用的工作目录、实例目录与要备份的存档。
struct Prepared {
    from: InstallSpec,
    working_dir: PathBuf,
    instance_dir: PathBuf,
    worlds: Vec<String>,
}

/// 迁移阶段的进展：更新、停用一个就记一次，中途失败时照它退回已做的部分。
struct Migration {
    migrated: Vec<String>,
    disabled: Vec<String>,
    failed: Vec<ModFailure>,
}

impl Petalfall {
    /// 预检：拦截项、存档与逐个 Mod 的结论，外加先复制再升级时复制那一步的预检。联网，不写盘。
    ///
    /// 先以「使用」方式核对数据格式记号；目标不合法（Forge / NeoForge 没给版本号、版本号不是安全的路径段）报错；
    /// 实例不在报 [`CoreError::VersionNotInstalled`]。实例需要先修复、读不出当前装的是什么、不隔离时不查 Mod，省一轮
    /// 网络。
    pub async fn preview_instance_upgrade(
        &self,
        id: &str,
        target: &UpgradeTarget,
    ) -> Result<UpgradePreview> {
        self.guard_game_dir(GuardMode::Use).await?;
        target.request().validate()?;
        let inspection = self.inspect_upgrade(id, target).await?;
        let (worlds, saves_bytes) = match &inspection.working_dir {
            Some(working_dir) => {
                let saves = working_dir.join("saves");
                let worlds = list_worlds(&saves).await?;
                let (bytes, _) = dir_footprint(&saves).await?;
                (
                    worlds.into_iter().map(|world| world.dir_name).collect(),
                    bytes,
                )
            }
            None => (Vec::new(), 0),
        };
        let unknown_current = inspection.blockers.iter().any(|blocker| {
            matches!(
                blocker,
                UpgradeBlocker::NotReady { .. }
                    | UpgradeBlocker::CurrentUnknown { .. }
                    | UpgradeBlocker::ExternalLoader { .. }
            )
        });
        // 不隔离时 mods 是共用的，不查：转成隔离之后实例用自己目录里的，而不隔离就说明那里是空的。
        let mods = if unknown_current || !inspection.isolated {
            Vec::new()
        } else {
            self.plan_mod_migration(id, target).await?
        };
        let clone = self.preview_instance_clone(id).await?;
        Ok(UpgradePreview {
            id: id.to_owned(),
            current: inspection.current,
            target: target.clone(),
            isolated: inspection.isolated,
            worlds,
            saves_bytes,
            mods,
            blockers: inspection.blockers,
            clone,
        })
    }

    /// 执行：备份存档（按请求）、存快照写升级记录、安装目标版本、更新与停用 Mod。失败或取消时按升级记录退回，
    /// 再报原来的错（取消报 Cancelled）。
    ///
    /// 备份在写升级记录之前：任一备份失败整次不开工，实例什么都没改。安装期间未完成标记记的是升级前的规格，
    /// 进程中途被结束时补全照它装回，此时 Mod 还没动，两边一致。单个 Mod 更新失败不让整次失败：它被停用并记进
    /// [`UpgradeOutcome::failed`]，实例照样能启动；停用失败则整次退回。
    ///
    /// 带着 [`UpgradeRequest::carry_worlds`] 升级不隔离的实例时，先转成隔离（第一步），之后任何一步失败或取消，按升级
    /// 记录退回之后再退回转隔离这一步，共用目录里的什么都没动过。
    pub async fn upgrade_instance_files(
        &self,
        request: &UpgradeRequest,
        events: Option<&EventSink>,
    ) -> Result<UpgradeOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let id = request.id.as_str();
        let install = request.target.request();
        install.validate()?;
        let inspection = self.inspect_upgrade(id, &request.target).await?;
        let carry = request
            .carry_worlds
            .as_deref()
            .filter(|_| !inspection.isolated);
        if let Some(blocker) = inspection
            .blockers
            .into_iter()
            .find(|blocker| carry.is_none() || *blocker != UpgradeBlocker::NotIsolated)
        {
            return Err(CoreError::InstanceUpgradeBlocked {
                id: id.to_owned(),
                blocker,
            });
        }
        let from = inspection
            .current
            .expect("没有拦截项时当前装的是什么一定读得出");
        let working_dir = inspection
            .working_dir
            .expect("没有拦截项时版本 JSON 读得出，工作目录定得下");
        let instance_dir = self.existing_instance_dir(id).await?;

        let worlds: Vec<String> = if request.backup_worlds && carry.is_none() {
            list_worlds(&working_dir.join("saves"))
                .await?
                .into_iter()
                .map(|world| world.dir_name)
                .collect()
        } else {
            Vec::new()
        };
        let migrating = !request.migrations.is_empty() || !request.disable.is_empty();
        let mut plan = Vec::new();
        if carry.is_some() {
            plan.push(InstallPhase::UpgradeCarry);
        }
        if !worlds.is_empty() {
            plan.push(InstallPhase::UpgradeBackup);
        }
        plan.extend(install_plan(&install));
        if migrating {
            plan.push(InstallPhase::UpgradeMods);
        }
        let announcer = PhaseAnnouncer::new(events, plan);

        let Some(carry) = carry else {
            let prepared = Prepared {
                from,
                working_dir,
                instance_dir,
                worlds,
            };
            return self
                .upgrade_prepared(request, prepared, &announcer, events)
                .await;
        };
        announcer.enter(InstallPhase::UpgradeCarry);
        let carried = self
            .carry_into_instance(id, &working_dir, &instance_dir, carry, events)
            .await?;
        let prepared = Prepared {
            from,
            // 转成隔离之后，实例的工作目录就是实例目录。
            working_dir: instance_dir.clone(),
            instance_dir: instance_dir.clone(),
            worlds,
        };
        match self
            .upgrade_prepared(request, prepared, &announcer, events)
            .await
        {
            Ok(outcome) => Ok(outcome),
            Err(err) => Err(self.undo_carry(id, &instance_dir, carried, err).await),
        }
    }

    /// 动手的部分：备份存档（按 `prepared.worlds`）、存快照写升级记录、安装目标版本、更新与停用 Mod，失败或取消时按
    /// 升级记录退回。
    async fn upgrade_prepared(
        &self,
        request: &UpgradeRequest,
        prepared: Prepared,
        announcer: &PhaseAnnouncer,
        events: Option<&EventSink>,
    ) -> Result<UpgradeOutcome> {
        let id = request.id.as_str();
        let install = request.target.request();
        let Prepared {
            from,
            working_dir,
            instance_dir,
            worlds,
        } = prepared;

        let mut backups = Vec::with_capacity(worlds.len());
        if !worlds.is_empty() {
            announcer.enter(InstallPhase::UpgradeBackup);
        }
        for world in worlds {
            let outcome = self
                .backup_world(id, &world, BackupKind::Manual, events)
                .await?;
            backups.push(RecordedBackup {
                world,
                file: outcome.backup.file,
            });
        }
        if self.is_cancelled() {
            return Err(InstanceError::Cancelled.into());
        }

        let history_mark = self.history_store(id).load().await?.events.len();
        let mut record = begin_upgrade_record(
            &instance_dir,
            id,
            &from,
            &install.spec(),
            history_mark,
            backups.clone(),
        )
        .await?;
        tracing::info!(id, ?from, to = ?install.spec(), "升级游戏版本：快照已存好，开始安装");
        let markers = MarkerStore::for_version_dir(&instance_dir);
        let pending =
            IncompleteMarker::pending(IncompleteKind::Install { spec: from.clone() }, now_millis());
        let (active_marker, installed) = match markers.save(&pending).await {
            Ok(()) => (
                Some(pending),
                self.install_instance_reporting(id, &install, events, announcer)
                    .await,
            ),
            Err(err) => (None, Err(err.into())),
        };
        let installed = match installed {
            Ok(outcome) => outcome,
            Err(err) => {
                return Err(self
                    .abandon_upgrade(id, &instance_dir, &record, active_marker, err)
                    .await);
            }
        };
        // 在清掉未完成标记之前：进程在这两步之间被结束时，补全照标记装回升级前的版本，隔离随之回到原样。
        if let Err(err) = self.keep_isolated(id, &instance_dir).await {
            return Err(self
                .abandon_upgrade(id, &instance_dir, &record, active_marker, err)
                .await);
        }
        if let Err(err) = markers.clear().await {
            return Err(self
                .abandon_upgrade(id, &instance_dir, &record, active_marker, err.into())
                .await);
        }
        record.to = installed_spec(&installed);
        record.stage = UpgradeStage::Migrating;
        if let Err(err) = save_upgrade_record(&instance_dir, &record).await {
            return Err(self
                .abandon_upgrade(id, &instance_dir, &record, None, err)
                .await);
        }

        if !request.migrations.is_empty() || !request.disable.is_empty() {
            announcer.enter(InstallPhase::UpgradeMods);
        }
        let migration = match self
            .migrate_mods(request, &working_dir, &instance_dir, &mut record, events)
            .await
        {
            Ok(migration) => migration,
            Err(err) => {
                return Err(self
                    .abandon_upgrade(id, &instance_dir, &record, None, err)
                    .await);
            }
        };
        // 报乱了步骤是程序缺陷，照失败退回：记录还没标完成，退回之后实例与升级前一致。
        if let Err(err) = announcer.check() {
            return Err(self
                .abandon_upgrade(id, &instance_dir, &record, None, err)
                .await);
        }
        record.stage = UpgradeStage::Done;
        if let Err(err) = save_upgrade_record(&instance_dir, &record).await {
            return Err(self
                .abandon_upgrade(id, &instance_dir, &record, None, err)
                .await);
        }
        tracing::info!(
            id,
            to = ?record.to,
            migrated = migration.migrated.len(),
            disabled = migration.disabled.len(),
            failed = migration.failed.len(),
            "升级游戏版本完成"
        );
        Ok(UpgradeOutcome {
            id: id.to_owned(),
            from,
            to: record.to,
            backed_up: backups,
            migrated: migration.migrated,
            disabled: migration.disabled,
            failed: migration.failed,
            missing_assets: installed.missing_assets,
        })
    }

    /// 拦截项与执行要用的几样事实。实例不在报 [`CoreError::VersionNotInstalled`]；设置文件读不出等真实故障照常报错。
    async fn inspect_upgrade(&self, id: &str, target: &UpgradeTarget) -> Result<Inspection> {
        let dir = self.existing_instance_dir(id).await?;
        let mut blockers = Vec::new();
        // NotReady 只报一句，先后同实例列表：版本 JSON 用不了时说它，否则看未完成标记。
        let version_readable = match probe_version(self.game_dir(), id).await {
            Ok(VersionProbe::Found(_)) => {
                if let Some(marker) = read_marker(&dir).await {
                    blockers.push(UpgradeBlocker::NotReady {
                        reason: NotReadyReason::Incomplete(Box::new(marker)),
                    });
                }
                true
            }
            Ok(VersionProbe::Broken(broken)) => {
                blockers.push(UpgradeBlocker::NotReady {
                    reason: NotReadyReason::Broken(broken.reason),
                });
                false
            }
            Err(err) => {
                let fault = FileFault::new(&dir.join(format!("{id}.json")), &err);
                blockers.push(UpgradeBlocker::NotReady {
                    reason: NotReadyReason::Broken(BrokenReason::Unreadable(fault)),
                });
                false
            }
        };
        let (working_dir, isolated) = if version_readable {
            let resolved = self.resolve_working_dir(id).await?;
            (Some(resolved.working_dir), resolved.isolated)
        } else {
            (None, false)
        };
        if version_readable && !isolated {
            blockers.push(UpgradeBlocker::NotIsolated);
        }
        let scan = discover_versions(self.game_dir()).await?;
        let dependents = blocking_dependents(self.game_dir(), &scan, id).await;
        if !dependents.is_empty() {
            blockers.push(UpgradeBlocker::HasDependents(dependents));
        }
        let current = match current_install_spec(&scan, id) {
            Ok(spec) => Some(spec),
            Err(blocker) => {
                blockers.push(blocker);
                None
            }
        };
        if let Some(current) = &current
            && same_as_current(current, target)
        {
            blockers.push(UpgradeBlocker::SameAsCurrent);
        }
        Ok(Inspection {
            current,
            working_dir,
            isolated,
            blockers,
        })
    }

    /// 迁移阶段：逐个更新，更新失败的与玩家选的一起停用。每做完一个 Mod 就把进展写进升级记录：进程中途被结束时，
    /// 记录里有已做的部分，「回滚升级」照它退回。出错时 `record` 里是出错前已做的部分，调用方照它退回。
    async fn migrate_mods(
        &self,
        request: &UpgradeRequest,
        working_dir: &Path,
        instance_dir: &Path,
        record: &mut UpgradeRecord,
        events: Option<&EventSink>,
    ) -> Result<Migration> {
        let id = request.id.as_str();
        let mods_dir = working_dir.join(MODS_DIR);
        let mut failed = Vec::new();
        let mut to_disable = request.disable.clone();
        for choice in &request.migrations {
            if self.is_cancelled() {
                return Err(InstanceError::Cancelled.into());
            }
            // 更新前面的 Mod 时，它作为必需前置可能已被一并换成了新版（历史里是一条更新事件，已记进记录），
            // 旧文件名已不在：再更新一次只会报找不到来源，把它当失败还会去停用一个不存在的文件。
            if !try_exists(&mods_dir.join(&choice.file_name)).await? {
                tracing::info!(id, file = %choice.file_name, "升级：此 Mod 已随其他 Mod 的更新换掉，跳过");
                continue;
            }
            match self
                .update_mod_for_upgrade(id, &choice.file_name, &choice.mod_version_id, events)
                .await
            {
                Ok(outcome) => record.migrated.push(outcome.file_name),
                Err(err) if err.is_cancelled() || self.is_cancelled() => {
                    self.note_events(id, instance_dir, record).await?;
                    return Err(InstanceError::Cancelled.into());
                }
                Err(err) => {
                    let reason = error_with_causes(&err);
                    tracing::warn!(id, file = %choice.file_name, %reason, "升级：Mod 更新失败，将停用");
                    failed.push(ModFailure {
                        file_name: choice.file_name.clone(),
                        reason,
                    });
                    to_disable.push(choice.file_name.clone());
                }
            }
            self.note_events(id, instance_dir, record).await?;
        }

        // 本来就停用着的不再记：记进去的话，回滚会把玩家升级前自己停用的 Mod 重新启用。
        let mut disable = Vec::with_capacity(to_disable.len());
        for file_name in to_disable {
            if ledger_key(&file_name) != file_name {
                continue;
            }
            if try_exists(&mods_dir.join(&file_name)).await? {
                disable.push(file_name);
            } else {
                tracing::info!(id, file = %file_name, "升级：要停用的 Mod 已随其他 Mod 的更新换掉，跳过");
            }
        }
        let mut first_error = None;
        if !disable.is_empty() {
            for toggled in self.set_mods_enabled(id, &disable, false).await? {
                match toggled.result {
                    Ok(path) => record.disabled.push(disk_name(&path)),
                    Err(err) => {
                        tracing::warn!(id, file = %toggled.file_name, error = %error_with_causes(&err), "升级：停用 Mod 失败");
                        first_error.get_or_insert(err);
                    }
                }
            }
        }
        self.note_events(id, instance_dir, record).await?;
        if let Some(err) = first_error {
            return Err(err);
        }
        Ok(Migration {
            migrated: record.migrated.clone(),
            disabled: record.disabled.clone(),
            failed,
        })
    }

    /// 目标版本装好之后保住隔离。升级前实例一定是隔离的（不隔离的被拦下），但跟随全局档位时，隔离是按版本事实
    /// （装没装加载器、是不是正式版）判出来的：Fabric 升到原版、快照升到正式版，事实一变，实例就悄悄改用游戏目录根下
    /// 共用的设置、存档与资源包，自己目录里的都不再生效，Mod 的更新也会写到根下的 mods。装好后重新判定，不再隔离时
    /// 把版本级覆盖写成开启。回滚不撤这项：回到升级前的版本时它本来就隔离，覆盖只是把同一个结论写死。
    async fn keep_isolated(&self, id: &str, instance_dir: &Path) -> Result<()> {
        if self.resolve_working_dir(id).await?.isolated {
            return Ok(());
        }
        let _write = crate::cover_image::SETTINGS_WRITE.lock().await;
        let store = VersionSettingsStore::for_version_dir(instance_dir);
        let mut settings = store.load().await?;
        settings.isolation = IsolationOverride::Enabled;
        store.save(&settings).await?;
        tracing::info!(id, "升级后的版本按全局档位不再隔离，已把实例的隔离设为开启");
        Ok(())
    }

    /// 把历史里这次升级写下的事件 id 记进升级记录并落盘。
    async fn note_events(
        &self,
        id: &str,
        instance_dir: &Path,
        record: &mut UpgradeRecord,
    ) -> Result<()> {
        let history = self.history_store(id).load().await?;
        record.events = history
            .events
            .iter()
            .skip(record.history_mark)
            .map(|event| event.id().to_owned())
            .collect();
        save_upgrade_record(instance_dir, record).await
    }

    /// 开工之后的失败或取消：照升级记录退回、清掉未完成标记，交回要报的错（取消一律报 Cancelled）。退回本身
    /// 或清除标记失败时把原本的失败原因与退回失败一并交回（[`CoreError::UpgradeRevertFailed`]），标记若还在
    /// 盘上则落成 Failed 并写上同一份错误码与原文，不再停在 Pending（停在 Pending 会让实例列表说成关闭时
    /// 中断）；标记与记录仍留着，补全或「回滚升级」照它们接着收拾。
    async fn abandon_upgrade(
        &self,
        id: &str,
        instance_dir: &Path,
        record: &UpgradeRecord,
        active_marker: Option<IncompleteMarker>,
        cause: CoreError,
    ) -> CoreError {
        let cause = if cause.is_cancelled() || self.is_cancelled() {
            InstanceError::Cancelled.into()
        } else {
            cause
        };
        tracing::warn!(id, error = %error_with_causes(&cause), "升级游戏版本没有完成，按升级记录退回");
        if let Err(revert) = self.revert_with_record(id, record).await {
            tracing::error!(
                id,
                cause = %error_with_causes(&cause),
                error = %error_with_causes(&revert),
                "升级没有完成，按升级记录退回也失败"
            );
            let combined = CoreError::UpgradeRevertFailed {
                id: id.to_owned(),
                cause: Box::new(cause),
                revert: Box::new(revert),
                reverted: false,
            };
            if let Some(marker) = active_marker {
                settle_failed_marker(id, instance_dir, marker, &combined).await;
            }
            return combined;
        }
        if let Err(err) = MarkerStore::for_version_dir(instance_dir).clear().await {
            tracing::error!(
                id,
                cause = %error_with_causes(&cause),
                error = %error_with_causes(&err),
                "升级已退回，清掉未完成标记失败"
            );
            let combined = CoreError::UpgradeRevertFailed {
                id: id.to_owned(),
                cause: Box::new(cause),
                revert: Box::new(err.into()),
                reverted: true,
            };
            if let Some(marker) = active_marker {
                settle_failed_marker(id, instance_dir, marker, &combined).await;
            }
            return combined;
        }
        cause
    }
}

/// 退回升级或清除未完成标记失败后，把盘上留着的未完成标记从 Pending 改写成 Failed，避免实例列表显示为
/// 「关闭时中断」。写标记本身再失败只能留日志，不能盖过要交回的错误。
async fn settle_failed_marker(
    id: &str,
    instance_dir: &Path,
    marker: IncompleteMarker,
    err: &CoreError,
) {
    let settled = IncompleteMarker {
        outcome: IncompleteOutcome::Failed,
        error: Some(MarkerError {
            code: UPGRADE_REVERT_FAILED_MARKER_CODE.to_owned(),
            message: err.to_string(),
        }),
        ..marker
    };
    if let Err(save_err) = MarkerStore::for_version_dir(instance_dir)
        .save(&settled)
        .await
    {
        tracing::error!(
            id,
            error = %error_with_causes(&save_err),
            "升级退回失败后，更新未完成标记也失败"
        );
    }
}

/// 实例当前装的是什么，从 `scan` 这一次扫描的结果里认。原版只有游戏版本；`use_template` 恒为 false。
///
/// 游戏版本按继承链根认（加载器版本可能叠在另一个加载器版本上，改过名的原版基底 id 是玩家起的名字），认不准的
/// 不猜；加载器与它的版本号照「重新安装加载器」同一套判断，一个加载器都没探出的是原版。
pub(crate) fn current_install_spec(
    scan: &VersionScan,
    id: &str,
) -> std::result::Result<InstallSpec, UpgradeBlocker> {
    let unknown = |reason| UpgradeBlocker::CurrentUnknown { reason };
    let Some(version) = scan.versions.iter().find(|v| v.id == id) else {
        let reason = scan
            .broken
            .iter()
            .find(|broken| broken.id == id)
            .map_or(BrokenReason::MissingJson, |broken| broken.reason.clone());
        return Err(unknown(CurrentUnknownReason::Broken(reason)));
    };
    let loader = match reinstallable_loader(&version.loaders) {
        Ok(found) => Some(found),
        Err(LoaderRefusal::NotInstalled) => None,
        Err(LoaderRefusal::External(kind)) => {
            return Err(UpgradeBlocker::ExternalLoader {
                name: kind.as_str().to_owned(),
            });
        }
        Err(LoaderRefusal::NoVersion(choice)) => {
            return Err(unknown(CurrentUnknownReason::LoaderVersion {
                loader: choice.display_name().to_owned(),
            }));
        }
    };
    let root = inheritance_root(scan, id);
    let base = scan
        .versions
        .iter()
        .find(|v| v.id == root)
        .map_or(&version.json, |v| &v.json);
    let mc = identify_mc_version(base);
    let mc_version = mc
        .value
        .filter(|_| mc.reliable)
        .ok_or_else(|| unknown(CurrentUnknownReason::GameVersion))?;
    let (loader, loader_version) = match loader {
        Some((choice, version)) => (Some(choice.key().to_owned()), Some(version)),
        None => (None, None),
    };
    Ok(InstallSpec {
        mc_version,
        loader,
        loader_version,
        use_template: false,
        optifine: None,
    })
}

/// 目标与当前装的完全相同。目标装加载器却没给版本号时（Fabric / Quilt 取当时的推荐版）说不准装出来是哪一版，不判；
/// 目标是原版时没有加载器版本可比，游戏版本相同就是相同。
fn same_as_current(current: &InstallSpec, target: &UpgradeTarget) -> bool {
    if target.loader.is_some() && target.loader_version.is_none() {
        return false;
    }
    current.mc_version == target.mc_version
        && current.loader.as_deref() == target.loader.map(|choice| choice.key())
        && current.loader_version == target.loader_version
}

/// 安装实际装上的规格，与安装写进安装记录的同一份：Fabric / Quilt 没指定版本时装的是当时的推荐版。
fn installed_spec(outcome: &InstanceInstallOutcome) -> InstallSpec {
    InstallSpec {
        mc_version: outcome.mc_version.clone(),
        loader: outcome
            .loader
            .as_ref()
            .map(|loader| loader.choice.key().to_owned()),
        loader_version: outcome.loader.as_ref().map(|loader| loader.version.clone()),
        use_template: false,
        optifine: None,
    }
}

/// 停用后的磁盘文件名。
fn disk_name(path: &Path) -> String {
    path.file_name()
        .expect("启停交回的是 mods 目录里的文件路径")
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use petalfall_download::CancellationToken;
    use petalfall_instance::{InstallRecordStore, PETALFALL_META_DIR};
    use petalfall_modplatform::Platform;
    use sha1::{Digest, Sha1};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::event::CoreEvent;
    use crate::install::LoaderChoice;
    use crate::instance_install::MarkerSettlement;
    use crate::instances::Readable;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
    use crate::upgrade_record::{UPGRADE_RECORD_FILE, UPGRADE_SNAPSHOT_DIR};

    const FABRIC_MAIN: &str = "net.fabricmc.loader.impl.launch.knot.KnotClient";

    fn spec(mc: &str, loader: Option<&str>, version: Option<&str>) -> InstallSpec {
        InstallSpec {
            mc_version: mc.to_owned(),
            loader: loader.map(str::to_owned),
            loader_version: version.map(str::to_owned),
            use_template: false,
            optifine: None,
        }
    }

    fn fabric(mc: &str, version: Option<&str>) -> UpgradeTarget {
        UpgradeTarget {
            mc_version: mc.to_owned(),
            loader: Some(LoaderChoice::Fabric),
            loader_version: version.map(str::to_owned),
        }
    }

    /// 自洽的 Fabric 版本 JSON（加载器的库带版本号，游戏版本写在 clientVersion）。
    fn fabric_json(id: &str, mc: &str, loader: &str) -> String {
        format!(
            r#"{{"id":"{id}","type":"release","clientVersion":"{mc}","mainClass":"{FABRIC_MAIN}",
                "libraries":[{{"name":"net.fabricmc:fabric-loader:{loader}"}}]}}"#
        )
    }

    /// 两个空壳原版（无下载、无资源）与三份 Fabric 安装信息。1.21.1 的 0.16.9 引用的库没有挂：装到补库那一步
    /// 才失败，版本 JSON 与安装记录这时已经改写过。
    async fn mock_meta(server: &MockServer) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"1.21.1","snapshot":"1.21.1"}},"versions":[
                    {{"id":"1.21.1","type":"release","url":"{base}/1.21.1.json","time":"t","releaseTime":"t"}},
                    {{"id":"1.20.1","type":"release","url":"{base}/1.20.1.json","time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        for mc in ["1.20.1", "1.21.1"] {
            Mock::given(method("GET"))
                .and(path(format!("/{mc}.json")))
                .respond_with(ResponseTemplate::new(200).set_body_string(vanilla_json(mc)))
                .mount(server)
                .await;
        }
        for (mc, loader) in [
            ("1.20.1", "0.15.11"),
            ("1.21.1", "0.16.10"),
            ("1.21.1", "0.16.9"),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/v2/versions/loader/{mc}/{loader}/profile/json")))
                .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                    r#"{{"id":"fabric-loader-{loader}-{mc}","inheritsFrom":"{mc}","type":"release",
                        "mainClass":"{FABRIC_MAIN}",
                        "libraries":[{{"name":"net.fabricmc:fabric-loader:{loader}","url":"{base}/"}}]}}"#
                )))
                .mount(server)
                .await;
        }
        for loader in ["0.15.11", "0.16.10"] {
            Mock::given(method("GET"))
                .and(path(format!(
                    "/net/fabricmc/fabric-loader/{loader}/fabric-loader-{loader}.jar"
                )))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_bytes(format!("loader {loader}").into_bytes()),
                )
                .mount(server)
                .await;
        }
    }

    fn sha1_hex(bytes: &[u8]) -> String {
        Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// 一条 Modrinth 版本 JSON，jar 内容为 `<工程> <版本>`。
    fn mod_version_body(server: &MockServer, project: &str, version: &str, file: &str) -> String {
        let bytes = format!("{project} {version}").into_bytes();
        format!(
            r#"{{"id":"{version}","project_id":"{project}","name":"{project} {version}",
                "version_number":"{version}.0","version_type":"release","date_published":"2026-01-01T00:00:00Z",
                "game_versions":["1.20.1","1.21.1"],"loaders":["fabric"],"dependencies":[],
                "files":[{{"hashes":{{"sha1":"{}"}},"url":"{}/{file}","filename":"{file}",
                    "primary":true,"size":{}}}]}}"#,
            sha1_hex(&bytes),
            server.uri(),
            bytes.len()
        )
    }

    /// 挂一个 Modrinth 版本（单版本端点）与它的 jar。`delay` 给 jar 的应答加延迟。
    async fn mount_mod_version(
        server: &MockServer,
        project: &str,
        version: &str,
        file: &str,
        delay: Option<std::time::Duration>,
    ) {
        let bytes = format!("{project} {version}").into_bytes();
        let body = mod_version_body(server, project, version, file);
        Mock::given(method("GET"))
            .and(path(format!("/version/{version}")))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
        let jar = ResponseTemplate::new(200).set_body_bytes(bytes);
        Mock::given(method("GET"))
            .and(path(format!("/{file}")))
            .respond_with(match delay {
                Some(delay) => jar.set_delay(delay),
                None => jar,
            })
            .mount(server)
            .await;
    }

    async fn mount_projects(server: &MockServer, projects: &[&str]) {
        let body: Vec<String> = projects
            .iter()
            .map(|id| {
                format!(
                    r#"{{"id":"{id}","title":"{id}","description":"d","project_type":"mod","downloads":1}}"#
                )
            })
            .collect();
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(format!("[{}]", body.join(","))),
            )
            .mount(server)
            .await;
    }

    fn facade(root: &Path, server: &MockServer) -> Petalfall {
        petalfall_at(root)
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_fabric_base(server.uri())
            .with_modrinth_base(server.uri())
    }

    /// 经新建实例的正式链路装一个 Fabric 实例，返回实例目录。
    async fn install_fabric(petalfall: &Petalfall, name: &str, mc: &str, loader: &str) -> PathBuf {
        install_target(petalfall, name, fabric(mc, Some(loader))).await
    }

    /// 经新建实例的正式链路装一个原版实例，返回实例目录。
    async fn install_vanilla(petalfall: &Petalfall, name: &str, mc: &str) -> PathBuf {
        let target = UpgradeTarget {
            mc_version: mc.to_owned(),
            loader: None,
            loader_version: None,
        };
        install_target(petalfall, name, target).await
    }

    async fn install_target(petalfall: &Petalfall, name: &str, target: UpgradeTarget) -> PathBuf {
        let request = target.request();
        let marker = petalfall.create_instance_dir(name, &request).await.unwrap();
        petalfall
            .install_instance(name, &request, None)
            .await
            .unwrap();
        petalfall
            .settle_instance_marker(name, marker, MarkerSettlement::Succeeded)
            .await
            .unwrap();
        petalfall.existing_instance_dir(name).await.unwrap()
    }

    /// 实例目录里升级要还原的三样与 mods 目录的全部文件，逐字节。
    fn files_of(dir: &Path, id: &str) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        for name in [format!("{id}.json"), format!("{id}.jar")] {
            if let Ok(bytes) = std::fs::read(dir.join(&name)) {
                files.insert(name, bytes);
            }
        }
        let record = InstallRecordStore::for_version_dir(dir)
            .path()
            .to_path_buf();
        if let Ok(bytes) = std::fs::read(&record) {
            files.insert("install-record.json".to_owned(), bytes);
        }
        if let Ok(entries) = std::fs::read_dir(dir.join(MODS_DIR)) {
            for entry in entries {
                let entry = entry.unwrap();
                let name = format!("mods/{}", entry.file_name().to_string_lossy());
                files.insert(name, std::fs::read(entry.path()).unwrap());
            }
        }
        files
    }

    fn record_path(dir: &Path) -> PathBuf {
        dir.join(PETALFALL_META_DIR).join(UPGRADE_RECORD_FILE)
    }

    fn read_record(dir: &Path) -> UpgradeRecord {
        serde_json::from_slice(&std::fs::read(record_path(dir)).unwrap()).unwrap()
    }

    fn drain(mut rx: tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) -> Vec<CoreEvent> {
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// 报出的步骤表（整份任务共用一张，全程不变）与先后报到的下标。
    fn phases(events: &[CoreEvent]) -> (Vec<InstallPhase>, Vec<usize>) {
        let mut plan = None;
        let mut indices = Vec::new();
        for event in events {
            if let CoreEvent::Phase { plan: p, index } = event {
                assert_eq!(plan.get_or_insert_with(|| p.clone()), p, "步骤表中途变了");
                indices.push(*index);
            }
        }
        (plan.expect("至少报了一步"), indices)
    }

    #[tokio::test]
    async fn current_spec_reads_vanilla_loaders_and_refuses_what_cannot_be_put_back() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(
            &game,
            "原版",
            r#"{"id":"原版","type":"release","clientVersion":"1.21.1","mainClass":"M"}"#,
        );
        write_version(&game, "织布", &fabric_json("织布", "1.20.1", "0.15.11"));
        // 传统布局：加载器版本继承一个改过名的原版基底，游戏版本按继承链根认。
        write_version(
            &game,
            "基底",
            r#"{"id":"基底","type":"release","clientVersion":"1.19.2","mainClass":"M"}"#,
        );
        write_version(
            &game,
            "叠在基底上",
            &format!(
                r#"{{"id":"叠在基底上","inheritsFrom":"基底","type":"release","mainClass":"{FABRIC_MAIN}",
                    "libraries":[{{"name":"net.fabricmc:fabric-loader:0.14.21"}}]}}"#
            ),
        );
        let cases = [
            ("原版", Ok(spec("1.21.1", None, None))),
            ("织布", Ok(spec("1.20.1", Some("fabric"), Some("0.15.11")))),
            (
                "叠在基底上",
                Ok(spec("1.19.2", Some("fabric"), Some("0.14.21"))),
            ),
        ];
        let scan = discover_versions(&game).await.unwrap();
        for (id, expected) in cases {
            assert_eq!(current_install_spec(&scan, id), expected, "{id}");
        }

        for (id, json, expected) in [
            (
                "叠层",
                r#"{"id":"叠层","type":"release","clientVersion":"1.20.1","mainClass":"M",
                    "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"},
                                 {"name":"optifine:OptiFine:1.20.1_HD_U_I6"}]}"#,
                UpgradeBlocker::ExternalLoader {
                    name: "OptiFine".into(),
                },
            ),
            (
                "老旧",
                r#"{"id":"老旧","type":"release","clientVersion":"1.7.10","mainClass":"M",
                    "minecraftArguments":"--tweakClass com.mumfrey.liteloader.launch.LiteLoaderTweaker",
                    "libraries":[{"name":"com.mumfrey:liteloader:1.7.10"}]}"#,
                UpgradeBlocker::ExternalLoader {
                    name: "LiteLoader".into(),
                },
            ),
            (
                "无版本号",
                r#"{"id":"无版本号","type":"release","clientVersion":"1.21.1",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}"#,
                UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::LoaderVersion {
                        loader: "Fabric".into(),
                    },
                },
            ),
            (
                "魔改1.20",
                r#"{"id":"魔改1.20","type":"release","mainClass":"M",
                    "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#,
                UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::GameVersion,
                },
            ),
        ] {
            write_version(&game, id, json);
            let scan = discover_versions(&game).await.unwrap();
            assert_eq!(current_install_spec(&scan, id), Err(expected), "{id}");
        }

        // 版本 JSON 坏了：原因与实例列表上的相同，带着解析错误的原文。
        write_version(&game, "坏了", "{");
        let scan = discover_versions(&game).await.unwrap();
        match current_install_spec(&scan, "坏了") {
            Err(
                blocker @ UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::Broken(BrokenReason::Parse { .. }),
                },
            ) => {
                let text = blocker.to_string();
                assert!(
                    text.starts_with("无法读取当前的游戏版本或加载器：版本 JSON 损坏："),
                    "{text}"
                );
            }
            other => panic!("期望读不出当前版本，得到 {other:?}"),
        }
    }

    /// 不联网的拦截项逐条：每个实例只踩一条，判出的就是那一条；目标与当前相同只在说得准时判。
    #[tokio::test]
    async fn each_blocker_is_judged_without_the_network() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let target = fabric("1.21.1", Some("0.16.10"));

        write_version(&game, "织布", &fabric_json("织布", "1.20.1", "0.15.11"));
        let ready = petalfall.inspect_upgrade("织布", &target).await.unwrap();
        assert_eq!(ready.blockers, vec![]);
        assert!(ready.isolated);
        assert_eq!(ready.working_dir, Some(game.join("versions").join("织布")));
        assert_eq!(
            ready.current,
            Some(spec("1.20.1", Some("fabric"), Some("0.15.11")))
        );

        // 原版正式版在默认档位下与其他实例共用 mods 与 saves。
        write_version(
            &game,
            "原版",
            r#"{"id":"原版","type":"release","clientVersion":"1.21.1","mainClass":"M"}"#,
        );
        let shared = petalfall.inspect_upgrade("原版", &target).await.unwrap();
        assert_eq!(shared.blockers, vec![UpgradeBlocker::NotIsolated]);
        assert!(!shared.isolated);
        // 目标是原版时没有加载器版本可比，同一个游戏版本就是相同。
        let vanilla_same = UpgradeTarget {
            mc_version: "1.21.1".into(),
            loader: None,
            loader_version: None,
        };
        assert_eq!(
            petalfall
                .inspect_upgrade("原版", &vanilla_same)
                .await
                .unwrap()
                .blockers,
            vec![UpgradeBlocker::NotIsolated, UpgradeBlocker::SameAsCurrent]
        );

        write_version(&game, "基底", &fabric_json("基底", "1.20.1", "0.15.11"));
        write_version(
            &game,
            "子版本",
            r#"{"id":"子版本","inheritsFrom":"基底","type":"release","mainClass":"M"}"#,
        );
        assert_eq!(
            petalfall
                .inspect_upgrade("基底", &target)
                .await
                .unwrap()
                .blockers,
            vec![UpgradeBlocker::HasDependents(vec!["子版本".into()])]
        );

        write_version(
            &game,
            "光影",
            r#"{"id":"光影","type":"release","clientVersion":"1.21.1","mainClass":"M",
                "libraries":[{"name":"optifine:OptiFine:1.21.1_HD_U_J1"}]}"#,
        );
        let external = petalfall.inspect_upgrade("光影", &target).await.unwrap();
        assert_eq!(
            external.blockers,
            vec![UpgradeBlocker::ExternalLoader {
                name: "OptiFine".into()
            }]
        );
        assert_eq!(external.current, None);

        write_version(&game, "最新", &fabric_json("最新", "1.21.1", "0.16.10"));
        assert_eq!(
            petalfall
                .inspect_upgrade("最新", &target)
                .await
                .unwrap()
                .blockers,
            vec![UpgradeBlocker::SameAsCurrent]
        );
        // 目标没给加载器版本：装出来是当时的推荐版，说不准是不是同一版，不判。
        assert_eq!(
            petalfall
                .inspect_upgrade("最新", &fabric("1.21.1", None))
                .await
                .unwrap()
                .blockers,
            vec![]
        );
    }

    /// 带着未完成标记或版本 JSON 读不出来都要先修复，原因与实例列表上的说法一致。
    #[tokio::test]
    async fn unfinished_or_broken_instances_must_be_repaired_first() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let target = fabric("1.21.1", Some("0.16.10"));

        let pending = write_version(&game, "中断", &fabric_json("中断", "1.20.1", "0.15.11"));
        MarkerStore::for_version_dir(&pending)
            .save(&IncompleteMarker::pending(
                IncompleteKind::Install {
                    spec: spec("1.20.1", Some("fabric"), Some("0.15.11")),
                },
                1,
            ))
            .await
            .unwrap();
        let failed = write_version(&game, "失败", &fabric_json("失败", "1.20.1", "0.15.11"));
        MarkerStore::for_version_dir(&failed)
            .save(&IncompleteMarker {
                outcome: IncompleteOutcome::Failed,
                error: Some(MarkerError {
                    code: "network_failed".into(),
                    message: "连不上".into(),
                }),
                ..IncompleteMarker::pending(IncompleteKind::Repair, 1)
            })
            .await
            .unwrap();
        let app = petalfall_base::brand::APP_NAME;
        for (id, dir, text) in [
            ("中断", &pending, format!("安装未完成：{app}关闭时中断")),
            ("失败", &failed, "补全未完成：连不上".to_owned()),
        ] {
            let inspection = petalfall.inspect_upgrade(id, &target).await.unwrap();
            let reason = NotReadyReason::Incomplete(Box::new(read_marker(dir).await.unwrap()));
            assert_eq!(reason.to_string(), text, "{id}");
            assert_eq!(
                inspection.blockers,
                vec![UpgradeBlocker::NotReady { reason }],
                "{id}"
            );
        }

        let broken = game.join("versions").join("缺文件");
        std::fs::create_dir_all(&broken).unwrap();
        let inspection = petalfall.inspect_upgrade("缺文件", &target).await.unwrap();
        assert_eq!(
            inspection.blockers,
            vec![
                UpgradeBlocker::NotReady {
                    reason: NotReadyReason::Broken(BrokenReason::MissingJson)
                },
                UpgradeBlocker::CurrentUnknown {
                    reason: CurrentUnknownReason::Broken(BrokenReason::MissingJson)
                }
            ]
        );
        assert_eq!(inspection.current, None);
        assert_eq!(inspection.working_dir, None);

        assert!(matches!(
            petalfall.inspect_upgrade("不存在", &target).await,
            Err(CoreError::VersionNotInstalled { .. })
        ));
    }

    /// 就地升级的成功路径：先备份存档，再装目标版本，更新选中的 Mod、停用选中的与更新失败的；升级记录标完成，
    /// 事件、更新与停用名单与历史、磁盘对得上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn in_place_upgrade_backs_up_installs_migrates_and_records() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        mount_mod_version(&server, "sodium", "s1", "sodium-s1.jar", None).await;
        mount_mod_version(&server, "sodium", "s2", "sodium-s2.jar", None).await;
        mount_mod_version(&server, "lithium", "l1", "lithium.jar", None).await;
        mount_mod_version(&server, "iris", "i1", "iris.jar", None).await;
        mount_projects(&server, &["sodium", "lithium", "iris"]).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        for (project, version) in [("sodium", "s1"), ("lithium", "l1"), ("iris", "i1")] {
            petalfall
                .install_mod("生存", Platform::Modrinth, project, version, None)
                .await
                .unwrap();
        }
        let world = dir.join("saves").join("世界");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), b"level").unwrap();
        let mark = petalfall.history("生存").await.unwrap().events.len();

        let request = UpgradeRequest {
            id: "生存".into(),
            target: fabric("1.21.1", Some("0.16.10")),
            migrations: vec![
                MigrationChoice {
                    file_name: "sodium-s1.jar".into(),
                    mod_version_id: "s2".into(),
                },
                // 平台上没有这个版本：更新失败，停用后照样升级。
                MigrationChoice {
                    file_name: "iris.jar".into(),
                    mod_version_id: "i-gone".into(),
                },
            ],
            disable: vec!["lithium.jar".into()],
            backup_worlds: true,
            carry_worlds: None,
        };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = petalfall
            .upgrade_instance_files(&request, Some(&tx))
            .await
            .unwrap();
        drop(tx);

        let to = spec("1.21.1", Some("fabric"), Some("0.16.10"));
        assert_eq!(
            outcome.from,
            spec("1.20.1", Some("fabric"), Some("0.15.11"))
        );
        assert_eq!(outcome.to, to);
        assert_eq!(
            current_install_spec(
                &discover_versions(petalfall.game_dir()).await.unwrap(),
                "生存"
            ),
            Ok(to.clone())
        );
        assert_eq!(outcome.migrated, vec!["sodium-s2.jar".to_owned()]);
        assert_eq!(
            outcome.disabled,
            vec![
                "lithium.jar.disabled".to_owned(),
                "iris.jar.disabled".to_owned()
            ]
        );
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].file_name, "iris.jar");
        assert!(!outcome.failed[0].reason.is_empty());
        let mods: Vec<String> = files_of(&dir, "生存")
            .into_keys()
            .filter_map(|name| name.strip_prefix("mods/").map(str::to_owned))
            .collect();
        assert_eq!(
            mods,
            vec![
                "iris.jar.disabled",
                "lithium.jar.disabled",
                "sodium-s1.jar.old",
                "sodium-s2.jar"
            ]
        );

        // 备份是手动种类，记进了结果与记录。
        assert_eq!(outcome.backed_up.len(), 1);
        assert_eq!(outcome.backed_up[0].world, "世界");
        let listed = petalfall.list_world_backups("生存", "世界").await.unwrap();
        assert_eq!(listed.backups.len(), 1);
        assert_eq!(listed.backups[0].file, outcome.backed_up[0].file);
        assert_eq!(listed.backups[0].kind, BackupKind::Manual);

        let history = petalfall.history("生存").await.unwrap();
        let ids: Vec<String> = history.events[mark..]
            .iter()
            .map(|event| event.id().to_owned())
            .collect();
        assert_eq!(ids.len(), 1, "只有 sodium 的一条更新事件：{history:?}");
        assert!(matches!(
            &history.events[mark],
            crate::history::HistoryEvent::Update { file_name, old_file, .. }
                if file_name == "sodium-s2.jar" && old_file == "sodium-s1.jar"
        ));
        let record = read_record(&dir);
        assert_eq!(record.stage, UpgradeStage::Done);
        assert_eq!(record.history_mark, mark);
        assert_eq!(record.events, ids);
        assert_eq!(record.from, outcome.from);
        assert_eq!(record.to, to);
        assert_eq!(record.migrated, outcome.migrated);
        assert_eq!(record.disabled, outcome.disabled);
        assert_eq!(record.world_backups, outcome.backed_up);
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            None
        );

        use InstallPhase::*;
        let (plan, indices) = phases(&drain(rx));
        assert_eq!(
            plan,
            vec![
                UpgradeBackup,
                Metadata,
                LoaderProfile,
                Libraries,
                Assets,
                Natives,
                UpgradeMods
            ]
        );
        assert_eq!(indices, (0..plan.len()).collect::<Vec<_>>());
    }

    /// 实例里有一份没有来源记录的前置，玩家选了停用它：更新要它的 Mod 时按 Mod 标识认出来，换成适配目标的版本，不
    /// 保留原来那份，否则随后一停用，刚更新好的 Mod 就缺前置。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upgrade_replaces_an_unrecognized_copy_of_a_dependency() {
        use std::io::{Cursor, Write};

        let server = MockServer::start().await;
        mock_meta(&server).await;
        mount_mod_version(&server, "addon", "a1", "addon-a1.jar", None).await;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"{"schemaVersion":1,"id":"geckolib","version":"1.0.0"}"#)
            .unwrap();
        let gecko_jar = zip.finish().unwrap().into_inner();
        let base = server.uri();
        let release = |project: &str, version: &str, bytes: &[u8], dependencies: &str| {
            format!(
                r#"{{"id":"{version}","project_id":"{project}","name":"{version}","version_number":"{version}",
                    "version_type":"release","date_published":"2026-01-01T00:00:00Z",
                    "game_versions":["1.21.1"],"loaders":["fabric"],"dependencies":[{dependencies}],
                    "files":[{{"hashes":{{"sha1":"{}"}},"url":"{base}/{project}-{version}.jar",
                        "filename":"{project}-{version}.jar","primary":true,"size":{}}}]}}"#,
                sha1_hex(bytes),
                bytes.len()
            )
        };
        let addon = release(
            "addon",
            "a2",
            b"addon a2",
            r#"{"project_id":"gecko","dependency_type":"required"}"#,
        );
        let gecko = format!("[{}]", release("gecko", "g2", &gecko_jar, ""));
        for (route, body) in [
            ("/version/a2", addon.into_bytes()),
            ("/addon-a2.jar", b"addon a2".to_vec()),
            ("/project/gecko/version", gecko.into_bytes()),
            ("/gecko-g2.jar", gecko_jar.clone()),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(&server)
                .await;
        }
        mount_projects(&server, &["addon", "gecko"]).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        petalfall
            .install_mod("生存", Platform::Modrinth, "addon", "a1", None)
            .await
            .unwrap();
        std::fs::write(dir.join("mods").join("gecko-custom.jar"), &gecko_jar).unwrap();

        let outcome = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "生存".into(),
                    target: fabric("1.21.1", Some("0.16.10")),
                    migrations: vec![MigrationChoice {
                        file_name: "addon-a1.jar".into(),
                        mod_version_id: "a2".into(),
                    }],
                    disable: vec!["gecko-custom.jar".into()],
                    backup_worlds: false,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap();

        assert_eq!(outcome.failed, vec![]);
        assert_eq!(outcome.disabled, Vec::<String>::new());
        let mods: Vec<String> = files_of(&dir, "生存")
            .into_keys()
            .filter_map(|name| name.strip_prefix("mods/").map(str::to_owned))
            .collect();
        assert_eq!(
            mods,
            vec![
                "addon-a1.jar.old",
                "addon-a2.jar",
                "gecko-custom.jar.old",
                "gecko-g2.jar"
            ]
        );
    }

    /// 在副本上升级不备份存档（原实例的存档就是备份），步骤表里也没有这一步；没选 Mod 时不报迁移那一步。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upgrade_without_world_backups_leaves_saves_alone() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "副本", "1.20.1", "0.15.11").await;
        let world = dir.join("saves").join("世界");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), b"level").unwrap();

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "副本".into(),
                    target: fabric("1.21.1", Some("0.16.10")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: false,
                    carry_worlds: None,
                },
                Some(&tx),
            )
            .await
            .unwrap();
        drop(tx);

        assert_eq!(outcome.backed_up, vec![]);
        assert!(
            petalfall
                .list_world_backups("副本", "世界")
                .await
                .unwrap()
                .backups
                .is_empty()
        );
        assert_eq!(read_record(&dir).world_backups, vec![]);
        let (plan, _) = phases(&drain(rx));
        assert_eq!(
            plan,
            install_plan(&fabric("1.21.1", Some("0.16.10")).request())
        );
    }

    /// 默认档位下 Fabric 实例因装了加载器而隔离，mods 与 saves 都是空的：升到原版后按事实已不再隔离，升级把隔离
    /// 设为开启，实例照旧用自己目录里的设置；仍按事实隔离的升级（Fabric 升 Fabric）不动设置。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upgrading_to_vanilla_keeps_the_instance_isolated() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        let kept = install_fabric(&petalfall, "整合", "1.20.1", "0.15.11").await;
        std::fs::write(dir.join("options.txt"), b"lang:zh_cn").unwrap();
        assert!(
            petalfall
                .resolve_working_dir("生存")
                .await
                .unwrap()
                .isolated
        );

        petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "生存".into(),
                    target: UpgradeTarget {
                        mc_version: "1.21.1".into(),
                        loader: None,
                        loader_version: None,
                    },
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: true,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap();
        petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "整合".into(),
                    target: fabric("1.21.1", Some("0.16.10")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: true,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap();

        let resolved = petalfall.resolve_working_dir("生存").await.unwrap();
        assert!(resolved.isolated);
        assert_eq!(resolved.working_dir, dir);
        assert_eq!(
            petalfall.version_settings("生存").await.unwrap().isolation,
            IsolationOverride::Enabled
        );
        assert_eq!(
            petalfall
                .resolve_working_dir("整合")
                .await
                .unwrap()
                .working_dir,
            kept
        );
        assert_eq!(
            petalfall.version_settings("整合").await.unwrap().isolation,
            IsolationOverride::FollowGlobal
        );
    }

    /// 共用目录里的两个存档、按键设置、服务器列表与 OptiFine 的两份设置，再在实例目录里放一份旧的按键设置。返回共用的
    /// saves。
    fn shared_saves_and_settings(petalfall: &Petalfall, instance_dir: &Path) -> PathBuf {
        let game = petalfall.game_dir();
        let saves = game.join("saves");
        for world in ["家", "空岛"] {
            let dir = saves.join(world);
            std::fs::create_dir_all(dir.join("region")).unwrap();
            std::fs::write(dir.join("level.dat"), format!("level {world}")).unwrap();
            std::fs::write(dir.join("region").join("r.0.0.mca"), b"region").unwrap();
            std::fs::write(dir.join("session.lock"), b"lock").unwrap();
        }
        std::fs::write(game.join("options.txt"), b"key_key.jump:key.keyboard.space").unwrap();
        std::fs::write(game.join("servers.dat"), b"servers").unwrap();
        std::fs::write(game.join("optionsof.txt"), b"ofRenderDistanceChunks:12").unwrap();
        std::fs::write(game.join("optionsshaders.txt"), b"shaderPack=BSL.zip").unwrap();
        std::fs::write(instance_dir.join("options.txt"), b"old options").unwrap();
        saves
    }

    /// 目录下逐个文件的内容，键是以 `/` 连接的相对路径。
    fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                if entry.file_type().unwrap().is_dir() {
                    walk(&entry.path(), &format!("{name}/"), files);
                } else {
                    files.insert(name, std::fs::read(entry.path()).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(dir, "", &mut files);
        files
    }

    /// 默认档位下原版正式版不隔离：带上选中的存档升级时，先把它们与按键设置、服务器列表、OptiFine 的两份设置复制进
    /// 实例目录（换掉实例里旧的设置，`session.lock` 不带），隔离设为开启，再装加载器；共用目录里的原样留着，这时不另做
    /// 备份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn carrying_worlds_isolates_a_shared_vanilla_instance_before_adding_a_loader() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_vanilla(&petalfall, "原版", "1.20.1").await;
        assert!(
            !petalfall
                .resolve_working_dir("原版")
                .await
                .unwrap()
                .isolated
        );
        let saves = shared_saves_and_settings(&petalfall, &dir);
        let shared = tree(&saves);

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "原版".into(),
                    target: fabric("1.20.1", Some("0.15.11")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: true,
                    carry_worlds: Some(vec!["家".into()]),
                },
                Some(&tx),
            )
            .await
            .unwrap();
        drop(tx);

        assert_eq!(outcome.to, spec("1.20.1", Some("fabric"), Some("0.15.11")));
        assert_eq!(outcome.backed_up, vec![]);
        let resolved = petalfall.resolve_working_dir("原版").await.unwrap();
        assert!(resolved.isolated);
        assert_eq!(resolved.working_dir, dir);
        assert_eq!(
            petalfall.version_settings("原版").await.unwrap().isolation,
            IsolationOverride::Enabled
        );
        let own = tree(&dir.join("saves"));
        assert_eq!(
            own.keys().map(String::as_str).collect::<Vec<_>>(),
            ["家/level.dat", "家/region/r.0.0.mca"]
        );
        assert_eq!(own["家/level.dat"], "level 家".as_bytes());
        assert_eq!(
            std::fs::read(dir.join("options.txt")).unwrap(),
            b"key_key.jump:key.keyboard.space"
        );
        assert_eq!(std::fs::read(dir.join("servers.dat")).unwrap(), b"servers");
        assert_eq!(
            std::fs::read(dir.join("optionsof.txt")).unwrap(),
            b"ofRenderDistanceChunks:12"
        );
        assert_eq!(
            std::fs::read(dir.join("optionsshaders.txt")).unwrap(),
            b"shaderPack=BSL.zip"
        );
        assert_eq!(tree(&saves), shared);

        use InstallPhase::*;
        let (plan, _) = phases(&drain(rx));
        assert_eq!(plan.first(), Some(&UpgradeCarry));
        assert!(!plan.contains(&UpgradeBackup), "{plan:?}");
    }

    /// 转成隔离之后安装失败：复制进来的存档与设置撤掉，实例里旧的按键设置放回，隔离回到跟随全局，版本文件照升级
    /// 记录退回；共用目录里的什么都没动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_install_after_carrying_puts_the_instance_back_to_shared() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_vanilla(&petalfall, "原版", "1.21.1").await;
        let saves = shared_saves_and_settings(&petalfall, &dir);
        let shared = tree(&saves);
        let before = files_of(&dir, "原版");

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let err = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "原版".into(),
                    target: fabric("1.21.1", Some("0.16.9")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: false,
                    carry_worlds: Some(vec!["家".into(), "空岛".into()]),
                },
                Some(&tx),
            )
            .await
            .unwrap_err();
        drop(tx);

        assert!(!err.is_cancelled(), "{err:?}");
        assert!(
            !matches!(
                err,
                CoreError::UpgradeRevertFailed { .. } | CoreError::InstanceUpgradeBlocked { .. }
            ),
            "{err:?}"
        );
        // 转隔离做完、安装已经开工才失败。
        let (plan, indices) = phases(&drain(rx));
        assert_eq!(plan[0], InstallPhase::UpgradeCarry);
        assert!(indices.len() > 1, "{indices:?}");
        assert_eq!(files_of(&dir, "原版"), before);
        assert!(!dir.join("saves").exists());
        assert_eq!(
            std::fs::read(dir.join("options.txt")).unwrap(),
            b"old options"
        );
        assert!(!dir.join("servers.dat").exists());
        assert!(!dir.join("optionsof.txt").exists());
        assert!(!dir.join("optionsshaders.txt").exists());
        assert_eq!(
            petalfall.version_settings("原版").await.unwrap().isolation,
            IsolationOverride::FollowGlobal
        );
        assert!(
            !petalfall
                .resolve_working_dir("原版")
                .await
                .unwrap()
                .isolated
        );
        assert_eq!(tree(&saves), shared);
    }

    /// 安装失败：版本 JSON、客户端 jar、安装记录与升级前逐字节一致，Mod 没动，没有未完成标记、没有升级记录。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_install_puts_every_file_back() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        mount_mod_version(&server, "sodium", "s1", "sodium-s1.jar", None).await;
        mount_projects(&server, &["sodium"]).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        petalfall
            .install_mod("生存", Platform::Modrinth, "sodium", "s1", None)
            .await
            .unwrap();
        std::fs::write(dir.join("生存.jar"), b"client 1.20.1").unwrap();
        let before = files_of(&dir, "生存");
        assert_eq!(before.len(), 4, "{:?}", before.keys());
        let history = petalfall.history("生存").await.unwrap();

        let err = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "生存".into(),
                    target: fabric("1.21.1", Some("0.16.9")),
                    migrations: vec![MigrationChoice {
                        file_name: "sodium-s1.jar".into(),
                        mod_version_id: "s1".into(),
                    }],
                    disable: vec![],
                    backup_worlds: true,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap_err();

        assert!(!err.is_cancelled(), "{err:?}");
        assert_eq!(files_of(&dir, "生存"), before);
        assert_eq!(petalfall.history("生存").await.unwrap(), history);
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            None
        );
        assert!(!record_path(&dir).exists());
        assert!(
            !dir.join(PETALFALL_META_DIR)
                .join(UPGRADE_SNAPSHOT_DIR)
                .exists()
        );
        assert!(!dir.join(PETALFALL_META_DIR).join("vanilla.json").exists());
    }

    /// 模拟升级期间安装走到这一步时把快照里的 `client.jar` 删掉，让退回放回客户端 jar 必然失败；
    /// 同时返回错误状态或触发取消，复现「升级失败/取消后退回本身也失败」。
    struct BreakSnapshotOnHit {
        snapshot_jar: PathBuf,
        cancel: Option<CancellationToken>,
    }

    impl Respond for BreakSnapshotOnHit {
        fn respond(&self, _request: &Request) -> ResponseTemplate {
            let _ = std::fs::remove_file(&self.snapshot_jar);
            if let Some(token) = &self.cancel {
                token.cancel();
            }
            ResponseTemplate::new(500)
        }
    }

    /// 安装失败且退回也失败：返回的错误同时保留安装失败原因与退回失败原因，不再丢掉安装失败；
    /// 盘上留着的未完成标记从 Pending 改写成 Failed 并带上错误码与原文，不再被说成关闭时中断。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_install_with_failed_revert_keeps_both_causes_and_settles_marker() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        std::fs::write(dir.join("生存.jar"), b"client 1.20.1").unwrap();
        let snapshot_jar = dir
            .join(PETALFALL_META_DIR)
            .join(UPGRADE_SNAPSHOT_DIR)
            .join("client.jar");
        Mock::given(method("GET"))
            .and(path(
                "/net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar",
            ))
            .respond_with(BreakSnapshotOnHit {
                snapshot_jar,
                cancel: None,
            })
            .mount(&server)
            .await;

        let err = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "生存".into(),
                    target: fabric("1.21.1", Some("0.16.9")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: false,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap_err();

        assert!(!err.is_cancelled(), "{err:?}");
        let message = err.to_string();
        match &err {
            CoreError::UpgradeRevertFailed {
                id,
                cause,
                revert,
                reverted,
            } => {
                assert_eq!(id, "生存");
                assert!(!reverted);
                assert!(!cause.is_cancelled(), "{cause:?}");
                let cause_text = error_with_causes(cause.as_ref());
                let revert_text = error_with_causes(revert.as_ref());
                assert!(
                    cause_text.contains("fabric-loader-0.16.9.jar"),
                    "{cause_text}"
                );
                assert!(revert_text.contains("client.jar"), "{revert_text}");
                assert!(message.contains(&cause_text), "{message}");
                assert!(message.contains(&revert_text), "{message}");
            }
            other => panic!("期望返回 UpgradeRevertFailed，得到 {other:?}"),
        }
        let marker = MarkerStore::for_version_dir(&dir)
            .load()
            .await
            .unwrap()
            .expect("退回失败时未完成标记仍留在盘上");
        assert_eq!(
            marker.kind,
            IncompleteKind::Install {
                spec: spec("1.20.1", Some("fabric"), Some("0.15.11")),
            }
        );
        assert_eq!(marker.outcome, IncompleteOutcome::Failed);
        assert_eq!(
            marker.error,
            Some(MarkerError {
                code: UPGRADE_REVERT_FAILED_MARKER_CODE.to_owned(),
                message: message.clone(),
            })
        );
        let reason = NotReadyReason::Incomplete(Box::new(Readable::Read(marker))).to_string();
        assert_eq!(reason, format!("安装未完成：{message}"));
        assert!(!reason.contains("关闭时中断"), "{reason}");
        assert!(record_path(&dir).exists());
    }

    /// 取消升级后退回也失败：不能再按取消返回（实例处于半途），未完成标记记成 Failed 而不是 Pending。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_install_with_failed_revert_reports_failure_and_settles_marker() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        std::fs::write(dir.join("生存.jar"), b"client 1.20.1").unwrap();
        let snapshot_jar = dir
            .join(PETALFALL_META_DIR)
            .join(UPGRADE_SNAPSHOT_DIR)
            .join("client.jar");
        let token = CancellationToken::new();
        Mock::given(method("GET"))
            .and(path(
                "/net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar",
            ))
            .respond_with(BreakSnapshotOnHit {
                snapshot_jar,
                cancel: Some(token.clone()),
            })
            .mount(&server)
            .await;

        let err = petalfall
            .with_cancel(token)
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "生存".into(),
                    target: fabric("1.21.1", Some("0.16.9")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: false,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap_err();

        assert!(!err.is_cancelled(), "{err:?}");
        let message = err.to_string();
        match &err {
            CoreError::UpgradeRevertFailed {
                id,
                cause,
                revert,
                reverted,
            } => {
                assert_eq!(id, "生存");
                assert!(!reverted);
                assert!(cause.is_cancelled(), "{cause:?}");
                assert!(error_with_causes(revert.as_ref()).contains("client.jar"));
                assert!(message.contains("已取消"), "{message}");
                assert!(message.contains("client.jar"), "{message}");
            }
            other => panic!("期望返回 UpgradeRevertFailed，得到 {other:?}"),
        }
        let marker = MarkerStore::for_version_dir(&dir)
            .load()
            .await
            .unwrap()
            .expect("退回失败时未完成标记仍留在盘上");
        assert_eq!(marker.outcome, IncompleteOutcome::Failed);
        assert_eq!(
            marker.error,
            Some(MarkerError {
                code: UPGRADE_REVERT_FAILED_MARKER_CODE.to_owned(),
                message: message.clone(),
            })
        );
        let reason = NotReadyReason::Incomplete(Box::new(Readable::Read(marker))).to_string();
        assert_eq!(reason, format!("安装未完成：{message}"));
        assert!(!reason.contains("关闭时中断"), "{reason}");
    }

    /// 迁移进行到一半时取消：已更新的 Mod 与目标版本一并退回升级前，报已取消。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelling_while_migrating_reverts_to_before_the_upgrade() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        mount_mod_version(&server, "alpha", "a1", "alpha-a1.jar", None).await;
        mount_mod_version(&server, "alpha", "a2", "alpha-a2.jar", None).await;
        mount_mod_version(&server, "beta", "b1", "beta-b1.jar", None).await;
        let slow = Some(std::time::Duration::from_millis(800));
        mount_mod_version(&server, "beta", "b2", "beta-b2.jar", slow).await;
        mount_projects(&server, &["alpha", "beta"]).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        for (project, version) in [("alpha", "a1"), ("beta", "b1")] {
            petalfall
                .install_mod("生存", Platform::Modrinth, project, version, None)
                .await
                .unwrap();
        }
        let before = files_of(&dir, "生存");

        // 第二个 Mod 开始更新时取消：第一个已经换成了新版。
        let token = CancellationToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let watcher = tokio::spawn({
            let token = token.clone();
            async move {
                while let Some(event) = rx.recv().await {
                    if let CoreEvent::Stage(stage) = &event
                        && stage.starts_with("准备将 beta-b1.jar 更新")
                    {
                        token.cancel();
                    }
                }
            }
        });
        let err = petalfall
            .clone()
            .with_cancel(token)
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "生存".into(),
                    target: fabric("1.21.1", Some("0.16.10")),
                    migrations: vec![
                        MigrationChoice {
                            file_name: "alpha-a1.jar".into(),
                            mod_version_id: "a2".into(),
                        },
                        MigrationChoice {
                            file_name: "beta-b1.jar".into(),
                            mod_version_id: "b2".into(),
                        },
                    ],
                    disable: vec![],
                    backup_worlds: false,
                    carry_worlds: None,
                },
                Some(&tx),
            )
            .await
            .unwrap_err();
        drop(tx);
        watcher.abort();

        assert!(
            matches!(err, CoreError::Instance(InstanceError::Cancelled)),
            "{err:?}"
        );
        // 新版 jar 回滚时改回 .old 备份的名字、旧文件放回原位：mods 目录与升级前逐字节一致。
        assert_eq!(files_of(&dir, "生存"), before);
        assert_eq!(
            current_install_spec(
                &discover_versions(petalfall.game_dir()).await.unwrap(),
                "生存"
            ),
            Ok(spec("1.20.1", Some("fabric"), Some("0.15.11")))
        );
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            None
        );
        assert!(!record_path(&dir).exists());
    }

    /// 预检给齐当前规格、存档、逐个 Mod 的结论与复制那一步的预检；实例需要先修复时不查 Mod、不联网。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_lists_worlds_mods_and_the_clone_check() {
        let server = MockServer::start().await;
        mock_meta(&server).await;
        mount_mod_version(&server, "sodium", "s1", "sodium-s1.jar", None).await;
        mount_projects(&server, &["sodium"]).await;
        Mock::given(method("GET"))
            .and(path("/project/sodium/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{}]",
                mod_version_body(&server, "sodium", "s2", "sodium-s2.jar")
            )))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), &server);
        let dir = install_fabric(&petalfall, "生存", "1.20.1", "0.15.11").await;
        petalfall
            .install_mod("生存", Platform::Modrinth, "sodium", "s1", None)
            .await
            .unwrap();
        let world = dir.join("saves").join("世界");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), b"level").unwrap();
        let target = fabric("1.21.1", Some("0.16.10"));

        let preview = petalfall
            .preview_instance_upgrade("生存", &target)
            .await
            .unwrap();
        assert_eq!(
            preview.current,
            Some(spec("1.20.1", Some("fabric"), Some("0.15.11")))
        );
        assert_eq!(preview.target, target);
        assert!(preview.isolated);
        assert_eq!(preview.blockers, vec![]);
        assert_eq!(preview.worlds, vec!["世界".to_owned()]);
        assert_eq!(preview.saves_bytes, 5);
        assert_eq!(preview.mods.len(), 1);
        assert_eq!(preview.mods[0].file_name, "sodium-s1.jar");
        assert!(
            matches!(&preview.mods[0].migration, crate::mod_migration::ModMigration::Migrate { to, .. } if to.version_id == "s2"),
            "{:?}",
            preview.mods[0].migration
        );
        assert_eq!(preview.clone.id, "生存");
        assert_eq!(preview.clone.blockers, vec![]);

        MarkerStore::for_version_dir(&dir)
            .save(&IncompleteMarker::pending(IncompleteKind::Repair, 1))
            .await
            .unwrap();
        let asked = server.received_requests().await.unwrap().len();
        let preview = petalfall
            .preview_instance_upgrade("生存", &target)
            .await
            .unwrap();
        assert!(matches!(
            preview.blockers.first(),
            Some(UpgradeBlocker::NotReady { .. })
        ));
        assert!(preview.mods.is_empty(), "{:?}", preview.mods);
        assert_eq!(server.received_requests().await.unwrap().len(), asked);
    }

    /// 执行前重新判定：有拦截项时报第一个，什么都不写。
    #[tokio::test]
    async fn blocked_upgrade_reports_the_first_blocker_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        let dir = write_version(
            &game,
            "原版",
            r#"{"id":"原版","type":"release","clientVersion":"1.21.1","mainClass":"M"}"#,
        );
        let err = petalfall
            .upgrade_instance_files(
                &UpgradeRequest {
                    id: "原版".into(),
                    target: fabric("1.21.1", Some("0.16.10")),
                    migrations: vec![],
                    disable: vec![],
                    backup_worlds: true,
                    carry_worlds: None,
                },
                None,
            )
            .await
            .unwrap_err();
        match err {
            CoreError::InstanceUpgradeBlocked { id, blocker } => {
                assert_eq!(id, "原版");
                assert_eq!(blocker, UpgradeBlocker::NotIsolated);
            }
            other => panic!("期望被拦下，得到 {other:?}"),
        }
        assert!(!record_path(&dir).exists());
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            None
        );
    }
}
