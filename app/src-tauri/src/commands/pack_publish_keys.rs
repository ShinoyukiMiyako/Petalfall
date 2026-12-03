//! 服主发布密钥的查询、创建与强制备份、从备份恢复及使用备用钥换钥命令。
//!
//! 预注册全部 4 条发布密钥 IPC 命令的签名与 DTO 形状，待对应核心流程接入后补齐调用。
//! 口令参数只经 IPC 传入后端，严禁写入日志、错误 `detail` 或磁盘。

use serde::Serialize;

use crate::commands::pack_signed::SignerDto;
use crate::commands::CommandError;

// ---------------------------------------------------------------- DTO

/// 本机已登记的发布者密钥与发布进度摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublisherDto {
    pub pack_id: String,
    pub signer: SignerDto,
    pub backup_keys: Vec<SignerDto>,
    pub epoch: u64,
    pub serial: u64,
    pub manifest_url: Option<String>,
    pub files_base: Option<String>,
    pub backup_exported: bool,
}

// ---------------------------------------------------------------- 命令

/// 经实例的 `publish.json` 查出对应 `pack_id` 的发布者状态；未发布过时返回 `None`。
#[tauri::command]
pub async fn get_publisher_for_instance(id: String) -> Result<Option<PublisherDto>, CommandError> {
    let _ = id;
    Err(CommandError::internal(
        "自托管签名整合包发布密钥功能尚未接入",
    ))
}

/// 生成主钥与备用钥并先写出、读回核验备份文件，通过后再落本机主钥与状态。
#[tauri::command]
pub async fn create_publisher_key(
    pack_id: String,
    passphrase: String,
    backup_destination: String,
) -> Result<PublisherDto, CommandError> {
    let _ = (pack_id, passphrase, backup_destination);
    Err(CommandError::internal(
        "自托管签名整合包发布密钥创建尚未接入",
    ))
}

/// 从 `.petalfall-keys` 备份文件恢复主钥，并核对当前托管清单的签名者、纪元与序号。
#[tauri::command]
pub async fn import_publisher_backup(
    path: String,
    passphrase: String,
    link: String,
) -> Result<PublisherDto, CommandError> {
    let _ = (path, passphrase, link);
    Err(CommandError::internal(
        "自托管签名整合包发布密钥恢复尚未接入",
    ))
}

/// 使用备份文件中的备用钥执行换钥（纪元加一、序号归零、生成新备用钥并写出新备份）。
#[tauri::command]
pub async fn rotate_publisher_key(
    pack_id: String,
    backup_path: String,
    passphrase: String,
    new_backup_destination: String,
) -> Result<PublisherDto, CommandError> {
    let _ = (pack_id, backup_path, passphrase, new_backup_destination);
    Err(CommandError::internal(
        "自托管签名整合包发布密钥轮换尚未接入",
    ))
}
