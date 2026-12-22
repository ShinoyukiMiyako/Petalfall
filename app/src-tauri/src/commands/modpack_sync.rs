//! 整合包就地更新：整合包卡要的状态、版本表与更新记录，取更新计划，更新、回到上一版与处理中断的更新三个长任务，
//! 清备份与跟随级别。对齐引擎在 core 的 `pack_sync`；这里只做入参解析、实例占用、任务登记与 DTO 转换。
//!
//! 三个长任务都以「安装」占住实例，连同它继承链上的基底与这次要换上的原版、加载器版本目录：期间启动、改名、删除、
//! 补全与改 Mod 都报 `instance_busy`。更新与回到上一版在应用日志写下之前可以取消，写下之后不再看取消、做完为止；
//! 处理中断的更新从一开始就有日志，全程不看取消。

use std::future::Future;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use petalfall_core::data_format::GuardMode;
use petalfall_core::modpack::strip_minecraft_prefix;
use petalfall_core::pack_sync::model::{
    BackfillReport, ConfirmReason, LineChange, PackBackupInfo, PackLine, PlanCounts, PlanMod,
    RollbackTarget, VersionKey, VersionRef,
};
use petalfall_core::pack_sync::store::{
    self, DelistKind, DelistSignal, Established, HistoryKind, HistoryMod, JournalKind, Lenient,
    PackRecord, PauseReason, Provenance,
};
use petalfall_core::{
    BackupClear, BackupUsage, EventSink, FinishMode, FollowLevel, HistoryEntry, ManagedMod,
    ModpackVersionBrief, OriginLookup, PackLoader, PendingApply, Petalfall, PlanChoices,
    PlannedUpdate, Platform, SyncOutcome, SyncStatus, UpdateRequest, VersionChoice,
};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, State};

use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::pack_gate::{
    active_revocations_and_switches, ensure_apply_allowed, ensure_signed_not_revoked,
    ensure_source_allowed, ensure_target_not_revoked, instance_platform_binding,
};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::revocation::RevocationState;
use crate::tasks::{TaskHandle, TaskRegistry, CANCEL_GRACE};

// ---------------------------------------------------------------- DTO

/// 落盘的取值这一版认不出（更新的版本写的）时对外报的值。
const UNKNOWN: &str = "unknown";

#[derive(Debug, Serialize)]
pub struct PackVersionRefDto {
    pub version_id: String,
    pub version_number: Option<String>,
    pub name: Option<String>,
    pub published_at: Option<String>,
}

impl From<VersionRef> for PackVersionRefDto {
    fn from(version: VersionRef) -> Self {
        Self {
            version_id: version.version_id,
            version_number: version.version_number,
            name: version.name,
            published_at: version.published_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DelistSignalDto {
    /// version | project | unknown
    pub kind: &'static str,
    pub version_id: String,
    pub seen_at: u64,
}

impl From<DelistSignal> for DelistSignalDto {
    fn from(signal: DelistSignal) -> Self {
        Self {
            kind: lenient(&signal.kind, delist_label),
            version_id: signal.version_id,
            seen_at: signal.seen_at,
        }
    }
}

/// 没做完的那次更新或回滚：两端都是带称呼的版本。
#[derive(Debug, Serialize)]
pub struct PendingApplyDto {
    /// update | rollback | unknown
    pub kind: &'static str,
    pub from: Option<PackVersionRefDto>,
    pub to: PackVersionRefDto,
    pub created_at: u64,
}

impl From<PendingApply> for PendingApplyDto {
    fn from(pending: PendingApply) -> Self {
        Self {
            kind: lenient(&pending.kind, journal_label),
            from: pending.from.map(Into::into),
            to: pending.to.into(),
            created_at: pending.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PackBackupDto {
    pub backup_id: String,
    pub version: PackVersionRefDto,
    pub bytes: u64,
    pub created_at: u64,
}

impl From<PackBackupInfo> for PackBackupDto {
    fn from(backup: PackBackupInfo) -> Self {
        Self {
            backup_id: backup.backup_id,
            version: backup.version.into(),
            bytes: backup.bytes,
            created_at: backup.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackBackupUsageDto {
    pub pack: Vec<PackBackupDto>,
    pub player_bytes: u64,
    pub total_bytes: u64,
}

impl From<BackupUsage> for ModpackBackupUsageDto {
    fn from(usage: BackupUsage) -> Self {
        Self {
            pack: usage.pack.into_iter().map(Into::into).collect(),
            player_bytes: usage.player_bytes,
            total_bytes: usage.total_bytes,
        }
    }
}

/// `backup_id` 是整合包旧文件那份备份的 id，原样交回 rollback_modpack。
#[derive(Debug, Serialize)]
pub struct RollbackTargetDto {
    pub backup_id: String,
    pub version: PackVersionRefDto,
}

impl From<RollbackTarget> for RollbackTargetDto {
    fn from(target: RollbackTarget) -> Self {
        Self {
            backup_id: target.pack_backup,
            version: target.version.into(),
        }
    }
}

/// 整合包记录里、落在 mods/ 顶层的 Mod。`path` 与 `file_name` 都是启用态写法（不含 .disabled）。
#[derive(Debug, Serialize)]
pub struct ManagedModDto {
    pub path: String,
    pub file_name: String,
    pub disabled: bool,
    pub modified: bool,
    pub project_id: Option<String>,
}

impl From<ManagedMod> for ManagedModDto {
    fn from(managed: ManagedMod) -> Self {
        Self {
            path: managed.path,
            file_name: managed.file_name,
            disabled: managed.disabled,
            modified: managed.modified,
            project_id: managed.project_id,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackSyncStatusDto {
    /// import | backfill | unknown；还没建账为 `null`。
    pub ledger: Option<&'static str>,
    pub platform: Option<Platform>,
    pub project_id: Option<String>,
    pub current: Option<PackVersionRefDto>,
    pub minecraft: Option<String>,
    pub loader: Option<PackLoader>,
    pub pack_sha512_known: bool,
    /// none | prompt | auto
    pub level: &'static str,
    pub delay_24h: bool,
    /// rollback | downgrade | delisted | team_changed | unknown
    pub paused: Option<&'static str>,
    pub delisted: Option<DelistSignalDto>,
    pub modified_versions: Vec<String>,
    pub pending: Option<PendingApplyDto>,
    pub backups: ModpackBackupUsageDto,
    pub rollback_target: Option<RollbackTargetDto>,
    pub managed_mods: Vec<ManagedModDto>,
}

impl From<SyncStatus> for ModpackSyncStatusDto {
    fn from(status: SyncStatus) -> Self {
        let (platform, project_id) = match status.binding {
            Some(binding) => (Some(binding.platform), Some(binding.project_id)),
            None => (None, None),
        };
        Self {
            ledger: status
                .established
                .as_ref()
                .map(|established| lenient(established, established_label)),
            platform,
            project_id,
            current: status.current.map(Into::into),
            minecraft: status.minecraft,
            loader: status.loader,
            pack_sha512_known: status.pack_sha512_known,
            level: level_label(status.level),
            delay_24h: status.delay_24h,
            paused: status
                .paused
                .as_ref()
                .map(|reason| lenient(reason, pause_label)),
            delisted: status.delisted.map(Into::into),
            modified_versions: status.modified_versions,
            pending: status.pending.map(Into::into),
            backups: status.backups.into(),
            rollback_target: status.rollback_target.map(Into::into),
            managed_mods: status.managed_mods.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackVersionDto {
    pub version: ModpackVersionBrief,
    pub same_line: bool,
    pub current: bool,
    pub newer: bool,
    pub modified_after_publish: bool,
}

impl From<VersionChoice> for ModpackVersionDto {
    fn from(choice: VersionChoice) -> Self {
        Self {
            version: choice.brief,
            same_line: choice.same_line,
            current: choice.current,
            newer: choice.newer,
            modified_after_publish: choice.modified_after_publish,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanLineDto {
    pub from: PackLine,
    pub to: PackLine,
    /// same | loader_version | line
    pub change: &'static str,
    /// 当前与目标的加载器版本；没有加载器为 `null`。三种 change 都照填。
    pub loader_from: Option<String>,
    pub loader_to: Option<String>,
}

/// 版本线的变化连同两端的加载器版本。没换线时两端的线相同，取应用后的包记录；加载器版本没变时两端都取它记的版本，
/// 与另两种变化一样去掉 MC 前缀（`1.20.1-47.2.0` 报 `47.2.0`）。
fn plan_line(change: LineChange, after: &PackRecord) -> PlanLineDto {
    let line = PackLine {
        minecraft: after.minecraft.clone(),
        loader: after.loader.as_ref().map(|loader| loader.kind),
    };
    match change {
        LineChange::Same => {
            let loader = after
                .loader
                .as_ref()
                .map(|loader| strip_minecraft_prefix(&loader.version, &after.minecraft).to_owned());
            PlanLineDto {
                from: line.clone(),
                to: line,
                change: "same",
                loader_from: loader.clone(),
                loader_to: loader,
            }
        }
        LineChange::LoaderVersion { from, to } => PlanLineDto {
            from: line.clone(),
            to: line,
            change: "loader_version",
            loader_from: Some(from),
            loader_to: Some(to),
        },
        LineChange::Line {
            from,
            to,
            loader_from,
            loader_to,
        } => PlanLineDto {
            from,
            to,
            change: "line",
            loader_from,
            loader_to,
        },
    }
}

#[derive(Debug, Serialize)]
pub struct BackfillDto {
    pub version: PackVersionRefDto,
    pub unmodified: usize,
    pub modified: Vec<String>,
    pub missing: Vec<String>,
}

impl From<BackfillReport> for BackfillDto {
    fn from(report: BackfillReport) -> Self {
        Self {
            version: report.version.into(),
            unmodified: report.unmodified,
            modified: report.modified,
            missing: report.missing,
        }
    }
}

/// 平铺成 `{ key, kind, ...载荷 }`；`key` 原样交回 update_modpack 的 `confirmed`。
#[derive(Debug, Serialize)]
pub struct ConfirmReasonDto {
    pub key: String,
    #[serde(flatten)]
    pub reason: ConfirmReason,
}

#[derive(Debug, Serialize)]
pub struct ModpackPlanDto {
    pub from: Option<PackVersionRefDto>,
    pub target: PackVersionRefDto,
    pub pack_sha512: String,
    pub pack_bytes: u64,
    pub digest: String,
    pub line: PlanLineDto,
    pub download_bytes: u64,
    pub backfill: Option<BackfillDto>,
    pub counts: PlanCounts,
    pub added: Vec<PlanMod>,
    pub updated: Vec<PlanMod>,
    pub removed: Vec<PlanMod>,
    pub older: Vec<PlanMod>,
    pub bundled_changed: Vec<String>,
    pub scripts_changed: usize,
    pub player_replaced: Vec<String>,
    pub soft_kept: Vec<String>,
    pub not_placed: Vec<String>,
    pub disabled_kept: usize,
    pub disabled_maybe_reenabled: Vec<String>,
    pub extra_mods: usize,
    pub recently_delisted: bool,
    pub reasons: Vec<ConfirmReasonDto>,
}

impl From<PlannedUpdate> for ModpackPlanDto {
    fn from(planned: PlannedUpdate) -> Self {
        let PlannedUpdate {
            plan,
            summary,
            reasons,
            digest,
            pack_bytes,
        } = planned;
        let pack_sha512 = match plan.target_key {
            VersionKey::Platform { pack_sha512, .. } => pack_sha512,
            VersionKey::Signed { .. } => String::new(),
        };
        Self {
            from: plan.from.map(Into::into),
            target: plan.target.into(),
            pack_sha512,
            pack_bytes,
            digest,
            line: plan_line(plan.line_change, &plan.ledger_after.pack),
            download_bytes: plan.download_bytes,
            backfill: plan.backfill.map(Into::into),
            counts: summary.counts,
            added: summary.added,
            updated: summary.updated,
            removed: summary.removed,
            older: summary.older,
            bundled_changed: summary.bundled_changed,
            scripts_changed: summary.scripts_changed,
            player_replaced: summary.player_replaced,
            soft_kept: summary.soft_kept,
            not_placed: summary.not_placed,
            disabled_kept: summary.disabled_kept,
            disabled_maybe_reenabled: summary.disabled_maybe_reenabled,
            extra_mods: summary.extra_mods,
            recently_delisted: summary.recently_delisted,
            reasons: reasons
                .into_iter()
                .map(|reason| ConfirmReasonDto {
                    key: reason.key(),
                    reason,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackSyncOutcomeDto {
    pub instance_id: String,
    /// 实例此刻所在的版本：更新与完成为目标，回滚为上一版，撤回为中断前的版本。
    pub version: PackVersionRefDto,
    pub history_id: String,
    pub loader_changed: bool,
    pub backup_ids: Vec<String>,
    /// 两次核对都对不上、没碰并移出整合包记录的文件。
    pub unlinked: Vec<String>,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

fn outcome_dto(id: &str, outcome: SyncOutcome) -> ModpackSyncOutcomeDto {
    ModpackSyncOutcomeDto {
        instance_id: id.to_owned(),
        version: outcome.version.into(),
        history_id: outcome.history_id,
        loader_changed: outcome.loader_changed,
        backup_ids: outcome.backup_ids,
        unlinked: outcome.unlinked,
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

#[derive(Debug, Serialize)]
pub struct HistoryModDto {
    pub path: String,
    pub project_id: Option<String>,
    pub title: Option<String>,
    /// platform | bundled | unknown
    pub provenance: &'static str,
}

impl From<HistoryMod> for HistoryModDto {
    fn from(entry: HistoryMod) -> Self {
        Self {
            provenance: lenient(&entry.provenance, provenance_label),
            path: entry.path,
            project_id: entry.project_id,
            title: entry.title,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackHistoryEntryDto {
    pub id: String,
    pub at: u64,
    /// update | rollback | finish | revert | unknown
    pub kind: &'static str,
    pub from: Option<PackVersionRefDto>,
    pub to: PackVersionRefDto,
    pub minecraft_from: Option<String>,
    pub minecraft_to: Option<String>,
    pub loader_from: Option<PackLoader>,
    pub loader_to: Option<PackLoader>,
    pub added: Vec<HistoryModDto>,
    pub updated: Vec<HistoryModDto>,
    pub removed: Vec<HistoryModDto>,
    pub bundled_changed: Vec<String>,
    pub scripts_changed: usize,
    pub player_backed_up: Vec<String>,
    pub soft_kept: Vec<String>,
    pub not_placed: Vec<String>,
    pub unlinked: Vec<String>,
    pub disabled_maybe_reenabled: Vec<String>,
    pub backup_ids: Vec<String>,
    /// 服主为这一版写的更新说明（已过滤），只有自托管签名整合包的更新才有。
    pub update_notes: Option<String>,
}

impl From<HistoryEntry> for ModpackHistoryEntryDto {
    fn from(entry: HistoryEntry) -> Self {
        let mods = |list: Vec<HistoryMod>| -> Vec<HistoryModDto> {
            list.into_iter().map(Into::into).collect()
        };
        Self {
            kind: lenient(&entry.kind, history_label),
            id: entry.id,
            at: entry.at,
            from: entry.from.map(Into::into),
            to: entry.to.into(),
            minecraft_from: entry.minecraft_from,
            minecraft_to: entry.minecraft_to,
            loader_from: entry.loader_from,
            loader_to: entry.loader_to,
            added: mods(entry.added),
            updated: mods(entry.updated),
            removed: mods(entry.removed),
            bundled_changed: entry.bundled_changed,
            scripts_changed: entry.scripts_changed,
            player_backed_up: entry.player_backed_up,
            soft_kept: entry.soft_kept,
            not_placed: entry.not_placed,
            unlinked: entry.unlinked,
            disabled_maybe_reenabled: entry.disabled_maybe_reenabled,
            backup_ids: entry.backup_ids,
            update_notes: entry.update_notes,
        }
    }
}

// ---------------------------------------------------------------- 落盘枚举的对外写法

/// 认得的按各自的写法，认不出的一律 `unknown`：前端只认这一组取值，原样转出更新的版本写的取值它会抛错。
fn lenient<T: Copy>(value: &Lenient<T>, label: fn(T) -> &'static str) -> &'static str {
    match value {
        Lenient::Known(known) => label(*known),
        Lenient::Unknown(_) => UNKNOWN,
    }
}

fn established_label(established: Established) -> &'static str {
    match established {
        Established::Import => "import",
        Established::Backfill => "backfill",
    }
}

fn level_label(level: FollowLevel) -> &'static str {
    match level {
        FollowLevel::None => "none",
        FollowLevel::Prompt => "prompt",
        FollowLevel::Auto => "auto",
    }
}

fn pause_label(reason: PauseReason) -> &'static str {
    match reason {
        PauseReason::Rollback => "rollback",
        PauseReason::Downgrade => "downgrade",
        PauseReason::Delisted => "delisted",
        PauseReason::TeamChanged => "team_changed",
    }
}

fn delist_label(kind: DelistKind) -> &'static str {
    match kind {
        DelistKind::Version => "version",
        DelistKind::Project => "project",
    }
}

fn journal_label(kind: JournalKind) -> &'static str {
    match kind {
        JournalKind::Update => "update",
        JournalKind::Rollback => "rollback",
        JournalKind::Adopt => "adopt",
    }
}

fn history_label(kind: HistoryKind) -> &'static str {
    match kind {
        HistoryKind::Update => "update",
        HistoryKind::Rollback => "rollback",
        HistoryKind::Finish => "finish",
        HistoryKind::Revert => "revert",
        HistoryKind::Adopt => "adopt",
    }
}

fn provenance_label(provenance: Provenance) -> &'static str {
    match provenance {
        Provenance::Platform => "platform",
        Provenance::Bundled => "bundled",
        Provenance::Unknown => UNKNOWN,
    }
}

// ---------------------------------------------------------------- 入参

/// 不能为空的字符串入参，去掉首尾空白。
fn required<'a>(field: &str, value: &'a str) -> Result<&'a str, CommandError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CommandError::invalid_argument(format!("{field} 不能为空")));
    }
    Ok(trimmed)
}

/// 收字符串的取值认不出：报 invalid_argument，detail 带上是哪个入参与收到的原值。
fn unknown_value(field: &str, value: &str, allowed: &str) -> CommandError {
    CommandError::invalid_argument(format!("{field} 只能是 {allowed}，收到的是 {value}"))
        .with_detail(json!({ "field": field, "value": value }))
}

fn parse_finish_mode(raw: &str) -> Result<FinishMode, CommandError> {
    match raw {
        "complete" => Ok(FinishMode::Complete),
        "revert" => Ok(FinishMode::Revert),
        other => Err(unknown_value("mode", other, "complete 或 revert")),
    }
}

fn parse_backup_clear(raw: &str) -> Result<BackupClear, CommandError> {
    match raw {
        "pack" => Ok(BackupClear::Pack),
        "player" => Ok(BackupClear::Player),
        "all" => Ok(BackupClear::All),
        other => Err(unknown_value("which", other, "pack、player 或 all")),
    }
}

/// 认得的级别都交给 core：哪些级别这一版能设、本地文件导入的实例能设什么，由 core 一处判定。
fn parse_follow_level(raw: &str) -> Result<FollowLevel, CommandError> {
    match raw {
        "none" => Ok(FollowLevel::None),
        "prompt" => Ok(FollowLevel::Prompt),
        "auto" => Ok(FollowLevel::Auto),
        other => Err(unknown_value("level", other, "none 或 prompt")),
    }
}

/// 实例的应用日志 `<实例目录>/.petalfall/sync-journal.json`。实例名不能安全拼进路径时报 invalid_argument；
/// 调用方排在登记任务之前，名字不对的任务不占任务 id。
fn journal_path(petalfall: &Petalfall, id: &str) -> Result<PathBuf, CommandError> {
    Ok(store::meta_dir(&petalfall.instance_dir(id)?).join(store::SYNC_JOURNAL_FILE))
}

// ---------------------------------------------------------------- 取消语义

/// 更新与回到上一版的取消语义。应用日志写下之前同 [`TaskHandle::run`]：取消之后的失败一律报 `cancelled`，宽限期满
/// 还没停下就放弃主体，这时实例还没动过。日志写下之后改名已经开始，半途放弃会把实例留在两版之间，所以不再看取消、
/// 等主体做完，结果原样返回：成功照常成功，失败报失败本身，日志留给 finish_modpack_update 收尾。
///
/// 日志写没写下优先看单调标记 `committed`（日志落盘后即置为真，即使收尾阶段已经删掉日志仍保持为真），
/// 未置位时再查日志文件在不在，兜住写盘完成到置位之间的极窄窗口。
async fn run_until_applied<T>(
    task: &TaskHandle<'_>,
    journal: &Path,
    committed: &AtomicBool,
    work: impl Future<Output = Result<T, CommandError>>,
) -> Result<T, CommandError> {
    let token = task.token();
    let mut work = std::pin::pin!(work);
    let outcome = match token.run_until_cancelled(work.as_mut()).await {
        Some(outcome) => outcome,
        None => {
            if apply_committed(journal, committed).await {
                return work.await;
            }
            match tokio::time::timeout(CANCEL_GRACE, work.as_mut()).await {
                Ok(outcome) => outcome,
                Err(_) => {
                    // 宽限期里可能刚写下日志：这时同样做完为止。
                    if apply_committed(journal, committed).await {
                        return work.await;
                    }
                    tracing::warn!(
                        journal = %journal.display(),
                        "取消后任务未在宽限期内停下，应用日志还没写下，已放弃"
                    );
                    return Err(CommandError::cancelled());
                }
            }
        }
    };
    if let Err(err) = &outcome {
        if token.is_cancelled() && !err.is_cancelled() && !apply_committed(journal, committed).await
        {
            tracing::info!(
                code = err.code,
                "取消后任务在写下应用日志之前失败，按取消上报"
            );
            return Err(CommandError::cancelled());
        }
    }
    outcome
}

async fn apply_committed(journal: &Path, committed: &AtomicBool) -> bool {
    committed.load(Ordering::Acquire) || journal_written(journal).await
}

/// 应用日志在不在。判断不了（权限、磁盘出错）时按已写下处理：宁可等主体做完，也不在改名途中放弃。
async fn journal_written(journal: &Path) -> bool {
    match tokio::fs::try_exists(journal).await {
        Ok(exists) => exists,
        Err(err) => {
            tracing::warn!(journal = %journal.display(), error = %err, "查不了应用日志在不在，按已写下处理");
            true
        }
    }
}

// ---------------------------------------------------------------- 只读命令

/// 整合包卡要的状态：账本怎么来的、绑定的平台与工程、当前版本、跟随级别与暂停、下架信号、发布后被改过的版本、
/// 没做完的更新、备份占用、能回到的上一版与 Mod 页要标的整合包 Mod。只读本机，不联网，不占实例。
///
/// 实例不存在报 `version_not_installed`；没有整合包记录报 `modpack_sync_not_platform`；账本、订阅、日志或备份记录
/// 读不懂报 `json_file_invalid`（detail.path）。本地文件导入的实例照常返回，平台与工程为 `null`、级别为 `none`。
#[tauri::command]
pub async fn modpack_sync_status(
    id: String,
    facade: State<'_, Facade>,
) -> Result<ModpackSyncStatusDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.modpack_sync_status(&id).await?.into())
}

/// 版本下拉的数据：平台上状态为 listed、有主文件的版本，发布时刻新到旧。当前版本不在里面时没有一条 `current` 为真。
/// 不看跟随级别，不占实例。远程开关停用本平台时报 `pack_updates_suspended`。
/// 平台请求失败照常报错，网络层失败带 `detail.network`。
#[tauri::command]
pub async fn list_modpack_versions(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<Vec<ModpackVersionDto>, CommandError> {
    list_modpack_versions_with(&facade, &revocations, &app.package_info().version, &id).await
}

async fn list_modpack_versions_with(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    id: &str,
) -> Result<Vec<ModpackVersionDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let binding = instance_platform_binding(&petalfall, id).await;
    let (_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_source_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    Ok(petalfall
        .list_modpack_versions(id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

/// 更新记录，新的在前，最多 50 条；还没有记录时为空数组。
#[tauri::command]
pub async fn modpack_update_history(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Vec<ModpackHistoryEntryDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .modpack_update_history(&id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

/// 此刻可以改用整合包版本的配置：曾在更新时保留现有内容、玩家改过、又与整合包当前版本那份不同的文件，按路径排序，
/// 写法取盘上的。只读本机，不联网，不占实例；带着没做完的更新或还没建立整合包记录时为空数组。
#[tauri::command]
pub async fn modpack_adoptable_files(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Vec<String>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.adoptable_pack_files(&id).await?)
}

// ---------------------------------------------------------------- 计划

/// 把实例对齐到平台上的 `version_id` 会做什么：差异摘要、要确认的理由与摘要哈希（交回 update_modpack）。
/// `choices` 省略等于三组都为空。以「改动」占住实例（游戏开着也能算），登记 `task_id` 只为能 cancel_task；
/// 只在要先把整包下到暂存区时推下载进度，不推步骤。
///
/// 实例带着没做完的更新报 `modpack_sync_pending`；关了版本隔离报 `modpack_sync_isolation_off`；平台请求没有完整
/// 成功报 `modpack_sync_unverified` 或网络错误。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn plan_modpack_update(
    app: AppHandle,
    task_id: String,
    id: String,
    version_id: String,
    choices: Option<PlanChoices>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackPlanDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = plan_modpack_update_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &id,
        &version_id,
        choices,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
async fn plan_modpack_update_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    id: &str,
    version_id: &str,
    choices: Option<PlanChoices>,
    events: &EventSink,
) -> Result<ModpackPlanDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    let version = semver::Version::new(1, 0, 0);
    plan_modpack_update_with_revocations(
        facade,
        &revocations,
        &version,
        tasks,
        locks,
        task_id,
        id,
        version_id,
        choices,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn plan_modpack_update_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    id: &str,
    version_id: &str,
    choices: Option<PlanChoices>,
    events: &EventSink,
) -> Result<ModpackPlanDto, CommandError> {
    let version_id = required("versionId", version_id)?;
    let choices = choices.unwrap_or_default();
    let snapshot = facade.snapshot().await;
    snapshot.instance_dir(id)?;
    let binding = instance_platform_binding(&snapshot, id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    // 无论目录是否同时存在 modpack.json，只要存在签名档绑定且签名者已吊销一律拦截。
    ensure_signed_not_revoked(&snapshot, revocation_list.as_deref(), id).await?;
    if let Some((platform, project_id)) = binding.as_ref() {
        ensure_target_not_revoked(
            revocation_list.as_deref(),
            id,
            *platform,
            project_id,
            version_id,
        )?;
    }
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    let planned = task
        .run(async {
            Ok(petalfall
                .plan_modpack_update(id, version_id, &choices, Some(events))
                .await?)
        })
        .await?;
    petalfall_core::pack_gate::ensure_ledger_files_not_revoked(
        id,
        revocation_list.as_deref(),
        &planned.plan.ledger_after,
    )?;
    Ok(planned.into())
}

// ---------------------------------------------------------------- 三个长任务

/// update_modpack 的入参，字符串还没校验。
struct UpdateArgs<'a> {
    id: &'a str,
    version_id: &'a str,
    plan_digest: &'a str,
    confirmed: Vec<String>,
    choices: Option<PlanChoices>,
}

/// 长任务：把整合包实例就地更新到平台上的 `version_id`。`plan_digest` 与 `confirmed` 取自 plan_modpack_update 的
/// `digest` 与全部 `reasons[].key`，`choices` 与取计划时传的相同。开工时按此刻的平台与盘上重算计划，摘要不同或有
/// 没确认的理由报 `modpack_sync_plan_changed`（detail.digest 为新的摘要、detail.unconfirmed），不改用此刻的最新版本。
///
/// 以「安装」占住实例，连同它继承链上的基底与目标版本要装的原版、加载器版本目录。应用日志写下之前可以取消，
/// 1 秒内以 `cancelled` 返回、实例不动，暂存区留着下次续用；写下之后不看取消，做完照常返回。中途出错而日志已经
/// 写下时实例留在未完成状态，启动报 `modpack_sync_pending`，由 finish_modpack_update 收尾。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它报 `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_modpack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    version_id: String,
    plan_digest: String,
    confirmed: Vec<String>,
    choices: Option<PlanChoices>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = update_modpack_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        UpdateArgs {
            id: &id,
            version_id: &version_id,
            plan_digest: &plan_digest,
            confirmed,
            choices,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[cfg(test)]
async fn update_modpack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: UpdateArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    let version = semver::Version::new(1, 0, 0);
    update_modpack_with_revocations(
        facade,
        &revocations,
        &version,
        tasks,
        locks,
        task_id,
        game_dir,
        args,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn update_modpack_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: UpdateArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let id = args.id;
    let version_id = required("versionId", args.version_id)?;
    let request = UpdateRequest {
        digest: required("planDigest", args.plan_digest)?.to_owned(),
        confirmed: args.confirmed,
        choices: args.choices.unwrap_or_default(),
    };
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let journal = journal_path(&snapshot, id)?;
    let binding = instance_platform_binding(&snapshot, id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    // 无论目录是否同时存在 modpack.json，只要存在签名档绑定且签名者已吊销一律拦截。
    ensure_signed_not_revoked(&snapshot, revocation_list.as_deref(), id).await?;
    if let Some((platform, project_id)) = binding.as_ref() {
        ensure_target_not_revoked(
            revocation_list.as_deref(),
            id,
            *platform,
            project_id,
            version_id,
        )?;
    }
    let task = tasks.register(task_id)?;
    let committed = Arc::new(AtomicBool::new(false));
    let mut petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone())
        .with_apply_committed(Arc::clone(&committed));
    if let Some(list) = revocation_list.clone() {
        petalfall = petalfall.with_revocations(list);
    }
    let outcome = run_until_applied(&task, &journal, &committed, async {
        // 读继承链与整合包记录之前先过游戏目录的数据格式关卡，理由同启动。
        petalfall.guard_game_dir(GuardMode::Use).await?;
        // 取目标要问平台，放在占住实例之后：实例正被改名、删除时先报 instance_busy，而不是读整合包记录的错误。
        let mut target = None;
        let _guard = locks
            .in_dir(petalfall.game_dir())
            .acquire_with_chain(id, InstanceActivity::Installing, async {
                let begun = petalfall.begin_modpack_update(id, version_id).await?;
                let mut bases = petalfall.inheritance_chain(id).await?;
                bases.extend(begun.natural_versions.iter().cloned());
                target = Some(begun);
                Ok(bases)
            })
            .await?;
        let target = target.expect("占住实例时已取到更新目标");
        Ok(petalfall
            .update_modpack(id, target, &request, task_id, Some(events))
            .await?)
    })
    .await?;
    Ok(outcome_dto(id, outcome))
}

/// rollback_modpack 的入参，字符串还没校验。
struct RollbackArgs<'a> {
    id: &'a str,
    backup_id: &'a str,
    allow_unlisted: Option<bool>,
}

/// 长任务：回到上一版，把实例还原成那次更新之前的字节（含玩家文件的备份与版本 JSON），之后跟随暂停。`backup_id`
/// 取 modpack_sync_status 的 `rollback_target.backup_id`，不是此刻能回到的那一份报 `modpack_sync_no_backup`。
/// `allow_unlisted` 为真时不向平台核对上一版还在不在（离线也能回去）；为假或省略时核对，看不见报
/// `modpack_sync_rollback_unlisted`，请求失败照实报网络错误。实例带着没做完的更新报 `modpack_sync_pending`。
///
/// 占用、取消与 `game_dir` 同 update_modpack；连同占住的基底是还原后的版本 JSON 要继承的原版与加载器。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn rollback_modpack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    backup_id: String,
    allow_unlisted: Option<bool>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = rollback_modpack_with_revocations(
        &facade,
        &revocations,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        RollbackArgs {
            id: &id,
            backup_id: &backup_id,
            allow_unlisted,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[cfg(test)]
async fn rollback_modpack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: RollbackArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    rollback_modpack_with_revocations(
        facade,
        &revocations,
        tasks,
        locks,
        task_id,
        game_dir,
        args,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn rollback_modpack_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: RollbackArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let id = args.id;
    let backup_id = required("backupId", args.backup_id)?;
    let allow_unlisted = args.allow_unlisted.unwrap_or(false);
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let journal = journal_path(&snapshot, id)?;
    // 远程开关不拦回滚；仅当要回到的目标工程、版本、签名密钥或备份文件命中吊销列表时拒绝。
    let revocation_list = revocations.current(facade).await;
    if let Some(list) = revocation_list.as_deref() {
        ensure_signed_not_revoked(&snapshot, Some(list), id).await?;
        if let Ok(status) = snapshot.modpack_sync_status(id).await {
            if let Some(target) = status.rollback_target.as_ref() {
                if target.pack_backup == backup_id {
                    let dir = snapshot.instance_dir(id)?;
                    petalfall_core::pack_gate::ensure_backup_not_revoked(
                        &dir,
                        id,
                        status.binding.as_ref(),
                        target,
                        list,
                    )
                    .await?;
                }
            }
        }
    }
    let task = tasks.register(task_id)?;
    let committed = Arc::new(AtomicBool::new(false));
    let mut petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone())
        .with_apply_committed(Arc::clone(&committed));
    if let Some(list) = revocation_list {
        petalfall = petalfall.with_revocations(list);
    }
    let outcome = run_until_applied(&task, &journal, &committed, async {
        petalfall.guard_game_dir(GuardMode::Use).await?;
        let _guard = locks
            .in_dir(petalfall.game_dir())
            .acquire_with_chain(id, InstanceActivity::Installing, async {
                let mut bases = petalfall.rollback_bases(id, backup_id).await?;
                bases.extend(petalfall.inheritance_chain(id).await?);
                Ok(bases)
            })
            .await?;
        Ok(petalfall
            .rollback_modpack(id, backup_id, allow_unlisted, task_id, Some(events))
            .await?)
    })
    .await?;
    Ok(outcome_dto(id, outcome))
}

/// 长任务：把 `paths` 里的配置换成整合包当前版本里的内容，版本不变：玩家那份进玩家备份，记一条 `adopt` 更新记录，
/// 回到上一版时随换成当前版本的那次更新一起放回。路径取 modpack_adoptable_files 的结果，为空报 `invalid_argument`；
/// 有一个对不上可改用的文件（清单过时）或签名整合包缓存的清单已不是当前版本时报 `modpack_sync_adopt_unavailable`，
/// 什么都不动。覆盖文件要重新下载整合包本体。
///
/// 远程开关与吊销同 update_modpack（当前版本被吊销同样拒绝）；占用、取消与 `game_dir` 同 update_modpack，连同占住的
/// 基底只是实例自己的继承链。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn adopt_modpack_files(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    paths: Vec<String>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = adopt_modpack_files_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &id,
        &paths,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn adopt_modpack_files_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    paths: &[String],
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    if paths.is_empty() {
        return Err(CommandError::invalid_argument("paths 不能为空"));
    }
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let journal = journal_path(&snapshot, id)?;
    let binding = instance_platform_binding(&snapshot, id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    ensure_signed_not_revoked(&snapshot, revocation_list.as_deref(), id).await?;
    let task = tasks.register(task_id)?;
    let committed = Arc::new(AtomicBool::new(false));
    let mut petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone())
        .with_apply_committed(Arc::clone(&committed));
    if let Some(list) = revocation_list {
        petalfall = petalfall.with_revocations(list);
    }
    let outcome = run_until_applied(&task, &journal, &committed, async {
        petalfall.guard_game_dir(GuardMode::Use).await?;
        let _guard = locks
            .in_dir(petalfall.game_dir())
            .acquire_with_chain(id, InstanceActivity::Installing, async {
                Ok(petalfall.inheritance_chain(id).await?)
            })
            .await?;
        Ok(petalfall
            .adopt_pack_files(id, paths, task_id, Some(events))
            .await?)
    })
    .await?;
    Ok(outcome_dto(id, outcome))
}

/// 长任务：处理上次没做完的更新或回滚。`mode` 为 `complete` 时逐步核对后做完，为 `revert` 时逐步移回中断前的版本，
/// 认不出报 `invalid_argument`（detail.field 为 `mode`）。两次核对都对不上的文件不碰、移出整合包记录，列在结果的
/// `unlinked` 里。没有没做完的更新报 `modpack_sync_nothing_pending`。
///
/// 日志从一开始就在，全程不看取消：半途放弃只会留下另一个半截状态。占用与 `game_dir` 同 update_modpack，连同占住的
/// 基底是日志前后两份整合包记录各自的原版与加载器版本目录。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn finish_modpack_update(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    mode: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = finish_modpack_update_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &id,
        &mode,
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
async fn finish_modpack_update_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    mode: &str,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    let version = semver::Version::new(1, 0, 0);
    finish_modpack_update_with_revocations(
        facade,
        &revocations,
        &version,
        tasks,
        locks,
        task_id,
        game_dir,
        id,
        mode,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finish_modpack_update_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    mode: &str,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let mode = parse_finish_mode(mode)?;
    let mut petalfall = facade.snapshot().await;
    ensure_game_dir(&petalfall, game_dir)?;
    let dir = petalfall.instance_dir(id)?;
    // 远程开关生效时，中断续做只允许「移回」（Revert），拒绝继续做完（Complete）；目标或文件被吊销同样拒绝 Complete。
    if mode == FinishMode::Complete {
        let binding = instance_platform_binding(&petalfall, id).await;
        let (revocation_list, switches) =
            active_revocations_and_switches(facade, revocations, launcher_version).await;
        ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
        if let Some(list) = revocation_list {
            ensure_signed_not_revoked(&petalfall, Some(list.as_ref()), id).await?;
            let binding_ref =
                binding.map(
                    |(platform, project_id)| petalfall_core::pack_sync::model::Binding {
                        platform,
                        project_id,
                    },
                );
            if let Ok(Some(journal)) = store::load_journal(&dir).await {
                petalfall_core::pack_gate::ensure_journal_not_revoked(
                    &dir,
                    id,
                    binding_ref.as_ref(),
                    &journal,
                    &list,
                )
                .await?;
            }
            petalfall = petalfall.with_revocations(list);
        }
    }
    // 登记只为任务 id 不重复、cancel_task 认得它；取消令牌不挂到快照上，也不走 TaskHandle::run。
    let _task = tasks.register(task_id)?;
    petalfall.guard_game_dir(GuardMode::Use).await?;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire_with_chain(id, InstanceActivity::Installing, async {
            let mut bases = petalfall.pending_bases(id).await?;
            bases.extend(petalfall.inheritance_chain(id).await?);
            Ok(bases)
        })
        .await?;
    let outcome = petalfall
        .finish_modpack_update(id, mode, Some(events))
        .await?;
    Ok(outcome_dto(id, outcome))
}

// ---------------------------------------------------------------- 备份与跟随级别

/// 清掉整合包更新留下的备份：`which` 为 `pack`（整合包旧文件）、`player`（玩家改过、被换回的文件）或 `all`，认不出报
/// `invalid_argument`（detail.field 为 `which`）。返回清完之后的占用。以「改动」占住实例；带着没做完的更新报
/// `modpack_sync_pending`：那次更新换下来的文件就在备份区里，清掉就移不回去了。
#[tauri::command]
pub async fn clear_modpack_backups(
    id: String,
    which: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackBackupUsageDto, CommandError> {
    clear_modpack_backups_with(&facade, &locks, &id, &which).await
}

async fn clear_modpack_backups_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    which: &str,
) -> Result<ModpackBackupUsageDto, CommandError> {
    let which = parse_backup_clear(which)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.clear_modpack_backups(id, which).await?.into())
}

/// 设整合包的跟随级别：这一版只收 `none` 与 `prompt`，本地文件导入的实例只收 `none`，其余报 `invalid_argument`
/// （detail.field 为 `level`）。设为 `prompt` 时同时解除暂停。没有整合包记录报 `modpack_sync_not_platform`。以「改动」占住实例。
#[tauri::command]
pub async fn set_modpack_follow_level(
    id: String,
    level: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    set_modpack_follow_level_with(&facade, &locks, &id, &level).await
}

async fn set_modpack_follow_level_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    level: &str,
) -> Result<(), CommandError> {
    let level = parse_follow_level(level)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.set_modpack_follow_level(id, level).await?)
}

/// 从本地 `.mrpack` 导入、还不知道平台来源的整合包实例补认一次来源，整合包卡打开时调：按账本记的包 sha512 问 Modrinth，
/// 认出来就把 `modpack.json` 与归属账本改写成与从平台装来的一样；平台答复没有时记下，以后不再问。这次认出并写下了来源时返回
/// 真，前端据此重读实例列表。不用问的（来源已知、答复过没有、不是 `.mrpack`、没有账本或账本没记 sha512）不联网；没问成（断网、
/// 平台出错或超时）只记日志、不写，下次打开再问。问平台时不占实例，写之前以「改动」占住。实例不存在报 `version_not_installed`。
#[tauri::command]
pub async fn identify_modpack_origin(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<bool, CommandError> {
    identify_modpack_origin_with(&facade, &locks, &id).await
}

async fn identify_modpack_origin_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<bool, CommandError> {
    let petalfall = facade.snapshot().await;
    let OriginLookup::Answered(answer) = petalfall.look_up_modpack_origin(id).await? else {
        return Ok(false);
    };
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.record_modpack_origin(id, &answer).await?)
}

/// 测试用：在实例目录里放一份没做完的更新留下的应用日志（自带格式快照里的第一份）。
#[cfg(test)]
pub(crate) fn write_pending_journal(version_dir: &Path) {
    let samples: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../crates/petalfall-core/testdata/data-format/current/sync-journal.json"
    ))
    .unwrap();
    let meta = store::meta_dir(version_dir);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(
        meta.join(store::SYNC_JOURNAL_FILE),
        serde_json::to_vec_pretty(&samples[0]).unwrap(),
    )
    .unwrap();
}

#[cfg(test)]
mod tests;
