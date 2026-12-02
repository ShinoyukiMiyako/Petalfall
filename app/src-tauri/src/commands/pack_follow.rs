//! 平台整合包链接解析、版本链接生成、自动跟随确认与转成普通实例命令。

use petalfall_core::{AutoFollowPreview, CoreError, DetachOutcome, PackLinkPreview, VersionLink};
use tauri::State;

use crate::commands::instances::InstanceLocks;
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::revocation::RevocationState;

/// 解析平台整合包链接（工程页或版本页）并拉取预览事实。
#[tauri::command]
pub async fn resolve_pack_link(
    url: String,
    facade: State<'_, Facade>,
) -> Result<PackLinkPreview, CommandError> {
    let _ = (url, &*facade);
    Err(CoreError::PlatformUnsupported.into())
}

/// 生成实例当前版本的平台链接（有包哈希记录时附带校验片段）。
#[tauri::command]
pub async fn pack_version_link(
    id: String,
    facade: State<'_, Facade>,
) -> Result<VersionLink, CommandError> {
    let _ = (id, &*facade);
    Err(CoreError::PlatformUnsupported.into())
}

/// 生成首次开启「自动」跟随前展示的确认预览与摘要。
#[tauri::command]
pub async fn auto_follow_preview(
    id: String,
    facade: State<'_, Facade>,
) -> Result<AutoFollowPreview, CommandError> {
    let _ = (id, &*facade);
    Err(CoreError::PlatformUnsupported.into())
}

/// 校验预览摘要后开启实例的「自动」跟随，并写入归属快照与延迟设置。
#[tauri::command]
pub async fn enable_auto_follow(
    id: String,
    digest: String,
    delay_24h: bool,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<(), CommandError> {
    let _ = (id, digest, delay_24h, &*facade, &*revocations);
    Err(CoreError::PlatformUnsupported.into())
}

/// 开关「新版本发布满 24 小时再自动应用」。
#[tauri::command]
pub async fn set_auto_follow_delay(
    id: String,
    delay_24h: bool,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    let _ = (id, delay_24h, &*facade);
    Err(CoreError::PlatformUnsupported.into())
}

/// 停用整合包受管 Mod 并移出整合包元数据，将实例转为普通实例。
#[tauri::command]
pub async fn detach_modpack(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DetachOutcome, CommandError> {
    let _ = (id, &*facade, &*locks);
    Err(CoreError::PlatformUnsupported.into())
}
