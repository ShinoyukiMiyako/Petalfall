//! 服主发布自托管签名整合包的预览与发布长任务命令。
//!
//! 预注册全部 2 条发布工具 IPC 命令的签名与 DTO 形状，待对应核心流程接入后补齐调用。
//! 口令参数只经 IPC 传入后端，严禁写入日志、错误 `detail` 或磁盘。

use std::collections::BTreeMap;

use petalfall_core::pack_signed::{FileSource, SyncPolicy};
use serde::{Deserialize, Serialize};

use crate::commands::pack_publish_keys::PublisherDto;
use crate::commands::pack_signed::{SignedLoaderDto, SignedServerDto};
use crate::commands::CommandError;

// ---------------------------------------------------------------- DTO

/// 发布预览中可纳入的一个顶层目录或根文件及其策略统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishDirDto {
    pub entry: String,
    pub policy: SyncPolicy,
    pub allowed: Vec<SyncPolicy>,
    pub files: u64,
    pub bytes: u64,
    pub included: bool,
}

/// 发布预览中待发布的一个文件条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishFileDto {
    pub path: String,
    pub size: u64,
    pub source: FileSource,
    pub group: Option<String>,
}

/// 发布配置中的可选组定义（同时用于前端传参与回显已保存配置）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishGroupArg {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub default: bool,
}

/// 前端提交及实例持久化保存的发布参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishOptionsArg {
    pub pack_id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<String>,
    pub manifest_url: String,
    pub files_base: Option<String>,
    pub include: Vec<String>,
    pub policies: BTreeMap<String, SyncPolicy>,
    pub groups: Vec<PublishGroupArg>,
    pub file_groups: BTreeMap<String, String>,
    pub servers: Vec<SignedServerDto>,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub valid_days: Option<u32>,
    pub retired: bool,
    pub moved_to: Option<String>,
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
}

/// 打开发布弹窗时的预览数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishPreviewDto {
    pub instance_id: String,
    pub minecraft: String,
    pub loader: Option<SignedLoaderDto>,
    pub entries: Vec<PublishDirDto>,
    pub files: Vec<PublishFileDto>,
    pub saved: Option<PublishOptionsArg>,
    pub publisher: Option<PublisherDto>,
    pub blocked: Option<String>,
}

/// 发布长任务完成后的产物汇总。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishOutcomeDto {
    pub destination: String,
    pub epoch: u64,
    pub serial: u64,
    pub link: String,
    pub new_files: u64,
    pub new_bytes: u64,
    pub platform_files: u64,
    pub owner_files: u64,
}

// ---------------------------------------------------------------- 命令

/// 扫描实例可发布目录与文件、反查 Modrinth 来源并返回上次保存的配置与发布者状态。
#[tauri::command]
pub async fn preview_pack_publish(id: String) -> Result<PublishPreviewDto, CommandError> {
    let _ = id;
    Err(CommandError::internal("自托管签名整合包发布预览尚未接入"))
}

/// 将实例发布为签名整合包产物目录（长任务，归属 `modpack_export` 类别）。
#[tauri::command]
pub async fn publish_pack(
    task_id: String,
    game_dir: String,
    id: String,
    options: PublishOptionsArg,
    passphrase: String,
    destination: String,
) -> Result<PublishOutcomeDto, CommandError> {
    let _ = (task_id, game_dir, id, options, passphrase, destination);
    Err(CommandError::internal("自托管签名整合包发布功能尚未接入"))
}
