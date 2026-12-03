//! 自托管签名整合包的订阅生命周期：预览、首次订阅建实例、重新订阅、读取状态、模式与可选组切换及取消订阅。
//!
//! 规则：
//! - 预览与确认阶段均以「清单原始字节 + 32 字节公钥」的 SHA-256 摘要防 TOCTOU，摘要不符报
//!   [`SignedSyncError::PreviewStale`]。
//! - 首次订阅建实例沿用整合包导入骨架（`guard_game_dir`、占名查重、`IncompleteKind::Modpack` 未完成标记、
//!   失败清理），强制写 `IsolationOverride::Enabled`，写 `pack-sync-signed.json`（`applied: None`）与 `seen`，
//!   不写 `modpack.json`；勾选的固定服务器合并进配置且不重复添加。
//! - 重新订阅只更换绑定地址、签名者、纪元、背书与已确认主机及 `seen`，不改动实例文件与归属账本。
//! - 取消订阅删除签名绑定、`pack-sync-signed/` 与归属账本；`disable_pack_mods` 为真时先将账本中启用的受管
//!   Mod 改为停用名（`.disabled`），其余文件保留。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use petalfall_base::minisign::SignerKey;
use petalfall_base::net_guard::is_lan_ip;
use petalfall_instance::{
    ILLEGAL_NAME_CHARS, IsolationOverride, MAX_NAME_UNITS, MarkerStore, NameViolation,
    VERSIONS_DIR, VersionSettings, VersionSettingsStore, check_name_format,
};
use petalfall_modpack::PackLoaderKind;
use petalfall_modpack::sync_manifest::{
    SIGNED_PLATFORM_HOSTS, SignedManifest, SyncManifest, open_signed_manifest,
};
use reqwest::Url;
use sha2::{Digest as _, Sha256};

use super::classify::{FileSource, check_signed_manifest, host_policy_for};
use super::link::{SubscriptionLink, parse_subscription_link};
use super::{
    BINDING_SCHEMA, SignedBinding, SignedMode, SignedSyncError, read_binding, read_seen,
    remove_signed_state, write_binding, write_seen,
};
use crate::config::PinnedServer;
use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;
use crate::instance_install::PhaseAnnouncer;
use crate::modpack::{
    InstanceDirCreated, base_install_phases, create_instance_dir, name_error, natural_versions_of,
    remove_instance_dir, validate_instance_name, write_marker,
};
use crate::pack_landing::fold_case;
use crate::pack_sync::policy::{is_mod_path, strip_disabled};
use crate::pack_sync::store::{
    SYNC_JOURNAL_FILE, SYNC_STATE_FILE, SyncState, load_state, meta_dir,
};
use crate::servers::parse_server_address;

/// 预览阶段对域名做本地局域网地址探测的时限（仅用于确认页局域网标记，超时按非局域网处理）。
const LAN_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// 清单名无法直接用作 Windows 文件夹名时的兜底实例名。
const FALLBACK_INSTANCE_NAME: &str = "整合包";
/// 预览期下载清单与签名的临时缓存目录名（位于 `<数据目录>/cache/` 下）。
const PREVIEW_CACHE_DIR: &str = "signed-preview";

/// 签名者公钥与展示指纹。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignerInfo {
    pub key: String,
    pub key_id: String,
    pub fingerprint: String,
}

impl SignerInfo {
    pub fn from_key(key: &SignerKey) -> Self {
        Self {
            key: key.as_base64().to_owned(),
            key_id: key.key_id_hex(),
            fingerprint: key.fingerprint(),
        }
    }
}

/// 确认页非平台主机承担的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedHostRole {
    Manifest,
    Files,
}

/// 确认页展示的一台非平台主机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedHostInfo {
    pub host: String,
    pub encrypted: bool,
    pub lan: bool,
    pub role: SignedHostRole,
}

/// 签名清单里的一组命名可选文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedGroupInfo {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub default: bool,
    pub files: u64,
    pub bytes: u64,
}

/// 签名清单附带的推荐服务器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedServerInfo {
    pub name: String,
    pub address: String,
}

/// 确认页逐一列名的服主自供 jar。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerFileInfo {
    pub path: String,
    pub size: u64,
    pub group: Option<String>,
}

/// 签名清单的发布元信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedReleaseInfo {
    pub epoch: u64,
    pub serial: u64,
    pub version: Option<String>,
    pub published_at: Option<String>,
    pub notes: Option<String>,
    pub valid_until: Option<String>,
    pub expired: bool,
}

/// 签名清单的整合包基本信息（经第三方文字控制字符过滤）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedPackInfo {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<String>,
}

/// 签名清单声明的加载器信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedLoaderInfo {
    pub kind: PackLoaderKind,
    pub version: String,
}

/// 经 Modrinth 核对归为平台来源的文件统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformFilesSummary {
    pub count: u64,
    pub bytes: u64,
}

/// 归为服主自供的文件统计及需要逐一列名的 jar。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerFilesSummary {
    pub count: u64,
    pub bytes: u64,
    pub jars: Vec<OwnerFileInfo>,
}

/// 签名清单建议的内存与 Java 主版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRecommendedInfo {
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
}

/// 首次订阅前的完整确认页预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedPreview {
    pub digest: String,
    pub manifest_url: String,
    pub signer: SignerInfo,
    pub pack: SignedPackInfo,
    pub release: SignedReleaseInfo,
    pub minecraft: String,
    pub loader: Option<SignedLoaderInfo>,
    pub hosts: Vec<SignedHostInfo>,
    pub platform_files: PlatformFilesSummary,
    pub owner_files: OwnerFilesSummary,
    pub platform_checked: bool,
    pub groups: Vec<SignedGroupInfo>,
    pub servers: Vec<SignedServerInfo>,
    pub recommended: SignedRecommendedInfo,
    pub suggested_name: String,
}

/// 用新链接重新订阅前的对比预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedResubscribePreview {
    pub old_signer: SignerInfo,
    pub old_manifest_url: String,
    pub next: SignedPreview,
}

/// 整合包卡签名档区域的当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedState {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedStatus {
    pub manifest_url: String,
    pub signer: SignerInfo,
    pub epoch: u64,
    pub mode: SignedMode,
    pub paused: bool,
    pub applied_serial: Option<u64>,
    pub seen_serial: Option<u64>,
    pub seen_version: Option<String>,
    pub groups: Vec<SignedGroupInfo>,
    pub selected_groups: Vec<String>,
    pub state: SignedState,
    pub checked_at: Option<u64>,
}

/// 发起首次订阅的请求参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribeSignedRequest {
    pub link: String,
    pub digest: String,
    pub name: Option<String>,
    pub groups: Vec<String>,
    pub pin_servers: Vec<usize>,
    pub mode: SignedMode,
}

/// 订阅准备工作结果（供外壳在建实例目录前按实例名与自然版本目录占锁）。
pub struct PreparedSignedSubscription {
    name: String,
    link: SubscriptionLink,
    signed: SignedManifest,
    allow_lan: bool,
    confirmed_hosts: Vec<String>,
    groups: Vec<String>,
    pinned_servers: Vec<PinnedServer>,
    mode: SignedMode,
    dir_created: InstanceDirCreated,
}

impl PreparedSignedSubscription {
    /// 校验通过的新实例名。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 首次订阅要安装的原版与加载器自然版本目录名。
    pub fn natural_versions(&self) -> Vec<String> {
        natural_versions_of(
            &self.signed.manifest.game.minecraft,
            self.signed.manifest.game.loader.as_ref(),
        )
    }

    /// 实例目录是否由本次订阅创建的记号，供失败或取消时安全清理。
    pub fn dir_created(&self) -> InstanceDirCreated {
        self.dir_created.clone()
    }
}

/// 首次订阅成功后的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribeSignedOutcome {
    pub instance_id: String,
    pub version_dir: PathBuf,
    /// 本次确认页勾选的、已绑定到新实例的推荐服务器列表。
    pub pinned_servers: Vec<PinnedServer>,
}

/// 计算确认页与提交校验共用的清单摘要：`SHA-256(manifest_bytes || signer_public_key_32B)`。
pub fn preview_digest(manifest_bytes: &[u8], signer: &SignerKey) -> String {
    let mut hasher = Sha256::new();
    hasher.update(manifest_bytes);
    hasher.update(signer.public_key_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// 将选中的推荐服务器合并进门面配置，按规范化地址（主机不分大小写 + 端口）去重，已有条目原样保留。
pub fn merge_pinned_servers(petalfall: &mut Petalfall, servers: &[PinnedServer]) -> Result<bool> {
    if servers.is_empty() {
        return Ok(false);
    }
    let mut merged = petalfall.pinned_servers().to_vec();
    let mut seen: HashSet<String> = HashSet::with_capacity(merged.len());
    for existing in &merged {
        if let Ok(parsed) = parse_server_address(&existing.address) {
            seen.insert(canonical_server_key(&parsed.host, parsed.port));
        }
    }
    let mut changed = false;
    for server in servers {
        let parsed = parse_server_address(&server.address)?;
        let key = canonical_server_key(&parsed.host, parsed.port);
        if seen.insert(key) {
            merged.push(server.clone());
            changed = true;
        }
    }
    if changed {
        petalfall.set_pinned_servers(merged)?;
    }
    Ok(changed)
}

impl Petalfall {
    /// 解析签名订阅链接、拉取验签、核对吊销与 Modrinth 文件来源并返回确认页预览。
    pub async fn preview_signed_subscription_with(
        &self,
        link: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedPreview> {
        let (parsed, signed, allow_lan) = self.fetch_and_verify_link(link, is_revoked).await?;
        let suggested_name = suggest_instance_name(
            &sanitize_single_line(&signed.manifest.pack.name),
            &signed.manifest.pack.id,
        );
        check_signed_manifest(&signed.manifest, &suggested_name)?;
        let classified = self.classify_signed_files(&signed.manifest).await?;
        let hosts = collect_preview_hosts(&parsed.manifest_url, &signed.manifest, allow_lan).await;
        Ok(build_preview(
            &parsed,
            &signed,
            hosts,
            &classified.sources,
            classified.platform_checked,
            suggested_name,
            Utc::now(),
        ))
    }

    /// 首次订阅第一步：重取重验、比对确认摘要、校验实例名与基座占用、整理可选组与固定服务器。
    pub async fn prepare_signed_subscription_with(
        &self,
        request: &SubscribeSignedRequest,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<PreparedSignedSubscription> {
        let (parsed, signed, allow_lan) = self
            .fetch_and_verify_link(&request.link, is_revoked)
            .await?;
        let actual_digest = preview_digest(&signed.bytes, &parsed.signer);
        if !actual_digest.eq_ignore_ascii_case(request.digest.trim()) {
            return Err(SignedSyncError::PreviewStale.into());
        }

        let manifest = &signed.manifest;
        let requested_name = match request.name.as_deref() {
            Some(raw) => raw.to_owned(),
            None => suggest_instance_name(
                &sanitize_single_line(&manifest.pack.name),
                &manifest.pack.id,
            ),
        };
        let name = validate_instance_name(&requested_name)
            .map_err(|rule| name_error(&requested_name, rule))?;
        if name.eq_ignore_ascii_case(&manifest.game.minecraft) {
            return Err(name_error(&name, NameViolation::Duplicate));
        }
        self.ensure_modpack_name_free(&name).await?;
        check_signed_manifest(manifest, &name)?;
        self.ensure_natural_versions_usable(
            &manifest.game.minecraft,
            manifest.game.loader.as_ref(),
        )
        .await?;

        let groups = validate_selected_groups(manifest, &request.groups)?;
        let pinned_servers = select_pinned_servers(manifest, &request.pin_servers, &name)?;
        let confirmed_hosts = collect_confirmed_hosts(&parsed.manifest_url, manifest);

        Ok(PreparedSignedSubscription {
            name,
            link: parsed,
            signed,
            allow_lan,
            confirmed_hosts,
            groups,
            pinned_servers,
            mode: request.mode,
            dir_created: InstanceDirCreated::default(),
        })
    }

    /// 首次订阅第二步：建实例目录、写 `IncompleteKind::Modpack` 标记、装游戏与加载器、开启隔离、
    /// 写绑定与 `seen`、执行首次对齐并清理未完成标记。
    pub async fn execute_signed_subscription(
        &self,
        prepared: PreparedSignedSubscription,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SubscribeSignedOutcome> {
        self.execute_signed_subscription_with(
            prepared,
            task_id,
            events,
            |petalfall, name, version_dir, manifest, events| async move {
                let announcer = PhaseAnnouncer::new(
                    events,
                    base_install_phases(manifest.game.loader.as_ref().map(|l| l.kind)),
                );
                petalfall
                    .install_instance_base(
                        &name,
                        &version_dir,
                        &manifest.game.minecraft,
                        manifest.game.loader.as_ref(),
                        &announcer,
                        events,
                    )
                    .await
            },
            |petalfall, name, version_dir, signed, task_id, events| async move {
                initial_signed_align(petalfall, &name, &version_dir, &signed, &task_id, events)
                    .await
            },
        )
        .await
    }

    /// 可注入基础安装与首次对齐回调的订阅执行入口，供单元测试在不联真实网络或并行适配未合入时验证全流程。
    async fn execute_signed_subscription_with<'a, BaseF, BaseFut, AlignF, AlignFut>(
        &'a self,
        prepared: PreparedSignedSubscription,
        task_id: &str,
        events: Option<&'a EventSink>,
        install_base: BaseF,
        align_initial: AlignF,
    ) -> Result<SubscribeSignedOutcome>
    where
        BaseF:
            FnOnce(&'a Petalfall, String, PathBuf, SyncManifest, Option<&'a EventSink>) -> BaseFut,
        BaseFut: Future<Output = Result<()>>,
        AlignF: FnOnce(
            &'a Petalfall,
            String,
            PathBuf,
            SignedManifest,
            String,
            Option<&'a EventSink>,
        ) -> AlignFut,
        AlignFut: Future<Output = Result<()>>,
    {
        let PreparedSignedSubscription {
            name,
            link,
            signed,
            allow_lan,
            confirmed_hosts,
            groups,
            pinned_servers,
            mode,
            dir_created,
        } = prepared;

        let checked = self.guard_game_dir(GuardMode::Use).await?;
        let versions = self.game_dir().join(VERSIONS_DIR);
        tokio::fs::create_dir_all(&versions)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: versions.clone(),
                source,
            })?;
        if checked == GameDirCheck::Absent {
            self.guard_game_dir(GuardMode::Use).await?;
        }
        self.ensure_natural_versions_usable(
            &signed.manifest.game.minecraft,
            signed.manifest.game.loader.as_ref(),
        )
        .await?;

        let version_dir = versions.join(&name);
        create_instance_dir(&version_dir, &name, &dir_created)?;
        if let Err(err) = self.forget_play_records(&name).await {
            tracing::warn!(%name, error = %err, "清掉同名旧实例的游玩记录失败，已记下待补");
        }
        write_marker(&version_dir, task_id).await?;

        let populate = async {
            install_base(
                self,
                name.clone(),
                version_dir.clone(),
                signed.manifest.clone(),
                events,
            )
            .await?;

            VersionSettingsStore::for_version_dir(&version_dir)
                .save(&VersionSettings {
                    isolation: IsolationOverride::Enabled,
                    ..VersionSettings::default()
                })
                .await?;
            let mods_dir = version_dir.join("mods");
            tokio::fs::create_dir_all(&mods_dir)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: mods_dir,
                    source,
                })?;

            let subscribed_at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(CoreError::SystemClock)?
                .as_secs();
            let binding = SignedBinding {
                schema: BINDING_SCHEMA,
                manifest_url: link.manifest_url.to_string(),
                signer: link.signer.as_base64().to_owned(),
                epoch: signed.manifest.release.stamp.epoch,
                next_key: signed
                    .manifest
                    .next_key
                    .as_ref()
                    .map(|k| k.as_base64().to_owned()),
                backup_keys: signed
                    .manifest
                    .backup_keys
                    .iter()
                    .map(|k| k.as_base64().to_owned())
                    .collect(),
                mode,
                groups,
                known_groups: signed
                    .manifest
                    .groups
                    .iter()
                    .map(|g| g.id.clone())
                    .collect(),
                confirmed_hosts,
                allow_lan,
                paused: false,
                applied: None,
                recommended_memory_mb: signed.manifest.recommended.memory_mb,
                java_major: signed.manifest.recommended.java_major,
                subscribed_at,
            };
            write_binding(&version_dir, &binding).await?;
            write_seen(&version_dir, &signed).await?;

            align_initial(
                self,
                name.clone(),
                version_dir.clone(),
                signed.clone(),
                task_id.to_owned(),
                events,
            )
            .await?;

            MarkerStore::for_version_dir(&version_dir).clear().await?;
            emit(
                events,
                CoreEvent::stage(format!("已订阅签名整合包并创建实例 {name}")),
            );
            Ok(())
        }
        .await;

        match populate {
            Ok(()) => Ok(SubscribeSignedOutcome {
                instance_id: name,
                version_dir,
                pinned_servers,
            }),
            Err(err) => {
                match remove_instance_dir(&version_dir).await {
                    Ok(()) => dir_created.set_removed_by_import(),
                    Err(cleanup) => {
                        tracing::error!(
                            dir = %version_dir.display(),
                            error = %cleanup,
                            "订阅失败后未能删除半成品实例"
                        );
                    }
                }
                Err(err)
            }
        }
    }

    /// 用新链接重新订阅前的对比预览（并排展示旧签名者与新预览）。
    pub async fn preview_signed_resubscribe_with(
        &self,
        id: &str,
        link: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedResubscribePreview> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let binding = read_binding(&version_dir)
            .await?
            .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;
        let old_signer = parse_stored_signer(&binding.signer, &version_dir)?;
        let next = self
            .preview_signed_subscription_with(link, is_revoked)
            .await?;
        Ok(SignedResubscribePreview {
            old_signer: SignerInfo::from_key(&old_signer),
            old_manifest_url: binding.manifest_url,
            next,
        })
    }

    /// 确认预览摘要后为已订阅实例更换订阅链接与签名者；实例文件与归属账本原样保留。
    pub async fn resubscribe_signed_with(
        &self,
        id: &str,
        link: &str,
        digest: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedStatus> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let old_binding = read_binding(&version_dir)
            .await?
            .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;

        let (parsed, signed, allow_lan) = self.fetch_and_verify_link(link, is_revoked).await?;
        let actual_digest = preview_digest(&signed.bytes, &parsed.signer);
        if !actual_digest.eq_ignore_ascii_case(digest.trim()) {
            return Err(SignedSyncError::PreviewStale.into());
        }
        check_signed_manifest(&signed.manifest, id)?;

        let subscribed_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(CoreError::SystemClock)?
            .as_secs();
        let new_groups = carry_over_groups(&old_binding.groups, &signed.manifest);
        let confirmed_hosts = collect_confirmed_hosts(&parsed.manifest_url, &signed.manifest);

        let new_binding = SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: parsed.manifest_url.to_string(),
            signer: parsed.signer.as_base64().to_owned(),
            epoch: signed.manifest.release.stamp.epoch,
            next_key: signed
                .manifest
                .next_key
                .as_ref()
                .map(|k| k.as_base64().to_owned()),
            backup_keys: signed
                .manifest
                .backup_keys
                .iter()
                .map(|k| k.as_base64().to_owned())
                .collect(),
            mode: old_binding.mode,
            groups: new_groups,
            known_groups: signed
                .manifest
                .groups
                .iter()
                .map(|g| g.id.clone())
                .collect(),
            confirmed_hosts,
            allow_lan,
            paused: false,
            applied: None,
            recommended_memory_mb: signed.manifest.recommended.memory_mb,
            java_major: signed.manifest.recommended.java_major,
            subscribed_at,
        };
        write_seen(&version_dir, &signed).await?;
        write_binding(&version_dir, &new_binding).await?;

        Ok(build_status(
            &new_binding,
            &parsed.signer,
            Some(&signed),
            is_revoked(&parsed.signer),
            None,
            Utc::now(),
        ))
    }

    /// 读取实例的签名档订阅状态；非签名档实例返回 `None`。不发起网络请求。
    pub async fn get_signed_status_with(
        &self,
        id: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
        checked_at: Option<u64>,
    ) -> Result<Option<SignedStatus>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let Some(binding) = read_binding(&version_dir).await? else {
            return Ok(None);
        };
        let status = load_status(&version_dir, &binding, is_revoked, checked_at).await?;
        Ok(Some(status))
    }

    /// 切换签名档实例的例行更新模式（自动或每次先问）。
    pub async fn set_signed_mode_with(
        &self,
        id: &str,
        mode: SignedMode,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedStatus> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let mut binding = read_binding(&version_dir)
            .await?
            .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;
        binding.mode = mode;
        write_binding(&version_dir, &binding).await?;
        load_status(&version_dir, &binding, is_revoked, None).await
    }

    /// 更新签名档实例选中的可选组列表。
    pub async fn set_signed_groups_with(
        &self,
        id: &str,
        groups: &[String],
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedStatus> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let mut binding = read_binding(&version_dir)
            .await?
            .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;
        let signer = parse_stored_signer(&binding.signer, &version_dir)?;
        let manifest_url = Url::parse(&binding.manifest_url)
            .map_err(|err| SignedSyncError::LinkInvalid(format!("已保存的清单地址无效：{err}")))?;
        let seen = read_seen(&version_dir, &signer, &manifest_url).await?;

        let selected = match seen.as_ref() {
            Some(seen) => validate_selected_groups(&seen.manifest, groups)?,
            None => dedup_strings(groups),
        };
        binding.groups = selected;
        write_binding(&version_dir, &binding).await?;
        Ok(build_status(
            &binding,
            &signer,
            seen.as_ref(),
            is_revoked(&signer),
            None,
            Utc::now(),
        ))
    }

    /// 取消实例的签名档订阅：删掉签名绑定、`pack-sync-signed/` 与默认档归属账本，文件保留；
    /// `disable_pack_mods` 为真时先把账本内启用的受管 Mod 改为停用名（`.disabled`）。
    pub async fn unsubscribe_signed(&self, id: &str, disable_pack_mods: bool) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        if read_binding(&version_dir).await?.is_none() {
            return Err(SignedSyncError::NotSubscribed(id.to_owned()).into());
        }

        let disabled_names = if disable_pack_mods {
            let state = load_state(&version_dir).await?;
            match state.as_ref() {
                Some(ledger) => {
                    let mods_dir = self.resolve_working_dir(id).await?.working_dir.join("mods");
                    let to_disable = collect_enabled_managed_mods(&mods_dir, ledger).await?;
                    if to_disable.is_empty() {
                        Vec::new()
                    } else {
                        disable_or_rollback(self, id, &to_disable).await?
                    }
                }
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };

        if let Err(err) = remove_signed_and_ledger(&version_dir).await {
            if !disabled_names.is_empty()
                && let Err(rollback_err) = self.set_mods_enabled(id, &disabled_names, true).await
            {
                tracing::warn!(
                    id,
                    error = %rollback_err,
                    "取消订阅清理状态失败后恢复受管 Mod 启用态也失败"
                );
            }
            return Err(err);
        }

        Ok(())
    }

    async fn fetch_and_verify_link(
        &self,
        link: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<(SubscriptionLink, SignedManifest, bool)> {
        let parsed = parse_subscription_link(link)?;
        if is_revoked(&parsed.signer) {
            return Err(SignedSyncError::SignerRevoked.into());
        }
        let allow_lan = is_url_lan(&parsed.manifest_url).await;
        let policy = host_policy_for(&parsed.manifest_url, &[], allow_lan);
        let preview_dir = self.data_dir().join("cache").join(PREVIEW_CACHE_DIR);
        let fetched = self
            .fetch_signed_manifest_to(
                &preview_dir,
                &parsed.manifest_url,
                policy,
                self.cancel_token(),
            )
            .await?;
        let signed = open_signed_manifest(
            &fetched.bytes,
            &fetched.signature,
            &parsed.signer,
            &parsed.manifest_url,
        )
        .map_err(SignedSyncError::from)?;
        if is_revoked(&signed.signer) {
            return Err(SignedSyncError::SignerRevoked.into());
        }
        Ok((parsed, signed, allow_lan))
    }
}

/// 首次订阅建完实例、写下绑定与 `seen` 后的首次文件对齐入口。
///
/// 待签名档来源适配并入对齐引擎后，此处统一转调默认档更新任务入口完成首次对齐并写回 `applied`；
/// 清单不含任何文件时直接将 `applied` 落盘为当前发布戳。
async fn initial_signed_align(
    _petalfall: &Petalfall,
    instance_id: &str,
    version_dir: &Path,
    signed: &SignedManifest,
    _task_id: &str,
    _events: Option<&EventSink>,
) -> Result<()> {
    if signed.manifest.files.is_empty() {
        if let Some(mut binding) = read_binding(version_dir).await? {
            binding.applied = Some(signed.manifest.release.stamp.clone());
            write_binding(version_dir, &binding).await?;
        }
        return Ok(());
    }
    Err(SignedSyncError::Unreachable {
        url: format!("signed-align://{instance_id}"),
        reason: "签名档首次对齐尚未接入对齐引擎来源适配".to_owned(),
    }
    .into())
}

async fn load_status(
    version_dir: &Path,
    binding: &SignedBinding,
    is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    checked_at: Option<u64>,
) -> Result<SignedStatus> {
    let signer = parse_stored_signer(&binding.signer, version_dir)?;
    let manifest_url = Url::parse(&binding.manifest_url)
        .map_err(|err| SignedSyncError::LinkInvalid(format!("已保存的清单地址无效：{err}")))?;
    let seen = read_seen(version_dir, &signer, &manifest_url).await?;
    Ok(build_status(
        binding,
        &signer,
        seen.as_ref(),
        is_revoked(&signer),
        checked_at,
        Utc::now(),
    ))
}

fn parse_stored_signer(raw: &str, version_dir: &Path) -> Result<SignerKey> {
    SignerKey::from_base64(raw).map_err(|err| {
        CoreError::SignedSync(SignedSyncError::LinkInvalid(format!(
            "实例 {} 的绑定公钥损坏：{err}",
            version_dir.display()
        )))
    })
}

fn build_status(
    binding: &SignedBinding,
    signer: &SignerKey,
    seen: Option<&SignedManifest>,
    revoked: bool,
    checked_at: Option<u64>,
    now: DateTime<Utc>,
) -> SignedStatus {
    let (seen_serial, seen_version, groups) = match seen {
        Some(signed) => (
            Some(signed.manifest.release.stamp.serial),
            signed
                .manifest
                .release
                .version
                .as_deref()
                .map(sanitize_single_line),
            build_group_summaries(&signed.manifest),
        ),
        None => (None, None, Vec::new()),
    };

    let state = if revoked {
        SignedState::SignerRevoked
    } else if seen.is_some_and(|s| s.manifest.retired) {
        SignedState::Retired
    } else if seen.is_some_and(|s| s.manifest.moved_to.is_some()) {
        SignedState::Moved
    } else if seen.is_some_and(|s| {
        s.manifest
            .release
            .valid_until
            .is_some_and(|until| until <= now)
    }) {
        SignedState::Expired
    } else if binding.paused {
        SignedState::Paused
    } else if seen.is_some_and(|s| {
        binding
            .applied
            .as_ref()
            .is_none_or(|applied| s.manifest.release.stamp > *applied)
    }) {
        SignedState::UpdateAvailable
    } else {
        SignedState::Ok
    };

    SignedStatus {
        manifest_url: binding.manifest_url.clone(),
        signer: SignerInfo::from_key(signer),
        epoch: binding.epoch,
        mode: binding.mode,
        paused: binding.paused,
        applied_serial: binding.applied.as_ref().map(|s| s.serial),
        seen_serial,
        seen_version,
        groups,
        selected_groups: binding.groups.clone(),
        state,
        checked_at,
    }
}

fn build_preview(
    link: &SubscriptionLink,
    signed: &SignedManifest,
    hosts: Vec<SignedHostInfo>,
    sources: &[FileSource],
    platform_checked: bool,
    suggested_name: String,
    now: DateTime<Utc>,
) -> SignedPreview {
    let manifest = &signed.manifest;
    let mut platform_count = 0u64;
    let mut platform_bytes = 0u64;
    let mut owner_count = 0u64;
    let mut owner_bytes = 0u64;
    let mut owner_jars = Vec::new();

    for (file, source) in manifest.files.iter().zip(sources.iter().copied()) {
        match source {
            FileSource::Platform => {
                platform_count += 1;
                platform_bytes = platform_bytes.saturating_add(file.size);
            }
            FileSource::Owner => {
                owner_count += 1;
                owner_bytes = owner_bytes.saturating_add(file.size);
                if file.path.as_str().to_ascii_lowercase().ends_with(".jar") {
                    owner_jars.push(OwnerFileInfo {
                        path: file.path.as_str().to_owned(),
                        size: file.size,
                        group: file.group.clone(),
                    });
                }
            }
        }
    }
    owner_jars.sort_by_cached_key(|item| fold_case(&item.path));

    let valid_until = manifest
        .release
        .valid_until
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true));
    let expired = manifest
        .release
        .valid_until
        .is_some_and(|until| until <= now);

    SignedPreview {
        digest: preview_digest(&signed.bytes, &link.signer),
        manifest_url: link.manifest_url.to_string(),
        signer: SignerInfo::from_key(&link.signer),
        pack: SignedPackInfo {
            id: manifest.pack.id.clone(),
            name: sanitize_single_line(&manifest.pack.name),
            summary: manifest.pack.summary.as_deref().map(sanitize_multiline),
            homepage: manifest.pack.homepage.as_ref().map(Url::to_string),
        },
        release: SignedReleaseInfo {
            epoch: manifest.release.stamp.epoch,
            serial: manifest.release.stamp.serial,
            version: manifest
                .release
                .version
                .as_deref()
                .map(sanitize_single_line),
            published_at: manifest
                .release
                .published_at
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true)),
            notes: manifest.release.notes.as_deref().map(sanitize_multiline),
            valid_until,
            expired,
        },
        minecraft: manifest.game.minecraft.clone(),
        loader: manifest
            .game
            .loader
            .as_ref()
            .map(|loader| SignedLoaderInfo {
                kind: loader.kind,
                version: loader.version.clone(),
            }),
        hosts,
        platform_files: PlatformFilesSummary {
            count: platform_count,
            bytes: platform_bytes,
        },
        owner_files: OwnerFilesSummary {
            count: owner_count,
            bytes: owner_bytes,
            jars: owner_jars,
        },
        platform_checked,
        groups: build_group_summaries(manifest),
        servers: manifest
            .servers
            .iter()
            .map(|server| SignedServerInfo {
                name: sanitize_single_line(&server.name),
                address: server.address.clone(),
            })
            .collect(),
        recommended: SignedRecommendedInfo {
            memory_mb: manifest.recommended.memory_mb,
            java_major: manifest.recommended.java_major,
        },
        suggested_name,
    }
}

fn build_group_summaries(manifest: &SyncManifest) -> Vec<SignedGroupInfo> {
    manifest
        .groups
        .iter()
        .map(|group| {
            let mut files = 0u64;
            let mut bytes = 0u64;
            for file in &manifest.files {
                if file.group.as_deref() == Some(group.id.as_str()) {
                    files += 1;
                    bytes = bytes.saturating_add(file.size);
                }
            }
            SignedGroupInfo {
                id: group.id.clone(),
                name: sanitize_single_line(&group.name),
                summary: group.summary.as_deref().map(sanitize_multiline),
                default: group.default,
                files,
                bytes,
            }
        })
        .collect()
}

/// 收集确认页展示的非平台主机列表：清单主机排首（`Manifest`），其余非平台文件主机按字母序排后（`Files`）。
async fn collect_preview_hosts(
    manifest_url: &Url,
    manifest: &SyncManifest,
    manifest_lan: bool,
) -> Vec<SignedHostInfo> {
    let manifest_host = normalized_url_host(manifest_url);
    let manifest_https = manifest_url.scheme().eq_ignore_ascii_case("https");

    // 追踪每台非平台主机是否出现过明文 http 下载地址。
    let mut http_hosts: HashSet<String> = HashSet::new();
    let mut extra_file_hosts: BTreeSet<String> = BTreeSet::new();

    if !manifest_https && let Some(ref host) = manifest_host {
        http_hosts.insert(host.clone());
    }

    if let Some(base) = &manifest.files_base
        && let Some(host) = normalized_url_host(base)
    {
        if !base.scheme().eq_ignore_ascii_case("https") {
            http_hosts.insert(host.clone());
        }
        if !is_platform_host(&host) && manifest_host.as_deref() != Some(host.as_str()) {
            extra_file_hosts.insert(host);
        }
    }

    for file in &manifest.files {
        for url in &file.downloads {
            if let Some(host) = normalized_url_host(url) {
                if !url.scheme().eq_ignore_ascii_case("https") {
                    http_hosts.insert(host.clone());
                }
                if !is_platform_host(&host) && manifest_host.as_deref() != Some(host.as_str()) {
                    extra_file_hosts.insert(host);
                }
            }
        }
    }

    for raw in &manifest.hosts {
        let host = normalize_host_text(raw);
        if !host.is_empty()
            && !is_platform_host(&host)
            && manifest_host.as_deref() != Some(host.as_str())
        {
            extra_file_hosts.insert(host);
        }
    }

    let mut out = Vec::new();
    if let Some(host) = manifest_host
        && !is_platform_host(&host)
    {
        out.push(SignedHostInfo {
            encrypted: !http_hosts.contains(&host),
            lan: manifest_lan,
            role: SignedHostRole::Manifest,
            host,
        });
    }

    for host in extra_file_hosts {
        let lan = is_host_str_lan(&host, 443).await;
        let encrypted = if http_hosts.contains(&host) {
            false
        } else {
            // 若该主机仅在 hosts 中声明而无 URL，默认视作 https（允许 http 仅当清单自身走 http）。
            true
        };
        out.push(SignedHostInfo {
            host,
            encrypted,
            lan,
            role: SignedHostRole::Files,
        });
    }

    out
}

/// 收集首次订阅与重新订阅要记进 `confirmed_hosts` 的非平台主机集合（不含清单自身主机）。
fn collect_confirmed_hosts(manifest_url: &Url, manifest: &SyncManifest) -> Vec<String> {
    let manifest_host = normalized_url_host(manifest_url);
    let mut set = BTreeSet::new();
    for raw in &manifest.hosts {
        let host = normalize_host_text(raw);
        if !host.is_empty()
            && !is_platform_host(&host)
            && manifest_host.as_deref() != Some(host.as_str())
        {
            set.insert(host);
        }
    }
    if let Some(base) = &manifest.files_base
        && let Some(host) = normalized_url_host(base)
        && !is_platform_host(&host)
        && manifest_host.as_deref() != Some(host.as_str())
    {
        set.insert(host);
    }
    for file in &manifest.files {
        for url in &file.downloads {
            if let Some(host) = normalized_url_host(url)
                && !is_platform_host(&host)
                && manifest_host.as_deref() != Some(host.as_str())
            {
                set.insert(host);
            }
        }
    }
    set.into_iter().collect()
}

fn is_platform_host(host: &str) -> bool {
    SIGNED_PLATFORM_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

fn normalized_url_host(url: &Url) -> Option<String> {
    url.host_str().map(normalize_host_text)
}

fn normalize_host_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let unwrapped = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(ip) = unwrapped.parse::<IpAddr>() {
        ip.to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

async fn is_url_lan(url: &Url) -> bool {
    let Some(host) = normalized_url_host(url) else {
        return false;
    };
    let port = url.port_or_known_default().unwrap_or(443);
    is_host_str_lan(&host, port).await
}

async fn is_host_str_lan(host: &str, port: u16) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_lan_ip(ip);
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match tokio::time::timeout(LAN_PROBE_TIMEOUT, tokio::net::lookup_host((host, port))).await {
        Ok(Ok(addrs)) => addrs.into_iter().any(|addr| is_lan_ip(addr.ip())),
        _ => false,
    }
}

fn validate_selected_groups(manifest: &SyncManifest, requested: &[String]) -> Result<Vec<String>> {
    let valid: HashSet<&str> = manifest.groups.iter().map(|g| g.id.as_str()).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in requested {
        if !valid.contains(id.as_str()) {
            return Err(CoreError::InvalidResourceTarget(format!(
                "清单中不存在可选组「{id}」"
            )));
        }
        if seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    Ok(out)
}

fn dedup_strings(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item.clone());
        }
    }
    out
}

fn carry_over_groups(old_selected: &[String], manifest: &SyncManifest) -> Vec<String> {
    let old_set: HashSet<&str> = old_selected.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for group in &manifest.groups {
        if old_set.contains(group.id.as_str()) || group.default {
            out.push(group.id.clone());
        }
    }
    out
}

fn select_pinned_servers(
    manifest: &SyncManifest,
    indices: &[usize],
    instance_name: &str,
) -> Result<Vec<PinnedServer>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &index in indices {
        let Some(server) = manifest.servers.get(index) else {
            return Err(CoreError::InvalidResourceTarget(format!(
                "固定服务器下标 {index} 超出清单范围"
            )));
        };
        if !seen.insert(index) {
            continue;
        }
        out.push(PinnedServer {
            name: sanitize_single_line(&server.name),
            address: server.address.clone(),
            instance: Some(instance_name.to_owned()),
        });
    }
    Ok(out)
}

fn canonical_server_key(host: &str, port: u16) -> String {
    format!("{}:{}", host.to_lowercase(), port)
}

/// 过滤第三方单行文字中的控制字符与 BiDi 控制符，防止终端/界面欺骗。
fn sanitize_single_line(raw: &str) -> String {
    raw.chars()
        .filter(|&ch| !ch.is_control() && !is_bidi_control(ch))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// 过滤第三方多行文字中的危险控制字符与 BiDi 控制符，保留常规换行与制表符。
fn sanitize_multiline(raw: &str) -> String {
    raw.chars()
        .filter(|&ch| (!ch.is_control() || matches!(ch, '\n' | '\t')) && !is_bidi_control(ch))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// 由整合包名称推导出一定满足 Windows 文件夹命名规则的建议实例名。
pub(crate) fn suggest_instance_name(pack_name: &str, pack_id: &str) -> String {
    if let Some(clean) = sanitize_instance_name(pack_name) {
        return clean;
    }
    if let Some(clean) = sanitize_instance_name(pack_id) {
        return clean;
    }
    FALLBACK_INSTANCE_NAME.to_owned()
}

fn sanitize_instance_name(raw: &str) -> Option<String> {
    let filtered: String = raw
        .chars()
        .filter(|c| !ILLEGAL_NAME_CHARS.contains(c) && !c.is_control() && !is_bidi_control(*c))
        .collect();
    let trimmed = filtered
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return None;
    }
    let mut truncated = String::new();
    let mut units = 0usize;
    for ch in trimmed.chars() {
        let len = ch.len_utf16();
        if units + len > MAX_NAME_UNITS {
            break;
        }
        truncated.push(ch);
        units += len;
    }
    let final_name = truncated
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if final_name.is_empty() {
        return None;
    }
    check_name_format(final_name).ok()?;
    Some(final_name.to_owned())
}

async fn remove_signed_and_ledger(version_dir: &Path) -> Result<()> {
    remove_signed_state(version_dir).await?;
    let meta = meta_dir(version_dir);
    for file in [SYNC_STATE_FILE, SYNC_JOURNAL_FILE] {
        let path = meta.join(file);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
        }
    }
    Ok(())
}

/// 找出账本里记录的受管 Mod（`mods/` 顶层 jar、未标 `kept_away`）中此刻在盘上处于启用态的文件名。
async fn collect_enabled_managed_mods(mods_dir: &Path, state: &SyncState) -> Result<Vec<String>> {
    let mut disk_entries: HashMap<String, String> = HashMap::new();
    match tokio::fs::read_dir(mods_dir).await {
        Ok(mut entries) => {
            while let Some(entry) =
                entries
                    .next_entry()
                    .await
                    .map_err(|source| petalfall_base::Error::Io {
                        path: mods_dir.to_owned(),
                        source,
                    })?
            {
                let file_type =
                    entry
                        .file_type()
                        .await
                        .map_err(|source| petalfall_base::Error::Io {
                            path: entry.path(),
                            source,
                        })?;
                if !file_type.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                disk_entries.insert(fold_case(&name), name);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: mods_dir.to_owned(),
                source,
            }
            .into());
        }
    }

    let mut targets = BTreeSet::new();
    for file in &state.files {
        if file.kept_away || !is_mod_path(&file.path) {
            continue;
        }
        let base_name = file
            .path
            .rsplit_once('/')
            .map_or(file.path.as_str(), |(_, name)| name);
        let enabled_name = strip_disabled(base_name);
        if let Some(actual_name) = disk_entries.get(&fold_case(enabled_name)) {
            targets.insert(actual_name.clone());
        }
    }
    Ok(targets.into_iter().collect())
}

/// 批量停用受管 Mod；任一项失败时将本次刚停用的文件恢复为启用态，并返回首个错误。
async fn disable_or_rollback(
    petalfall: &Petalfall,
    instance_id: &str,
    file_names: &[String],
) -> Result<Vec<String>> {
    let outcomes = petalfall
        .set_mods_enabled(instance_id, file_names, false)
        .await?;
    let mut disabled = Vec::with_capacity(outcomes.len());
    let mut first_err = None;
    for outcome in outcomes {
        match outcome.result {
            Ok(switched_path) => {
                if let Some(name) = switched_path.file_name() {
                    disabled.push(name.to_string_lossy().into_owned());
                }
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if let Some(err) = first_err {
        if !disabled.is_empty()
            && let Err(rollback_err) = petalfall
                .set_mods_enabled(instance_id, &disabled, true)
                .await
        {
            tracing::warn!(
                instance_id,
                error = %rollback_err,
                "停用受管 Mod 中途失败后恢复已停用项也失败"
            );
        }
        return Err(err);
    }
    Ok(disabled)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use petalfall_base::minisign::{GeneratedKey, generate_key, sign_detached};
    use petalfall_instance::IncompleteKind;
    use petalfall_modpack::sync_manifest::{parse_sync_manifest, trusted_comment_for};
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::modpack::{DiscardedImport, read_instance_modpack};
    use crate::pack_sync::hash::Checksum;
    use crate::pack_sync::model::VersionRef;
    use crate::pack_sync::policy::FilePolicy;
    use crate::pack_sync::store::{
        Established, FileOrigin, HashSource, LedgerFile, Lenient, PackRecord, Provenance,
        SYNC_STATE_FORMAT, save_state,
    };

    const SHA256_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA256_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHA1_A: &str = "1111111111111111111111111111111111111111";

    fn no_revocation(_key: &SignerKey) -> bool {
        false
    }

    fn test_facade(root: &Path, modrinth_base: &str) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("game"),
        )
        .with_modrinth_base(modrinth_base)
    }

    fn sign_manifest_json(
        manifest_url: &Url,
        key: &GeneratedKey,
        passphrase: &str,
        payload: &serde_json::Value,
    ) -> (Vec<u8>, String) {
        let bytes = serde_json::to_vec_pretty(payload).unwrap();
        let parsed = parse_sync_manifest(&bytes, manifest_url).unwrap();
        let comment = trusted_comment_for(&parsed);
        let sig = sign_detached(&key.secret, passphrase, &bytes, &comment).unwrap();
        (bytes, sig)
    }

    async fn mount_signed_manifest(
        server: &MockServer,
        route: &str,
        bytes: Vec<u8>,
        sig: String,
    ) -> Url {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("{route}.minisig")))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(server)
            .await;
        Url::parse(&format!("{}{route}", server.uri())).unwrap()
    }

    fn sample_payload(base_uri: &str, name: &str, serial: u64) -> serde_json::Value {
        json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": {
                "id": "lotus-survival",
                "name": name,
                "summary": "服主维护的生存整合包"
            },
            "release": {
                "epoch": 1,
                "serial": serial,
                "version": format!("1.0.{serial}"),
                "notes": "首次发布"
            },
            "game": {
                "minecraft": "1.21.1",
                "loader": { "kind": "fabric", "version": "0.16.10" }
            },
            "recommended": {
                "memory_mb": 6144,
                "java_major": 21
            },
            "files_base": format!("{base_uri}/files/"),
            "groups": [
                { "id": "shaders", "name": "光影", "summary": "可选光影", "default": true },
                { "id": "audio", "name": "音效", "default": false }
            ],
            "files": [
                {
                    "path": "mods/sodium.jar",
                    "sha256": SHA256_A,
                    "sha1": SHA1_A,
                    "size": 1000,
                    "downloads": ["https://cdn.modrinth.com/data/proj1/versions/v1/sodium.jar"]
                },
                {
                    "path": "mods/custom-server.jar",
                    "sha256": SHA256_B,
                    "size": 2500,
                    "group": "shaders"
                }
            ],
            "servers": [
                { "name": "落樱生存主服", "address": "mc.lotus.example.org:25565" },
                { "name": "备份节点", "address": "mc2.lotus.example.org" }
            ]
        })
    }

    fn write_minimal_instance_json(version_dir: &Path, name: &str) {
        let json_bytes = serde_json::to_vec_pretty(&json!({
            "id": name,
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": []
        }))
        .unwrap();
        std::fs::write(version_dir.join(format!("{name}.json")), json_bytes).unwrap();
    }

    fn sample_ledger(mods: &[&str]) -> SyncState {
        let files = mods
            .iter()
            .map(|name| LedgerFile {
                path: format!("mods/{name}"),
                origin: Lenient::Known(FileOrigin::Remote),
                policy: Lenient::Known(FilePolicy::Managed),
                pack: Checksum::sha1(SHA1_A),
                pack_size: 4,
                written: Checksum::sha1(SHA1_A),
                size: 4,
                mtime_ms: Some(1),
                sha512: None,
                sha1: Some(SHA1_A.to_owned()),
                provenance: Lenient::Known(Provenance::Platform),
                project_id: None,
                version_id: None,
                from_version: None,
                kept_away: false,
                extra: BTreeMap::new(),
            })
            .collect();
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: None,
                project_id: None,
                version: Some(VersionRef {
                    version_id: "1:1".into(),
                    name: Some("1.0.1".into()),
                    version_number: Some("1.0.1".into()),
                    published_at: None,
                }),
                sha512: None,
                size: None,
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.21.1".into(),
                loader: None,
                extra: BTreeMap::new(),
            },
            files,
            extra: BTreeMap::new(),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_counts_hosts_lan_http_and_revocation() {
        let pack_server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
        let (bytes, sig) = sign_manifest_json(
            &url,
            &key,
            "pass",
            &sample_payload(&pack_server.uri(), "落樱测试服", 1),
        );
        mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                SHA1_A: {
                    "id": "v1",
                    "project_id": "proj1",
                    "name": "0.6.0",
                    "version_number": "0.6.0",
                    "version_type": "release",
                    "date_published": "2026-01-01T00:00:00Z",
                    "status": "listed",
                    "files": [{
                        "hashes": { "sha1": SHA1_A },
                        "url": "https://cdn.modrinth.com/data/proj1/versions/v1/sodium.jar",
                        "filename": "sodium.jar",
                        "primary": true,
                        "size": 1000
                    }]
                }
            })))
            .mount(&modrinth)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri());
        let link = super::super::link::subscription_link(&url, &key.public);

        let preview = facade
            .preview_signed_subscription_with(&link, &no_revocation)
            .await
            .unwrap();
        assert_eq!(preview.digest, preview_digest(&bytes, &key.public));
        assert!(preview.platform_checked);
        assert_eq!(preview.platform_files.count, 1);
        assert_eq!(preview.platform_files.bytes, 1000);
        assert_eq!(preview.owner_files.count, 1);
        assert_eq!(preview.owner_files.bytes, 2500);
        assert_eq!(preview.owner_files.jars.len(), 1);
        assert_eq!(preview.owner_files.jars[0].path, "mods/custom-server.jar");
        assert_eq!(
            preview.owner_files.jars[0].group.as_deref(),
            Some("shaders")
        );
        assert_eq!(preview.hosts.len(), 1);
        assert!(
            !preview.hosts[0].encrypted,
            "wiremock 走 http，应标为不加密"
        );
        assert!(preview.hosts[0].lan, "127.0.0.1 应标为局域网");
        assert_eq!(preview.hosts[0].role, SignedHostRole::Manifest);
        assert_eq!(preview.suggested_name, "落樱测试服");
        assert_eq!(preview.groups.len(), 2);
        assert_eq!(preview.groups[0].files, 1);
        assert_eq!(preview.groups[0].bytes, 2500);
        assert_eq!(preview.servers.len(), 2);

        // 命中吊销列表时直接拒收。
        let revoked_key = key.public.clone();
        let err = facade
            .preview_signed_subscription_with(&link, &|k| *k == revoked_key)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::SignerRevoked)
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_stale_digest_fails_and_full_subscribe_writes_isolation_binding_seen_and_pins()
     {
        let pack_server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
        let (bytes, sig) = sign_manifest_json(
            &url,
            &key,
            "pass",
            &sample_payload(&pack_server.uri(), "落樱测试服", 1),
        );
        mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

        let dir = tempfile::tempdir().unwrap();
        let mut facade = test_facade(dir.path(), &modrinth.uri());
        let link = super::super::link::subscription_link(&url, &key.public);

        // 1. 摘要不符报 signed_preview_stale。
        let stale_req = SubscribeSignedRequest {
            link: link.clone(),
            digest: "0000000000000000000000000000000000000000000000000000000000000000".into(),
            name: Some("我的签名服".into()),
            groups: vec!["shaders".into()],
            pin_servers: vec![0],
            mode: SignedMode::Auto,
        };
        let err = facade
            .prepare_signed_subscription_with(&stale_req, &no_revocation)
            .await
            .err()
            .expect("摘要不符应失败");
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::PreviewStale)
        ));

        // 2. 正确摘要通过准备并建实例。
        let digest = preview_digest(&bytes, &key.public);
        let req = SubscribeSignedRequest {
            link: link.clone(),
            digest,
            name: Some("我的签名服".into()),
            groups: vec!["shaders".into()],
            pin_servers: vec![0, 1],
            mode: SignedMode::Ask,
        };
        let prepared = facade
            .prepare_signed_subscription_with(&req, &no_revocation)
            .await
            .unwrap();
        assert_eq!(prepared.name(), "我的签名服");

        let outcome = facade
            .execute_signed_subscription_with(
                prepared,
                "task-sub-1",
                None,
                |_p, name, version_dir, _m, _e| async move {
                    write_minimal_instance_json(&version_dir, &name);
                    Ok(())
                },
                |_p, _name, version_dir, signed, _tid, _e| async move {
                    // 假适配：检查绑定与 seen 已先落盘，applied 初始为 None，再写回 applied。
                    let mut binding = read_binding(&version_dir).await?.expect("绑定应已写入");
                    assert!(binding.applied.is_none());
                    assert!(
                        read_seen(&version_dir, &signed.signer, &url)
                            .await?
                            .is_some()
                    );
                    binding.applied = Some(signed.manifest.release.stamp.clone());
                    write_binding(&version_dir, &binding).await?;
                    Ok(())
                },
            )
            .await
            .unwrap();

        assert_eq!(outcome.instance_id, "我的签名服");
        // 版本隔离必须为 Enabled。
        let settings = VersionSettingsStore::for_version_dir(&outcome.version_dir)
            .load()
            .await
            .unwrap();
        assert_eq!(settings.isolation, IsolationOverride::Enabled);
        // 不写 modpack.json。
        assert!(
            read_instance_modpack(&outcome.version_dir)
                .await
                .unwrap()
                .is_none()
        );
        // 未完成标记已清除。
        assert!(
            MarkerStore::for_version_dir(&outcome.version_dir)
                .load()
                .await
                .unwrap()
                .is_none()
        );
        // 绑定与 seen 均已落盘。
        let binding = read_binding(&outcome.version_dir).await.unwrap().unwrap();
        assert_eq!(binding.mode, SignedMode::Ask);
        assert_eq!(binding.groups, vec!["shaders".to_owned()]);
        assert!(binding.allow_lan);
        assert_eq!(binding.recommended_memory_mb, Some(6144));
        assert_eq!(binding.java_major, Some(21));

        // 固定服务器合并：预先放一个同地址不同大小写的条目，不重复添加，只追加新地址。
        facade
            .set_pinned_servers(vec![PinnedServer {
                name: "已有条".into(),
                address: "MC.LOTUS.EXAMPLE.ORG".into(),
                instance: Some("旧实例".into()),
            }])
            .unwrap();
        let changed = merge_pinned_servers(&mut facade, &outcome.pinned_servers).unwrap();
        assert!(changed);
        let pinned = facade.pinned_servers();
        assert_eq!(pinned.len(), 2);
        assert_eq!(pinned[0].name, "已有条");
        assert_eq!(pinned[1].address, "mc2.lotus.example.org");
        assert_eq!(pinned[1].instance.as_deref(), Some("我的签名服"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_failure_writes_incomplete_marker_and_cleans_up() {
        let pack_server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
        let (bytes, sig) = sign_manifest_json(
            &url,
            &key,
            "pass",
            &sample_payload(&pack_server.uri(), "失败测试服", 1),
        );
        mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri());
        let link = super::super::link::subscription_link(&url, &key.public);
        let req = SubscribeSignedRequest {
            link,
            digest: preview_digest(&bytes, &key.public),
            name: Some("失败实例".into()),
            groups: vec![],
            pin_servers: vec![],
            mode: SignedMode::Auto,
        };
        let prepared = facade
            .prepare_signed_subscription_with(&req, &no_revocation)
            .await
            .unwrap();
        let created = prepared.dir_created();
        let saw_marker = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_marker_clone = saw_marker.clone();

        let err = facade
            .execute_signed_subscription_with(
                prepared,
                "task-fail-9",
                None,
                |_p, _name, version_dir, _m, _e| async move {
                    let marker = MarkerStore::for_version_dir(&version_dir)
                        .load()
                        .await?
                        .expect("建目录后应先写下未完成标记");
                    if matches!(
                        marker.kind,
                        IncompleteKind::Modpack { ref task_id } if task_id == "task-fail-9"
                    ) {
                        saw_marker_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    Err(SignedSyncError::Unreachable {
                        url: "http://mock/fail".into(),
                        reason: "模拟中途失败".into(),
                    }
                    .into())
                },
                |_p, _n, _d, _s, _t, _e| async { Ok(()) },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::Unreachable { .. })
        ));
        assert!(saw_marker.load(std::sync::atomic::Ordering::SeqCst));
        assert!(created.get());
        assert!(!dir.path().join("game/versions/失败实例").exists());
        // 失败路径已自删目录，再次 discard 幂等返回 AlreadyGone。
        assert_eq!(
            facade
                .discard_modpack_import("失败实例", &created)
                .await
                .unwrap(),
            DiscardedImport::AlreadyGone
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resubscribe_replaces_signer_and_keeps_instance_files_and_ledger() {
        let pack_server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        let old_key = generate_key("old").unwrap();
        let new_key = generate_key("new").unwrap();
        let old_url = Url::parse(&format!("{}/old/manifest.json", pack_server.uri())).unwrap();
        let new_url = Url::parse(&format!("{}/new/manifest.json", pack_server.uri())).unwrap();
        let (old_bytes, old_sig) = sign_manifest_json(
            &old_url,
            &old_key,
            "old",
            &sample_payload(&pack_server.uri(), "旧服", 2),
        );
        let (new_bytes, new_sig) = sign_manifest_json(
            &new_url,
            &new_key,
            "new",
            &sample_payload(&pack_server.uri(), "新服", 5),
        );
        mount_signed_manifest(&pack_server, "/old/manifest.json", old_bytes, old_sig).await;
        mount_signed_manifest(
            &pack_server,
            "/new/manifest.json",
            new_bytes.clone(),
            new_sig,
        )
        .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri());
        let version_dir = dir.path().join("game/versions/我的服");
        std::fs::create_dir_all(version_dir.join("config")).unwrap();
        write_minimal_instance_json(&version_dir, "我的服");
        std::fs::write(version_dir.join("config/player.toml"), b"keep = true").unwrap();

        let ledger = sample_ledger(&["sodium.jar"]);
        save_state(&version_dir, &ledger).await.unwrap();
        write_binding(
            &version_dir,
            &SignedBinding {
                schema: BINDING_SCHEMA,
                manifest_url: old_url.to_string(),
                signer: old_key.public.as_base64().to_owned(),
                epoch: 1,
                next_key: None,
                backup_keys: vec![],
                mode: SignedMode::Ask,
                groups: vec!["audio".into()],
                known_groups: vec!["shaders".into(), "audio".into()],
                confirmed_hosts: vec![],
                allow_lan: true,
                paused: true,
                applied: Some(crate::pack_signed::ReleaseStamp {
                    epoch: 1,
                    serial: 2,
                }),
                recommended_memory_mb: None,
                java_major: None,
                subscribed_at: 100,
            },
        )
        .await
        .unwrap();

        let new_link = super::super::link::subscription_link(&new_url, &new_key.public);
        let resub_preview = facade
            .preview_signed_resubscribe_with("我的服", &new_link, &no_revocation)
            .await
            .unwrap();
        assert_eq!(resub_preview.old_signer.key, old_key.public.as_base64());
        assert_eq!(resub_preview.next.signer.key, new_key.public.as_base64());

        let status = facade
            .resubscribe_signed_with(
                "我的服",
                &new_link,
                &resub_preview.next.digest,
                &no_revocation,
            )
            .await
            .unwrap();
        assert_eq!(status.signer.key, new_key.public.as_base64());
        assert_eq!(status.manifest_url, new_url.to_string());
        assert_eq!(status.mode, SignedMode::Ask, "应保留玩家原更新模式");
        assert!(!status.paused, "重新订阅后应清掉旧暂停态");
        assert_eq!(status.seen_serial, Some(5));
        // 实例文件与归属账本原样不动。
        assert_eq!(
            std::fs::read(version_dir.join("config/player.toml")).unwrap(),
            b"keep = true"
        );
        assert_eq!(load_state(&version_dir).await.unwrap(), Some(ledger));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_disables_ledger_mods_only_and_clears_state() {
        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), "http://127.0.0.1:1");
        let version_dir = dir.path().join("game/versions/退订测试");
        std::fs::create_dir_all(version_dir.join("mods")).unwrap();
        std::fs::create_dir_all(version_dir.join("config")).unwrap();
        write_minimal_instance_json(&version_dir, "退订测试");
        VersionSettingsStore::for_version_dir(&version_dir)
            .save(&VersionSettings {
                isolation: IsolationOverride::Enabled,
                ..VersionSettings::default()
            })
            .await
            .unwrap();

        std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack").unwrap();
        std::fs::write(version_dir.join("mods/player-own.jar"), b"mine").unwrap();
        std::fs::write(version_dir.join("config/options.toml"), b"a = 1").unwrap();

        save_state(&version_dir, &sample_ledger(&["pack-a.jar"]))
            .await
            .unwrap();
        let key = generate_key("pass").unwrap();
        write_binding(
            &version_dir,
            &SignedBinding {
                schema: BINDING_SCHEMA,
                manifest_url: "https://pack.example/manifest.json".into(),
                signer: key.public.as_base64().to_owned(),
                epoch: 1,
                next_key: None,
                backup_keys: vec![],
                mode: SignedMode::Auto,
                groups: vec![],
                known_groups: vec![],
                confirmed_hosts: vec![],
                allow_lan: false,
                paused: false,
                applied: None,
                recommended_memory_mb: None,
                java_major: None,
                subscribed_at: 1,
            },
        )
        .await
        .unwrap();

        facade.unsubscribe_signed("退订测试", true).await.unwrap();

        // 绑定、SIGNED_DIR 与归属账本均已删除。
        assert!(read_binding(&version_dir).await.unwrap().is_none());
        assert!(load_state(&version_dir).await.unwrap().is_none());
        // 账本里的 Mod 改为停用名，玩家自己的 Mod 与配置文件不动。
        assert!(!version_dir.join("mods/pack-a.jar").exists());
        assert!(version_dir.join("mods/pack-a.jar.disabled").is_file());
        assert!(version_dir.join("mods/player-own.jar").is_file());
        assert_eq!(
            std::fs::read(version_dir.join("config/options.toml")).unwrap(),
            b"a = 1"
        );
    }

    #[test]
    fn suggest_instance_name_handles_illegal_reserved_and_long_names() {
        assert_eq!(
            suggest_instance_name("落樱:生存/服?", "lotus"),
            "落樱生存服"
        );
        assert_eq!(suggest_instance_name("CON", "lotus-pack"), "lotus-pack");
        assert_eq!(suggest_instance_name("...", "///"), FALLBACK_INSTANCE_NAME);
        let long = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五";
        let suggested = suggest_instance_name(long, "lotus");
        assert!(check_name_format(&suggested).is_ok());
        assert!(suggested.encode_utf16().count() <= MAX_NAME_UNITS);
    }
}
