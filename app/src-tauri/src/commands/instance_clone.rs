//! 复制实例：预检与执行。执行是长任务，进度经 core-event 推送并带 `task_id`；换位提交开始之后不再理会取消。
#![allow(unused_variables, reason = "地基占位：克隆命令")]

use petalfall_core::{ClonePreview, EventSink};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::commands::instances::InstanceLocks;
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::tasks::TaskRegistry;

/// 复制前的预检结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClonePreviewDto {
    pub id: String,
    /// 要复制的字节数与文件数，不随复制的部分已去掉。
    pub bytes: u64,
    pub files: u64,
    /// 游戏目录所在盘的剩余空间。
    pub available_bytes: u64,
    /// 实例隔离；为 false 时副本与原实例共用 Mod 与存档。
    pub isolated: bool,
    /// 拦着复制的问题，每项形状同 [`clone_blocker_json`](crate::commands::error::clone_blocker_json)。
    pub blockers: Vec<Value>,
}

/// 一次复制的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloneOutcomeDto {
    pub id: String,
    pub new_id: String,
    pub bytes: u64,
    pub files: u64,
}

#[allow(dead_code, reason = "地基占位：克隆命令")]
pub(crate) fn clone_preview_dto(preview: ClonePreview) -> ClonePreviewDto {
    unimplemented!("地基占位：克隆命令")
}

/// 复制前的预检，不写盘、不占实例。
#[tauri::command]
pub async fn preview_instance_clone(
    id: String,
    facade: State<'_, Facade>,
) -> Result<ClonePreviewDto, CommandError> {
    unimplemented!("地基占位：克隆命令")
}

/// 复制实例（长任务）。新名字按命名规则校验（invalid_argument，detail.rule）；实例在忙报 instance_busy；
/// 被拦下报 instance_clone_blocked；切换过游戏目录报 game_dir_changed。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn clone_instance(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    new_name: String,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<CloneOutcomeDto, CommandError> {
    unimplemented!("地基占位：克隆命令")
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code, reason = "地基占位：克隆命令")]
pub(crate) async fn clone_instance_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    new_name: &str,
    events: &EventSink,
) -> Result<CloneOutcomeDto, CommandError> {
    unimplemented!("地基占位：克隆命令")
}
