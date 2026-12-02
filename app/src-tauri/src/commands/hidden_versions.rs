//! 依赖版本：实例库不列出的依赖版本目录（整合包导入与移动实例落下的原版与加载器版本，以及只给别的版本当基底的
//! 加载器版本）的列表与清理。
//!
//! 列表的每一项带上占用表里此刻在它上面进行的事；清理占 `deleting`，与导入、启动、补全、移动对基底的 inherited
//! 占用互斥，成功后重选原版材质源（被清理的可能正是材质源取用的客户端 jar）。

use petalfall_core::{Disposer, RecycleBin};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::commands::error::code;
use crate::commands::instances::{InstanceActivity, InstanceLocks, LoaderDto};
use crate::commands::CommandError;
use crate::facade::Facade;

/// 实例库不列出的一个依赖版本目录。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HiddenVersionDto {
    pub id: String,
    pub mc_version: Option<String>,
    /// kind 经 `loader_kind_key` 转成前端认的键。
    pub loaders: Vec<LoaderDto>,
    pub broken: bool,
    pub size_bytes: u64,
    pub recorded: bool,
    pub used_by: Vec<String>,
    pub removable: bool,
    /// 此刻在它上面进行的事，取自占用表，含义同实例列表的 activity。
    pub activity: Option<InstanceActivity>,
}

/// 清理一个依赖版本的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeleteHiddenVersionOutcomeDto {
    /// 目录原先是否存在；不存在时只去掉了记录里的名字。
    pub existed: bool,
}

/// 当前游戏目录里实例库不列出的依赖版本，按 id 不分大小写升序。
#[tauri::command]
pub async fn list_hidden_versions(
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<Vec<HiddenVersionDto>, CommandError> {
    list_hidden_versions_with(&facade, &locks).await
}

pub(crate) async fn list_hidden_versions_with(
    facade: &Facade,
    locks: &InstanceLocks,
) -> Result<Vec<HiddenVersionDto>, CommandError> {
    let _ = (facade, locks);
    Err(not_ready("list_hidden_versions"))
}

/// 把一个依赖版本目录移至回收站并从依赖版本记录里去掉；成功后重选原版材质源。
#[tauri::command]
pub async fn delete_hidden_version(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DeleteHiddenVersionOutcomeDto, CommandError> {
    let outcome = delete_hidden_version_with(&facade, &locks, &id, RecycleBin).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn delete_hidden_version_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    disposer: impl Disposer + 'static,
) -> Result<DeleteHiddenVersionOutcomeDto, CommandError> {
    let _ = (facade, locks, id, disposer);
    Err(not_ready("delete_hidden_version"))
}

/// 命令已注册、门面调用还没接上时的明确失败，免得前端拿到一份看似成功的空结果。
fn not_ready(command: &str) -> CommandError {
    CommandError::new(code::INTERNAL, format!("{command} 尚未接上门面"))
}
