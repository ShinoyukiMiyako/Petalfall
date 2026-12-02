//! 升级游戏版本：预检、执行、读升级记录与回滚升级。执行是长任务，进度经 core-event 推送并带 `task_id`；取消时
//! 按升级记录退回到升级前，退回做完才返回。回滚升级是普通命令。
#![allow(unused_variables, reason = "地基占位：升级命令")]

use petalfall_core::{
    EventSink, ModMigrationItem, RecordedBackup, UpgradeRequest, UpgradeStage, UpgradeTarget,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::commands::instance_clone::ClonePreviewDto;
use crate::commands::instances::{InstallSpecDto, InstanceLocks};
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 升级目标。嵌套字段 snake_case。
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code, reason = "地基占位：升级命令")]
pub struct UpgradeTargetArg {
    pub mc_version: String,
    /// fabric / quilt / forge / neoforge；原版为 null。
    pub loader: Option<String>,
    pub loader_version: Option<String>,
}

/// 玩家对一个 Mod 的选择：更新到 `mod_version_id`。
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code, reason = "地基占位：升级命令")]
pub struct MigrationChoiceArg {
    pub file_name: String,
    pub mod_version_id: String,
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
    pub mods: Vec<ModMigrationItem>,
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
#[allow(dead_code, reason = "地基占位：升级命令")]
pub(crate) fn upgrade_target(arg: &UpgradeTargetArg) -> Result<UpgradeTarget, CommandError> {
    unimplemented!("地基占位：升级命令")
}

/// 升级前的预检（联网），不写盘、不占实例。target 不合法报 invalid_argument。
#[tauri::command]
pub async fn preview_instance_upgrade(
    id: String,
    target: UpgradeTargetArg,
    facade: State<'_, Facade>,
) -> Result<UpgradePreviewDto, CommandError> {
    unimplemented!("地基占位：升级命令")
}

/// 升级游戏版本（长任务）。migrations 的文件名重复、disable 有重复或与 migrations 相交报 invalid_argument
/// （detail.field 为 migrations 或 disable）；被拦下报 instance_upgrade_blocked；其余同 clone_instance。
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
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<UpgradeOutcomeDto, CommandError> {
    unimplemented!("地基占位：升级命令")
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code, reason = "地基占位：升级命令")]
pub(crate) async fn upgrade_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    request: UpgradeRequest,
    events: &EventSink,
) -> Result<UpgradeOutcomeDto, CommandError> {
    unimplemented!("地基占位：升级命令")
}

/// 实例最近一次升级的记录，没有为 null。
#[tauri::command]
pub async fn get_upgrade_record(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Option<UpgradeRecordDto>, CommandError> {
    unimplemented!("地基占位：升级命令")
}

/// 回滚最近一次升级（普通命令，不是长任务）。实例以 upgrading 占住。
#[tauri::command]
pub async fn revert_instance_upgrade(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<RevertOutcomeDto, CommandError> {
    unimplemented!("地基占位：升级命令")
}
