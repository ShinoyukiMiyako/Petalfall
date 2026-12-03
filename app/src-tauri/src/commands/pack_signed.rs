//! 自托管签名整合包的订阅、重新订阅、状态读取、模式与可选组切换及取消订阅命令。
//!
//! 预注册全部 8 条订阅侧 IPC 命令的签名与 DTO 形状，待对应核心流程接入后补齐调用。

#![allow(dead_code)]

use petalfall_core::pack_signed::SignedMode;
use serde::{Deserialize, Serialize};

use crate::commands::CommandError;

// ---------------------------------------------------------------- DTO

/// 签名者公钥与展示指纹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignerDto {
    pub key: String,
    pub key_id: String,
    pub fingerprint: String,
}

/// 订阅将会访问的非平台主机承担的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedHostRole {
    Manifest,
    Files,
}

/// 确认页展示的一台非平台主机。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedHostDto {
    pub host: String,
    pub encrypted: bool,
    pub lan: bool,
    pub role: SignedHostRole,
}

/// 签名清单里的一组命名可选文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedGroupDto {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub default: bool,
    pub files: u64,
    pub bytes: u64,
}

/// 签名清单附带的推荐服务器。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedServerDto {
    pub name: String,
    pub address: String,
}

/// 确认页逐一列名的服主自供 jar。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerFileDto {
    pub path: String,
    pub size: u64,
    pub group: Option<String>,
}

/// 签名清单的发布元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedReleaseDto {
    pub epoch: u64,
    pub serial: u64,
    pub version: Option<String>,
    pub published_at: Option<String>,
    pub notes: Option<String>,
    pub valid_until: Option<String>,
    pub expired: bool,
}

/// 签名清单的整合包基本信息（第三方文字，经后端过滤）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedPackInfoDto {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<String>,
}

/// 签名清单声明的加载器信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedLoaderDto {
    pub kind: String,
    pub version: String,
}

/// 经 Modrinth 核对归为平台来源的文件统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlatformFilesDto {
    pub count: u64,
    pub bytes: u64,
}

/// 归为服主自供的文件统计及需要逐一列名的 jar。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerFilesDto {
    pub count: u64,
    pub bytes: u64,
    pub jars: Vec<OwnerFileDto>,
}

/// 签名清单建议的内存与 Java 主版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedRecommendedDto {
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
}

/// 首次订阅前的完整确认页预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedPreviewDto {
    pub digest: String,
    pub manifest_url: String,
    pub signer: SignerDto,
    pub pack: SignedPackInfoDto,
    pub release: SignedReleaseDto,
    pub minecraft: String,
    pub loader: Option<SignedLoaderDto>,
    pub hosts: Vec<SignedHostDto>,
    pub platform_files: PlatformFilesDto,
    pub owner_files: OwnerFilesDto,
    pub platform_checked: bool,
    pub groups: Vec<SignedGroupDto>,
    pub servers: Vec<SignedServerDto>,
    pub recommended: SignedRecommendedDto,
    pub suggested_name: String,
}

/// 用新链接重新订阅前的对比预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedResubscribePreviewDto {
    pub old_signer: SignerDto,
    pub old_manifest_url: String,
    pub next: SignedPreviewDto,
}

/// 整合包卡签名档区域的当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedStateDto {
    Ok,
    UpdateAvailable,
    Paused,
    Expired,
    Retired,
    Moved,
    NeedsNewerLauncher,
    SignatureInvalid,
    UnknownSigner,
    SignerRevoked,
}

/// 已订阅实例的签名档状态摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedStatusDto {
    pub manifest_url: String,
    pub signer: SignerDto,
    pub epoch: u64,
    pub mode: SignedMode,
    pub paused: bool,
    pub applied_serial: Option<u64>,
    pub seen_serial: Option<u64>,
    pub seen_version: Option<String>,
    pub groups: Vec<SignedGroupDto>,
    pub selected_groups: Vec<String>,
    pub state: SignedStateDto,
    pub checked_at: Option<u64>,
}

/// 首次订阅长任务的返回值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubscribeSignedOutcomeDto {
    pub instance_id: String,
}

// ---------------------------------------------------------------- 命令

/// 解析签名订阅链接、拉取验签并返回确认页预览。
#[tauri::command]
pub async fn preview_signed_subscription(link: String) -> Result<SignedPreviewDto, CommandError> {
    let _ = link;
    Err(CommandError::internal("自托管签名整合包订阅功能尚未接入"))
}

/// 确认预览摘要后建新实例并按签名清单完成首次对齐（长任务，归属 `modpack` 类别）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn subscribe_signed(
    task_id: String,
    game_dir: String,
    link: String,
    digest: String,
    name: Option<String>,
    groups: Vec<String>,
    pin_servers: Vec<usize>,
    mode: SignedMode,
) -> Result<SubscribeSignedOutcomeDto, CommandError> {
    let _ = (
        task_id,
        game_dir,
        link,
        digest,
        name,
        groups,
        pin_servers,
        mode,
    );
    Err(CommandError::internal("自托管签名整合包订阅功能尚未接入"))
}

/// 用新链接重新订阅前的预览（并排给出旧签名者与新预览）。
#[tauri::command]
pub async fn preview_signed_resubscribe(
    id: String,
    link: String,
) -> Result<SignedResubscribePreviewDto, CommandError> {
    let _ = (id, link);
    Err(CommandError::internal(
        "自托管签名整合包重新订阅功能尚未接入",
    ))
}

/// 确认摘要后为实例换用新订阅链接与新签名者，保留实例与账本。
#[tauri::command]
pub async fn resubscribe_signed(
    id: String,
    link: String,
    digest: String,
) -> Result<SignedStatusDto, CommandError> {
    let _ = (id, link, digest);
    Err(CommandError::internal(
        "自托管签名整合包重新订阅功能尚未接入",
    ))
}

/// 读取实例的签名档订阅状态；非签名档实例返回 `None`。
#[tauri::command]
pub async fn get_signed_status(id: String) -> Result<Option<SignedStatusDto>, CommandError> {
    let _ = id;
    Err(CommandError::internal("自托管签名整合包状态功能尚未接入"))
}

/// 切换签名档实例的例行更新模式（自动或每次先问）。
#[tauri::command]
pub async fn set_signed_mode(
    id: String,
    mode: SignedMode,
) -> Result<SignedStatusDto, CommandError> {
    let _ = (id, mode);
    Err(CommandError::internal("自托管签名整合包模式设置尚未接入"))
}

/// 更新签名档实例选中的可选组列表。
#[tauri::command]
pub async fn set_signed_groups(
    id: String,
    groups: Vec<String>,
) -> Result<SignedStatusDto, CommandError> {
    let _ = (id, groups);
    Err(CommandError::internal("自托管签名整合包可选组设置尚未接入"))
}

/// 取消实例的签名档订阅；`disable_pack_mods` 为真时停用账本记录的受管 Mod。
#[tauri::command]
pub async fn unsubscribe_signed(id: String, disable_pack_mods: bool) -> Result<(), CommandError> {
    let _ = (id, disable_pack_mods);
    Err(CommandError::internal(
        "自托管签名整合包取消订阅功能尚未接入",
    ))
}
