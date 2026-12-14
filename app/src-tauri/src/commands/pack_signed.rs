//! 自托管签名整合包的订阅、重新订阅、状态读取、模式与可选组切换及取消订阅命令。

use std::num::NonZeroUsize;
use std::sync::Mutex;

use petalfall_base::minisign::SignerKey;
use petalfall_core::data_format::GuardMode;
use petalfall_core::pack_signed::subscribe::{
    merge_pinned_servers, OwnerFileInfo, OwnerFilesSummary, PlatformFilesSummary, SignedGroupInfo,
    SignedHostInfo, SignedHostRole as CoreSignedHostRole, SignedLoaderInfo, SignedPackInfo,
    SignedPreview, SignedRecommendedInfo, SignedReleaseInfo, SignedResubscribePreview,
    SignedServerInfo, SignedState, SignedStatus, SignerInfo, SubscribeSignedOutcome,
    SubscribeSignedRequest,
};
use petalfall_core::pack_signed::{lock_signed_instance, SignedMode};
use petalfall_core::{EventSink, InstanceDirCreated, PackLoaderKind};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::commands::instances::{drop_namesake_pins, ChainGuard, InstanceActivity, InstanceLocks};
use crate::commands::modpack::{discard_failed_import, forget_discarded_import};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::revocation::RevocationState;
use crate::tasks::TaskRegistry;

// ---------------------------------------------------------------- DTO

/// 签名者公钥与展示指纹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignerDto {
    pub key: String,
    pub key_id: String,
    pub fingerprint: String,
}

impl From<SignerInfo> for SignerDto {
    fn from(info: SignerInfo) -> Self {
        Self {
            key: info.key,
            key_id: info.key_id,
            fingerprint: info.fingerprint,
        }
    }
}

/// 订阅将会访问的非平台主机承担的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedHostRole {
    Manifest,
    Files,
}

impl From<CoreSignedHostRole> for SignedHostRole {
    fn from(role: CoreSignedHostRole) -> Self {
        match role {
            CoreSignedHostRole::Manifest => Self::Manifest,
            CoreSignedHostRole::Files => Self::Files,
        }
    }
}

/// 确认页展示的一台非平台主机。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedHostDto {
    pub host: String,
    pub encrypted: bool,
    pub lan: bool,
    pub role: SignedHostRole,
}

impl From<SignedHostInfo> for SignedHostDto {
    fn from(info: SignedHostInfo) -> Self {
        Self {
            host: info.host,
            encrypted: info.encrypted,
            lan: info.lan,
            role: info.role.into(),
        }
    }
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
    /// 组内作者不允许第三方分发的 CurseForge 文件数。
    pub restricted_files: u64,
}

impl From<SignedGroupInfo> for SignedGroupDto {
    fn from(info: SignedGroupInfo) -> Self {
        Self {
            id: info.id,
            name: info.name,
            summary: info.summary,
            default: info.default,
            files: info.files,
            bytes: info.bytes,
            restricted_files: info.restricted_files,
        }
    }
}

/// 签名清单附带的推荐服务器。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedServerDto {
    pub name: String,
    pub address: String,
}

impl From<SignedServerInfo> for SignedServerDto {
    fn from(info: SignedServerInfo) -> Self {
        Self {
            name: info.name,
            address: info.address,
        }
    }
}

/// 确认页逐一列名的服主自供 jar。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerFileDto {
    pub path: String,
    pub size: u64,
    pub group: Option<String>,
}

impl From<OwnerFileInfo> for OwnerFileDto {
    fn from(info: OwnerFileInfo) -> Self {
        Self {
            path: info.path,
            size: info.size,
            group: info.group,
        }
    }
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

impl From<SignedReleaseInfo> for SignedReleaseDto {
    fn from(info: SignedReleaseInfo) -> Self {
        Self {
            epoch: info.epoch,
            serial: info.serial,
            version: info.version,
            published_at: info.published_at,
            notes: info.notes,
            valid_until: info.valid_until,
            expired: info.expired,
        }
    }
}

/// 签名清单的整合包基本信息（第三方文字，经后端过滤）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedPackInfoDto {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<String>,
}

impl From<SignedPackInfo> for SignedPackInfoDto {
    fn from(info: SignedPackInfo) -> Self {
        Self {
            id: info.id,
            name: info.name,
            summary: info.summary,
            homepage: info.homepage,
        }
    }
}

/// 签名清单声明的加载器信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedLoaderDto {
    pub kind: String,
    pub version: String,
}

impl From<SignedLoaderInfo> for SignedLoaderDto {
    fn from(info: SignedLoaderInfo) -> Self {
        let kind = match info.kind {
            PackLoaderKind::Fabric => "fabric",
            PackLoaderKind::Quilt => "quilt",
            PackLoaderKind::Forge => "forge",
            PackLoaderKind::NeoForge => "neoforge",
        };
        Self {
            kind: kind.to_owned(),
            version: info.version,
        }
    }
}

/// 经 Modrinth 或 CurseForge 核对归为平台来源的文件统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlatformFilesDto {
    pub count: u64,
    pub bytes: u64,
}

impl From<PlatformFilesSummary> for PlatformFilesDto {
    fn from(info: PlatformFilesSummary) -> Self {
        Self {
            count: info.count,
            bytes: info.bytes,
        }
    }
}

/// 归为服主自供的文件统计及需要逐一列名的 jar。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerFilesDto {
    pub count: u64,
    pub bytes: u64,
    pub jars: Vec<OwnerFileDto>,
}

impl From<OwnerFilesSummary> for OwnerFilesDto {
    fn from(info: OwnerFilesSummary) -> Self {
        Self {
            count: info.count,
            bytes: info.bytes,
            jars: info.jars.into_iter().map(Into::into).collect(),
        }
    }
}

/// 签名清单建议的内存与 Java 主版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedRecommendedDto {
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
}

impl From<SignedRecommendedInfo> for SignedRecommendedDto {
    fn from(info: SignedRecommendedInfo) -> Self {
        Self {
            memory_mb: info.memory_mb,
            java_major: info.java_major,
        }
    }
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
    /// 不属于任何可选组、作者不允许第三方分发的 CurseForge 文件数。
    pub restricted_files: u64,
    pub groups: Vec<SignedGroupDto>,
    pub servers: Vec<SignedServerDto>,
    pub recommended: SignedRecommendedDto,
    pub suggested_name: String,
}

impl From<SignedPreview> for SignedPreviewDto {
    fn from(preview: SignedPreview) -> Self {
        Self {
            digest: preview.digest,
            manifest_url: preview.manifest_url,
            signer: preview.signer.into(),
            pack: preview.pack.into(),
            release: preview.release.into(),
            minecraft: preview.minecraft,
            loader: preview.loader.map(Into::into),
            hosts: preview.hosts.into_iter().map(Into::into).collect(),
            platform_files: preview.platform_files.into(),
            owner_files: preview.owner_files.into(),
            platform_checked: preview.platform_checked,
            restricted_files: preview.restricted_files,
            groups: preview.groups.into_iter().map(Into::into).collect(),
            servers: preview.servers.into_iter().map(Into::into).collect(),
            recommended: preview.recommended.into(),
            suggested_name: preview.suggested_name,
        }
    }
}

/// 用新链接重新订阅前的对比预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedResubscribePreviewDto {
    pub old_signer: SignerDto,
    pub old_manifest_url: String,
    pub next: SignedPreviewDto,
}

impl From<SignedResubscribePreview> for SignedResubscribePreviewDto {
    fn from(preview: SignedResubscribePreview) -> Self {
        Self {
            old_signer: preview.old_signer.into(),
            old_manifest_url: preview.old_manifest_url,
            next: preview.next.into(),
        }
    }
}

/// 整合包卡签名档区域的当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedStateDto {
    Ok,
    UpdateAvailable,
    GroupsPending,
    Paused,
    Expired,
    Retired,
    Moved,
    SignerRevoked,
}

impl From<SignedState> for SignedStateDto {
    fn from(state: SignedState) -> Self {
        match state {
            SignedState::Ok => Self::Ok,
            SignedState::UpdateAvailable => Self::UpdateAvailable,
            SignedState::GroupsPending => Self::GroupsPending,
            SignedState::Paused => Self::Paused,
            SignedState::Expired => Self::Expired,
            SignedState::Retired => Self::Retired,
            SignedState::Moved => Self::Moved,
            SignedState::SignerRevoked => Self::SignerRevoked,
        }
    }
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
    pub update_notes: Option<String>,
}

impl From<SignedStatus> for SignedStatusDto {
    fn from(status: SignedStatus) -> Self {
        Self {
            manifest_url: status.manifest_url,
            signer: status.signer.into(),
            epoch: status.epoch,
            mode: status.mode,
            paused: status.paused,
            applied_serial: status.applied_serial,
            seen_serial: status.seen_serial,
            seen_version: status.seen_version,
            groups: status.groups.into_iter().map(Into::into).collect(),
            selected_groups: status.selected_groups,
            state: status.state.into(),
            checked_at: status.checked_at,
            update_notes: status.update_notes,
        }
    }
}

/// 首次订阅长任务的返回值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubscribeSignedOutcomeDto {
    pub instance_id: String,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

impl From<SubscribeSignedOutcome> for SubscribeSignedOutcomeDto {
    fn from(outcome: SubscribeSignedOutcome) -> Self {
        Self {
            instance_id: outcome.instance_id,
            missing_assets: NonZeroUsize::new(outcome.missing_assets),
        }
    }
}

// ---------------------------------------------------------------- 命令

/// 解析签名订阅链接、拉取验签并返回确认页预览。
#[tauri::command]
pub async fn preview_signed_subscription(
    link: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<SignedPreviewDto, CommandError> {
    preview_signed_subscription_with(&facade, &revocations, &link).await
}

pub(crate) async fn preview_signed_subscription_with(
    facade: &Facade,
    revocations: &RevocationState,
    link: &str,
) -> Result<SignedPreviewDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let preview = petalfall
        .preview_signed_subscription_with(link, &is_revoked)
        .await?;
    Ok(preview.into())
}

/// 确认预览摘要后建新实例并按签名清单完成首次对齐（长任务，归属 `modpack` 类别）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn subscribe_signed(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    link: String,
    digest: String,
    name: Option<String>,
    groups: Vec<String>,
    pin_servers: Vec<usize>,
    mode: SignedMode,
    facade: State<'_, Facade>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
    revocations: State<'_, RevocationState>,
) -> Result<SubscribeSignedOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let request = SubscribeSignedRequest {
        link,
        digest,
        name,
        groups,
        pin_servers,
        mode,
    };
    let outcome = subscribe_signed_with(
        &facade,
        &tasks,
        &locks,
        &revocations,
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
pub(crate) async fn subscribe_signed_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    revocations: &RevocationState,
    task_id: &str,
    game_dir: &str,
    request: SubscribeSignedRequest,
    events: &EventSink,
) -> Result<SubscribeSignedOutcomeDto, CommandError> {
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone());
    let revocation_list = revocations.current(facade).await;
    let is_revoked = {
        let list = revocation_list.clone();
        move |key: &SignerKey| list.as_deref().is_some_and(|l| l.is_signer_revoked(key))
    };
    let reserved: Mutex<Option<(String, ChainGuard, InstanceDirCreated)>> = Mutex::new(None);

    let result = task
        .run(async {
            petalfall.guard_game_dir(GuardMode::Use).await?;
            let prepared = petalfall
                .prepare_signed_subscription_with(&request, &is_revoked)
                .await?;
            let natural = prepared.natural_versions();
            let guard = locks.in_dir(petalfall.game_dir()).acquire_with_bases(
                prepared.name(),
                InstanceActivity::Installing,
                &natural,
            )?;
            petalfall.ensure_modpack_name_free(prepared.name()).await?;
            *reserved.lock().expect("签名整合包订阅的占用槽锁已中毒") =
                Some((prepared.name().to_owned(), guard, prepared.dir_created()));
            Ok(petalfall
                .execute_signed_subscription(
                    prepared,
                    revocation_list.as_deref(),
                    task_id,
                    Some(events),
                )
                .await?)
        })
        .await;

    match result {
        Ok(outcome) => {
            drop_namesake_pins(facade, petalfall.game_dir(), &outcome.instance_id, task_id).await;
            if !outcome.pinned_servers.is_empty() {
                let servers = outcome.pinned_servers.clone();
                if let Err(err) = facade.update(|p| merge_pinned_servers(p, &servers)).await {
                    tracing::error!(
                        task_id,
                        instance = %outcome.instance_id,
                        error = %petalfall_base::error_with_causes(&err),
                        "签名整合包已订阅，但固定服务器未能写入配置"
                    );
                }
            }
            Ok(outcome.into())
        }
        Err(err) => {
            let import = reserved
                .lock()
                .expect("签名整合包订阅的占用槽锁已中毒")
                .as_ref()
                .map(|(name, _, created)| (name.clone(), created.clone()));
            if let Some((name, created)) = import {
                if discard_failed_import(&petalfall, &name, &created, task_id, &err).await {
                    forget_discarded_import(facade, petalfall.game_dir(), &name, task_id).await;
                }
            }
            Err(err)
        }
    }
}

/// 用新链接重新订阅前的预览（并排给出旧签名者与新预览）。
#[tauri::command]
pub async fn preview_signed_resubscribe(
    id: String,
    link: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<SignedResubscribePreviewDto, CommandError> {
    preview_signed_resubscribe_with(&facade, &revocations, &id, &link).await
}

pub(crate) async fn preview_signed_resubscribe_with(
    facade: &Facade,
    revocations: &RevocationState,
    id: &str,
    link: &str,
) -> Result<SignedResubscribePreviewDto, CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let preview = petalfall
        .preview_signed_resubscribe_with(id, link, &is_revoked)
        .await?;
    Ok(preview.into())
}

/// 确认摘要后为实例换用新订阅链接与新签名者，保留实例与账本。
#[tauri::command]
pub async fn resubscribe_signed(
    id: String,
    link: String,
    digest: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    revocations: State<'_, RevocationState>,
) -> Result<SignedStatusDto, CommandError> {
    resubscribe_signed_with(&facade, &locks, &revocations, &id, &link, &digest).await
}

pub(crate) async fn resubscribe_signed_with(
    facade: &Facade,
    locks: &InstanceLocks,
    revocations: &RevocationState,
    id: &str,
    link: &str,
    digest: &str,
) -> Result<SignedStatusDto, CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let version_dir = petalfall.instance_dir(id)?;
    let _write_lock = lock_signed_instance(&version_dir).await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let status = petalfall
        .resubscribe_signed_with(id, link, digest, &is_revoked)
        .await?;
    Ok(status.into())
}

/// 读取实例的签名档订阅状态；非签名档实例返回 `None`。
#[tauri::command]
pub async fn get_signed_status(
    id: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<Option<SignedStatusDto>, CommandError> {
    get_signed_status_with(&facade, &revocations, &id).await
}

pub(crate) async fn get_signed_status_with(
    facade: &Facade,
    revocations: &RevocationState,
    id: &str,
) -> Result<Option<SignedStatusDto>, CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let status = petalfall.get_signed_status_with(id, &is_revoked).await?;
    Ok(status.map(Into::into))
}

/// 切换签名档实例的例行更新模式（自动或每次先问）；切到自动更新同时解除暂停，
/// 切到每次先问时暂停保留。
#[tauri::command]
pub async fn set_signed_mode(
    id: String,
    mode: SignedMode,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    revocations: State<'_, RevocationState>,
) -> Result<SignedStatusDto, CommandError> {
    set_signed_mode_with(&facade, &locks, &revocations, &id, mode).await
}

pub(crate) async fn set_signed_mode_with(
    facade: &Facade,
    locks: &InstanceLocks,
    revocations: &RevocationState,
    id: &str,
    mode: SignedMode,
) -> Result<SignedStatusDto, CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let version_dir = petalfall.instance_dir(id)?;
    let _write_lock = lock_signed_instance(&version_dir).await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let status = petalfall
        .set_signed_mode_with(id, mode, &is_revoked)
        .await?;
    Ok(status.into())
}

/// 解除回到上一版留下的暂停，更新模式不变。
#[tauri::command]
pub async fn resume_signed_updates(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    revocations: State<'_, RevocationState>,
) -> Result<SignedStatusDto, CommandError> {
    resume_signed_updates_with(&facade, &locks, &revocations, &id).await
}

pub(crate) async fn resume_signed_updates_with(
    facade: &Facade,
    locks: &InstanceLocks,
    revocations: &RevocationState,
    id: &str,
) -> Result<SignedStatusDto, CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let version_dir = petalfall.instance_dir(id)?;
    let _write_lock = lock_signed_instance(&version_dir).await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let status = petalfall
        .resume_signed_updates_with(id, &is_revoked)
        .await?;
    Ok(status.into())
}

/// 更新签名档实例选中的可选组列表。
#[tauri::command]
pub async fn set_signed_groups(
    id: String,
    groups: Vec<String>,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    revocations: State<'_, RevocationState>,
) -> Result<SignedStatusDto, CommandError> {
    set_signed_groups_with(&facade, &locks, &revocations, &id, &groups).await
}

pub(crate) async fn set_signed_groups_with(
    facade: &Facade,
    locks: &InstanceLocks,
    revocations: &RevocationState,
    id: &str,
    groups: &[String],
) -> Result<SignedStatusDto, CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let version_dir = petalfall.instance_dir(id)?;
    let _write_lock = lock_signed_instance(&version_dir).await;
    let is_revoked = signer_revocation_check(facade, revocations).await;
    let status = petalfall
        .set_signed_groups_with(id, groups, &is_revoked)
        .await?;
    Ok(status.into())
}

/// 取消实例的签名档订阅；`disable_pack_mods` 为真时停用账本记录的受管 Mod。
#[tauri::command]
pub async fn unsubscribe_signed(
    id: String,
    disable_pack_mods: bool,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    unsubscribe_signed_with(&facade, &locks, &id, disable_pack_mods).await
}

pub(crate) async fn unsubscribe_signed_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    disable_pack_mods: bool,
) -> Result<(), CommandError> {
    let id = non_blank("id", id)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let version_dir = petalfall.instance_dir(id)?;
    let _write_lock = lock_signed_instance(&version_dir).await;
    petalfall.unsubscribe_signed(id, disable_pack_mods).await?;
    Ok(())
}

fn non_blank<'a>(field: &str, value: &'a str) -> Result<&'a str, CommandError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(CommandError::invalid_argument(format!("{field} 不能为空")))
    } else {
        Ok(trimmed)
    }
}

/// 构造签名公钥吊销判定闭包，按当前已验签吊销列表中的 `signer_key` 条目实时判定。
async fn signer_revocation_check(
    facade: &Facade,
    revocations: &RevocationState,
) -> impl Fn(&SignerKey) -> bool + Send + Sync {
    let list = revocations.current(facade).await;
    move |key: &SignerKey| list.as_deref().is_some_and(|l| l.is_signer_revoked(key))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use petalfall_base::minisign::{generate_key, sign_detached};
    use petalfall_core::pack_signed::link::subscription_link;
    use petalfall_core::pack_signed::subscribe::preview_digest;
    use petalfall_core::pack_signed::{SignedBinding, BINDING_FILE, BINDING_SCHEMA};
    use petalfall_core::{Petalfall, PetalfallConfig};
    use serde_json::json;
    use tokio::sync::mpsc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::commands::error::code;

    fn test_facade(root: &Path) -> Facade {
        let data_dir = root.join("data");
        let game_dir = root.join("game");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();
        let config = PetalfallConfig {
            game_directory: Some(game_dir),
            ..PetalfallConfig::default()
        };
        let config_path = data_dir.join("config.json");
        let petalfall = Petalfall::open(config, data_dir, config_path).unwrap();
        Facade::new(petalfall)
    }

    fn write_instance(root: &Path, id: &str) -> std::path::PathBuf {
        let dir = root.join("game/versions").join(id);
        std::fs::create_dir_all(dir.join(".petalfall")).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::to_vec(&json!({
                "id": id,
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "libraries": []
            }))
            .unwrap(),
        )
        .unwrap();
        dir
    }

    fn write_signed_binding(dir: &Path, manifest_url: &str, signer: &str) {
        let binding = SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: manifest_url.to_owned(),
            signer: signer.to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec!["shaders".into()],
            known_groups: vec!["shaders".into()],
            confirmed_hosts: vec![],
            allow_lan: true,
            paused: false,
            applied: None,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 100,
            checked_at_ms: None,
        };
        std::fs::write(
            dir.join(".petalfall").join(BINDING_FILE),
            serde_json::to_vec_pretty(&binding).unwrap(),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn preview_and_resubscribe_commands_validate_links_and_locks() {
        let server = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "落樱服" },
            "release": { "epoch": 1, "serial": 3, "version": "1.0.3" },
            "game": { "minecraft": "1.21.1" },
            "groups": [{ "id": "shaders", "name": "光影", "default": true }],
            "files": []
        });
        let bytes = serde_json::to_vec_pretty(&payload).unwrap();
        let comment = "format:petalfall-sync\tpack:lotus\tepoch:1\tserial:3";
        let sig = sign_detached(&key.secret, "pass", &bytes, comment).unwrap();

        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let locks = InstanceLocks::default();
        let revocations = RevocationState::default();
        let url = tauri::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let link = subscription_link(&url, &key.public);

        // 1. 无效链接报 signed_link_invalid。
        let bad = preview_signed_subscription_with(&facade, &revocations, "https://example.org/a")
            .await
            .unwrap_err();
        assert_eq!(bad.code, code::SIGNED_LINK_INVALID);

        // 2. 合法链接返回预览（名称中的产品名冒充字样应经后端逐字遮罩）。
        let preview = preview_signed_subscription_with(&facade, &revocations, &link)
            .await
            .unwrap();
        assert_eq!(preview.pack.name, "＊＊服");
        assert_eq!(
            preview.digest,
            preview_digest(&url, true, &bytes, &key.public)
        );

        // 3. 实例未订阅时 get_signed_status 返回 None。
        let version_dir = write_instance(dir.path(), "测试服");
        assert!(get_signed_status_with(&facade, &revocations, "测试服")
            .await
            .unwrap()
            .is_none());

        // 4. 写入绑定后测试状态、切换模式、切换可选组、重订阅、实例占用与取消订阅。
        let old_key = generate_key("old").unwrap();
        write_signed_binding(
            &version_dir,
            "https://old.example/manifest.json",
            old_key.public.as_base64(),
        );

        let status = get_signed_status_with(&facade, &revocations, "测试服")
            .await
            .unwrap()
            .expect("应返回签名状态");
        assert_eq!(status.mode, SignedMode::Auto);

        let updated =
            set_signed_mode_with(&facade, &locks, &revocations, "测试服", SignedMode::Ask)
                .await
                .unwrap();
        assert_eq!(updated.mode, SignedMode::Ask);

        // 实例被删除锁定占住时，set_signed_mode 报 instance_busy。
        let _busy = locks
            .in_dir(facade.snapshot().await.game_dir())
            .acquire("测试服", InstanceActivity::Deleting)
            .unwrap();
        let busy_err =
            set_signed_mode_with(&facade, &locks, &revocations, "测试服", SignedMode::Auto)
                .await
                .unwrap_err();
        assert_eq!(busy_err.code, code::INSTANCE_BUSY);
        let busy_err = resume_signed_updates_with(&facade, &locks, &revocations, "测试服")
            .await
            .unwrap_err();
        assert_eq!(busy_err.code, code::INSTANCE_BUSY);
        drop(_busy);

        // 恢复更新不改模式，仍是先问。
        let resumed = resume_signed_updates_with(&facade, &locks, &revocations, "测试服")
            .await
            .unwrap();
        assert_eq!(resumed.mode, SignedMode::Ask);
        assert!(!resumed.paused);

        let resub_preview = preview_signed_resubscribe_with(&facade, &revocations, "测试服", &link)
            .await
            .unwrap();
        assert_eq!(resub_preview.old_signer.key, old_key.public.as_base64());
        assert_eq!(resub_preview.next.signer.key, key.public.as_base64());

        let resubbed = resubscribe_signed_with(
            &facade,
            &locks,
            &revocations,
            "测试服",
            &link,
            &resub_preview.next.digest,
        )
        .await
        .unwrap();
        assert_eq!(resubbed.signer.key, key.public.as_base64());
        assert_eq!(resubbed.seen_serial, Some(3));

        let grouped = set_signed_groups_with(
            &facade,
            &locks,
            &revocations,
            "测试服",
            &["shaders".to_owned()],
        )
        .await
        .unwrap();
        assert_eq!(grouped.selected_groups, vec!["shaders".to_owned()]);

        unsubscribe_signed_with(&facade, &locks, "测试服", false)
            .await
            .unwrap();
        assert!(get_signed_status_with(&facade, &revocations, "测试服")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn subscribe_signed_rejects_wrong_game_dir_and_stale_digest() {
        let server = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "落樱服" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "files": []
        });
        let bytes = serde_json::to_vec_pretty(&payload).unwrap();
        let comment = "format:petalfall-sync\tpack:lotus\tepoch:1\tserial:1";
        let sig = sign_detached(&key.secret, "pass", &bytes, comment).unwrap();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let revocations = RevocationState::default();
        let (tx, _rx) = mpsc::unbounded_channel();
        let url = tauri::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let link = subscription_link(&url, &key.public);

        // 游戏目录不一致报 game_dir_changed。
        let err = subscribe_signed_with(
            &facade,
            &tasks,
            &locks,
            &revocations,
            "task-dir",
            "Z:/other-game-dir",
            SubscribeSignedRequest {
                link: link.clone(),
                digest: "deadbeef".into(),
                name: None,
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::GAME_DIR_CHANGED);

        // 摘要不符报 signed_preview_stale。
        let current_dir = facade.snapshot().await.game_dir().display().to_string();
        let err = subscribe_signed_with(
            &facade,
            &tasks,
            &locks,
            &revocations,
            "task-stale",
            &current_dir,
            SubscribeSignedRequest {
                link,
                digest: "deadbeef".into(),
                name: None,
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::SIGNED_PREVIEW_STALE);
    }

    #[tokio::test]
    async fn preview_counts_restricted_files_and_subscribe_requires_the_setting() {
        let server = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "受限服" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "groups": [{ "id": "shaders", "name": "光影", "default": true }],
            "files": [
                {
                    "path": "mods/core.jar",
                    "sha256": "a".repeat(64),
                    "size": 300,
                    "downloads": [format!("{}/files/core.jar", server.uri())],
                    "curseforge": { "project": 50000, "file": 5000001, "restricted": true }
                },
                {
                    "path": "shaderpacks/sky.zip",
                    "sha256": "b".repeat(64),
                    "size": 400,
                    "group": "shaders",
                    "downloads": [format!("{}/files/sky.zip", server.uri())],
                    "curseforge": { "project": 50000, "file": 5000002, "restricted": true }
                }
            ]
        });
        let bytes = serde_json::to_vec_pretty(&payload).unwrap();
        let comment = "format:petalfall-sync\tpack:lotus\tepoch:1\tserial:1";
        let sig = sign_detached(&key.secret, "pass", &bytes, comment).unwrap();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let revocations = RevocationState::default();
        let (tx, _rx) = mpsc::unbounded_channel();
        let url = tauri::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let link = subscription_link(&url, &key.public);

        let preview = preview_signed_subscription_with(&facade, &revocations, &link)
            .await
            .unwrap();
        let wire = serde_json::to_value(&preview).unwrap();
        assert_eq!(wire["restricted_files"], 1);
        assert_eq!(wire["groups"][0]["id"], "shaders");
        assert_eq!(wire["groups"][0]["restricted_files"], 1);

        // 设置缺省关着：选了光影组，不属于任何组的与组里的各一个，共 2 个；不建实例目录。
        let current_dir = facade.snapshot().await.game_dir().display().to_string();
        let err = subscribe_signed_with(
            &facade,
            &tasks,
            &locks,
            &revocations,
            "task-restricted",
            &current_dir,
            SubscribeSignedRequest {
                link,
                digest: preview.digest,
                name: Some("受限服".into()),
                groups: vec!["shaders".into()],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::SIGNED_RESTRICTED_FILES_DISABLED);
        assert_eq!(err.detail.expect("应携带 detail")["count"], 2);
        assert!(!dir.path().join("game/versions/受限服").exists());
    }

    #[tokio::test]
    async fn concurrent_resubscribe_and_unsubscribe_never_resurrect_and_mode_groups_never_clobber()
    {
        use std::time::Duration;

        let server = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "星穹服" },
            "release": { "epoch": 1, "serial": 4, "version": "1.0.4" },
            "game": { "minecraft": "1.21.1" },
            "groups": [{ "id": "shaders", "name": "光影", "default": false }],
            "files": []
        });
        let bytes = serde_json::to_vec_pretty(&payload).unwrap();
        let comment = "format:petalfall-sync\tpack:lotus\tepoch:1\tserial:4";
        let sig = sign_detached(&key.secret, "pass", &bytes, comment).unwrap();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(bytes.clone())
                    .set_delay(Duration::from_millis(80)),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let locks = InstanceLocks::default();
        let revocations = RevocationState::default();
        let version_dir = write_instance(dir.path(), "并发服");
        let old_key = generate_key("old").unwrap();
        write_signed_binding(
            &version_dir,
            "https://old.example/manifest.json",
            old_key.public.as_base64(),
        );

        // 1. 并发切换模式与切换可选组，两项修改均必须保留（互不覆盖）。
        let wanted_groups = vec!["shaders".to_owned()];
        let (mode_res, groups_res) = tokio::join!(
            set_signed_mode_with(&facade, &locks, &revocations, "并发服", SignedMode::Ask),
            set_signed_groups_with(&facade, &locks, &revocations, "并发服", &wanted_groups),
        );
        mode_res.unwrap();
        groups_res.unwrap();
        let after_both = get_signed_status_with(&facade, &revocations, "并发服")
            .await
            .unwrap()
            .expect("绑定应存在");
        assert_eq!(after_both.mode, SignedMode::Ask);
        assert_eq!(after_both.selected_groups, vec!["shaders".to_owned()]);

        // 2. 并发重新订阅（慢响应）与取消订阅：无论先后，最终绝不允许把已退订实例复活。
        let url = tauri::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let link = subscription_link(&url, &key.public);
        let digest = preview_digest(&url, true, &bytes, &key.public);

        let (resub_res, unsub_res) = tokio::join!(
            resubscribe_signed_with(&facade, &locks, &revocations, "并发服", &link, &digest),
            unsubscribe_signed_with(&facade, &locks, "并发服", false),
        );
        unsub_res.unwrap();
        if let Err(err) = resub_res {
            assert_eq!(err.code, code::SIGNED_NOT_SUBSCRIBED);
        }
        assert!(
            get_signed_status_with(&facade, &revocations, "并发服")
                .await
                .unwrap()
                .is_none(),
            "并发退订与重订阅结束后实例必须处于未订阅态，绝不能被复活"
        );
    }

    #[tokio::test]
    async fn signer_revocation_blocks_preview_subscribe_and_resubscribe_end_to_end() {
        use petalfall_core::RevocationList;

        let server = MockServer::start().await;
        let revoked_key = generate_key("pass").unwrap();
        let other_key = generate_key("other").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "revoked-pack", "name": "被吊销的服" },
            "release": { "epoch": 1, "serial": 2, "version": "1.0.2" },
            "game": { "minecraft": "1.21.1" },
            "files": []
        });
        let bytes = serde_json::to_vec_pretty(&payload).unwrap();
        let comment = "format:petalfall-sync\tpack:revoked-pack\tepoch:1\tserial:2";
        let sig = sign_detached(&revoked_key.secret, "pass", &bytes, comment).unwrap();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let tasks = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let revocations = RevocationState::with_list(
            RevocationList {
                serial: 1,
                issued_at: "2026-01-01T00:00:00Z".into(),
                projects: vec![],
                versions: vec![],
                hashes: vec![],
                signer_keys: vec![revoked_key.public.clone()],
                switches: vec![],
            },
            Some(1_000),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        let url = tauri::Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let link = subscription_link(&url, &revoked_key.public);
        let digest = preview_digest(&url, true, &bytes, &revoked_key.public);

        // 1. 预览首次订阅被吊销签名者拦截。
        let preview_err = preview_signed_subscription_with(&facade, &revocations, &link)
            .await
            .unwrap_err();
        assert_eq!(preview_err.code, code::SIGNED_SIGNER_REVOKED);

        // 2. 执行首次订阅被吊销签名者拦截。
        let current_dir = facade.snapshot().await.game_dir().display().to_string();
        let sub_err = subscribe_signed_with(
            &facade,
            &tasks,
            &locks,
            &revocations,
            "task-revoked-sub",
            &current_dir,
            SubscribeSignedRequest {
                link: link.clone(),
                digest: digest.clone(),
                name: Some("被吊销新实例".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(sub_err.code, code::SIGNED_SIGNER_REVOKED);
        assert!(!dir.path().join("game/versions/被吊销新实例").exists());

        // 3. 预览与执行重新订阅均被吊销签名者拦截。
        let version_dir = write_instance(dir.path(), "旧订阅实例");
        write_signed_binding(
            &version_dir,
            "https://old.example/manifest.json",
            other_key.public.as_base64(),
        );
        let resub_preview_err =
            preview_signed_resubscribe_with(&facade, &revocations, "旧订阅实例", &link)
                .await
                .unwrap_err();
        assert_eq!(resub_preview_err.code, code::SIGNED_SIGNER_REVOKED);

        let resub_err =
            resubscribe_signed_with(&facade, &locks, &revocations, "旧订阅实例", &link, &digest)
                .await
                .unwrap_err();
        assert_eq!(resub_err.code, code::SIGNED_SIGNER_REVOKED);

        // 4. 已绑定被吊销公钥的实例查询状态返回 SignerRevoked。
        let revoked_dir = write_instance(dir.path(), "已绑定吊销实例");
        write_signed_binding(&revoked_dir, url.as_str(), revoked_key.public.as_base64());
        let status = get_signed_status_with(&facade, &revocations, "已绑定吊销实例")
            .await
            .unwrap()
            .expect("应返回签名状态");
        assert_eq!(status.state, SignedStateDto::SignerRevoked);
    }
}
