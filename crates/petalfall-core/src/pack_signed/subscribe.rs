//! 自托管签名整合包的订阅生命周期：预览、首次订阅建实例、重新订阅、读取状态、模式与可选组切换及取消订阅。
//!
//! 规则：
//! - 预览与确认阶段均以「规范化清单地址 + 局域网标记 + 清单原始字节 + 32 字节公钥」的 SHA-256 摘要防 TOCTOU 与
//!   DNS 重绑定升级，摘要不符报 [`SignedSyncError::PreviewStale`]。
//! - 首次订阅建实例沿用整合包导入骨架（`guard_game_dir`、占名查重、`IncompleteKind::Modpack` 未完成标记、
//!   失败清理），强制写 `IsolationOverride::Enabled`，写 `pack-sync-signed.json`（`applied: None`）与 `seen`，
//!   不写 `modpack.json`；勾选的固定服务器合并进配置且不重复添加。
//! - 重新订阅只更换绑定地址、签名者、纪元、背书与已确认主机及 `seen`，不改动实例文件与归属账本。
//! - 取消订阅按 `sync-journal.json` -> `pack-sync-signed/` -> `pack-sync-signed.json`（原子提交点）->
//!   `sync-state.json` 的顺序清理：`disable_pack_mods` 为真时先将账本中启用的受管 Mod 改为停用名
//!   （`.disabled`）；提交点之前失败可回滚并保留账本以供重试，提交点已删则绝不再重新启用受管 Mod。

mod hosts;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use petalfall_base::brand::{APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW};
use petalfall_base::minisign::SignerKey;
use petalfall_instance::{
    ILLEGAL_NAME_CHARS, IsolationOverride, MAX_NAME_UNITS, MarkerStore, NameViolation,
    VERSIONS_DIR, VersionSettings, VersionSettingsStore, check_name_format,
};
use petalfall_modpack::PackLoaderKind;
use petalfall_modpack::sync_manifest::{SignedManifest, SyncManifest, open_signed_manifest};
use reqwest::Url;
use sha2::{Digest as _, Sha256};

#[allow(unused_imports)]
use self::hosts::*;
use super::classify::{
    FileSource, check_signed_manifest, first_http_only_file, host_policy_for,
    is_restricted_curseforge,
};
use super::link::{SubscriptionLink, parse_subscription_link};
use super::source::{is_newer_release, pending_group_changes, update_notes};
use super::{
    BINDING_SCHEMA, SignedBinding, SignedMode, SignedSyncError, binding_path, read_binding,
    read_seen_with_fallback, remove_signed_state, write_binding, write_seen,
};
use crate::config::PinnedServer;
use crate::data_format::{GameDirCheck, GuardMode};
use crate::download_stage::{DownloadStage, StageHold};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, InstallPhase, emit};
use crate::facade::Petalfall;
use crate::instance_install::PhaseAnnouncer;
use crate::instances::java_readable_name;
use crate::modpack::{
    InstanceDirCreated, create_instance_dir, name_error, natural_versions_of, remove_instance_dir,
    validate_instance_name, write_marker,
};
use crate::pack_landing::fold_case;
use crate::pack_sync::policy::{is_mod_path, strip_disabled};
use crate::pack_sync::store::{
    SYNC_JOURNAL_FILE, SYNC_STATE_FILE, SyncState, load_state, meta_dir,
};
use crate::revocation::RevocationList;
use crate::servers::parse_server_address;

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
    /// 组内作者不允许第三方分发的 CurseForge 文件数。
    pub restricted_files: u64,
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

/// 经 Modrinth 或 CurseForge 核对归为平台来源的文件统计。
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
    /// 不属于任何可选组、作者不允许第三方分发的 CurseForge 文件数（组内的见各组的 `restricted_files`）。
    pub restricted_files: u64,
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
    /// 版本没变，改选的可选组还没落地，下次启动时应用。
    GroupsPending,
    Paused,
    Expired,
    Retired,
    Moved,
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
    /// 最近一次检查时整合包服务器有回应的时刻（Unix 毫秒）；订阅后还没检查过为 `None`。
    pub checked_at: Option<u64>,
    /// 有新版本可以应用时，服主为这一版写的更新说明（已过滤）。
    pub update_notes: Option<String>,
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
    /// 没下完、先放过的资源文件数，启动前会再补。
    pub missing_assets: usize,
}

/// 计算确认页与提交校验共用的清单摘要：绑定规范化清单地址、局域网标记、清单原始字节与 32 字节公钥。
pub fn preview_digest(
    manifest_url: &Url,
    allow_lan: bool,
    manifest_bytes: &[u8],
    signer: &SignerKey,
) -> String {
    let mut normalized = manifest_url.clone();
    normalized.set_fragment(None);
    let url_str = normalized.as_str();

    let mut hasher = Sha256::new();
    hasher.update(b"petalfall-signed-preview-v2\0");
    hasher.update((url_str.len() as u64).to_be_bytes());
    hasher.update(url_str.as_bytes());
    hasher.update([u8::from(allow_lan)]);
    hasher.update((manifest_bytes.len() as u64).to_be_bytes());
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

fn verify_preview_digest(
    manifest_url: &Url,
    allow_lan: bool,
    manifest_bytes: &[u8],
    signer: &SignerKey,
    expected_digest: &str,
) -> Result<()> {
    let trimmed = expected_digest.trim();
    let actual_digest = preview_digest(manifest_url, allow_lan, manifest_bytes, signer);
    if !actual_digest.eq_ignore_ascii_case(trimmed) {
        return Err(SignedSyncError::PreviewStale.into());
    }
    Ok(())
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
    /// 解析签名订阅链接、拉取验签、核对吊销与 Modrinth、CurseForge 文件来源并返回确认页预览。
    pub async fn preview_signed_subscription_with(
        &self,
        link: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedPreview> {
        let (parsed, signed, allow_lan) = self.fetch_and_verify_link(link, is_revoked).await?;
        let suggested_name =
            suggest_instance_name_from_pack(&signed.manifest.pack.name, &signed.manifest.pack.id);
        check_signed_manifest(&signed.manifest, &suggested_name)?;
        // 必选的文件（不属于任何可选组）下载不了时，确认页没有意义；可选组里的到建实例之前按所选内容再查。
        if let Some(path) =
            first_http_only_file(&signed.manifest, &parsed.manifest_url, &BTreeSet::new())
        {
            return Err(SignedSyncError::HttpOnlyDownloads {
                path: path.to_owned(),
            }
            .into());
        }
        let classified = self.classify_signed_files(&signed.manifest).await?;
        let hosts = collect_preview_hosts(&parsed.manifest_url, &signed.manifest, allow_lan).await;
        Ok(build_preview(
            &parsed,
            &signed,
            allow_lan,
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
        verify_preview_digest(
            &parsed.manifest_url,
            allow_lan,
            &signed.bytes,
            &parsed.signer,
            &request.digest,
        )?;

        let manifest = &signed.manifest;
        let requested_name = match request.name.as_deref() {
            Some(raw) => raw.to_owned(),
            None => suggest_instance_name_from_pack(&manifest.pack.name, &manifest.pack.id),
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
        // 在建实例目录之前拦：放到首次对齐里，原版与加载器已经装完，失败还要删掉整个实例。
        let selected: BTreeSet<&str> = groups.iter().map(String::as_str).collect();
        if let Some(path) = first_http_only_file(manifest, &parsed.manifest_url, &selected) {
            return Err(SignedSyncError::HttpOnlyDownloads {
                path: path.to_owned(),
            }
            .into());
        }
        if let Some(count) = self.restricted_curseforge_blocked(manifest, &selected) {
            return Err(SignedSyncError::RestrictedFilesDisabled { count }.into());
        }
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

    /// 首次订阅第二步：建实例目录、写 `IncompleteKind::Modpack` 标记、开启隔离、写绑定与 `seen`，再让游戏与加载器的
    /// 安装和整合包文件的下载同时跑，两路都完了才落位并清理未完成标记。失败或取消时删掉这个实例目录，删之前把已经
    /// 下好的文件留进重试位，再次订阅时先取回来（见 `pack_retry`）。
    pub async fn execute_signed_subscription(
        &self,
        prepared: PreparedSignedSubscription,
        revocations: Option<&RevocationList>,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SubscribeSignedOutcome> {
        let announcer = PhaseAnnouncer::new(
            events,
            signed_subscribe_phases(
                prepared
                    .signed
                    .manifest
                    .game
                    .loader
                    .as_ref()
                    .map(|l| l.kind),
            ),
        );
        let report_phase = |phase| announcer.enter(phase);
        let created = &prepared.dir_created();
        self.execute_signed_subscription_with(
            prepared,
            task_id,
            events,
            Some(&report_phase),
            async |petalfall, name, version_dir, manifest, stage, hold| {
                petalfall
                    .install_instance_base(
                        name,
                        version_dir,
                        &manifest.game.minecraft,
                        manifest.game.loader.as_ref(),
                        events,
                        stage,
                        Some(hold),
                    )
                    .await
            },
            async |petalfall, name, signed| {
                petalfall
                    .initial_signed_fetch(name, signed, revocations, created, events)
                    .await
            },
            async |petalfall, name, fetched| {
                petalfall
                    .initial_signed_apply(name, fetched, task_id, &announcer)
                    .await?;
                Ok(())
            },
        )
        .await
    }

    /// 可注入基础安装与首次对齐两段的订阅执行入口，供单元测试在不联真实网络时验证全流程。
    ///
    /// `install_base` 与 `fetch` 拿合用一份文件名额的门面快照同时跑，`apply` 在两路都完成之后拿原门面跑。
    #[allow(clippy::too_many_arguments)]
    async fn execute_signed_subscription_with<T>(
        &self,
        prepared: PreparedSignedSubscription,
        task_id: &str,
        events: Option<&EventSink>,
        announce: Option<&(dyn Fn(InstallPhase) + Send + Sync)>,
        install_base: impl AsyncFnOnce(
            &Petalfall,
            &str,
            &Path,
            &SyncManifest,
            &DownloadStage<'_>,
            StageHold<'_>,
        ) -> Result<usize>,
        fetch: impl AsyncFnOnce(&Petalfall, &str, &SignedManifest) -> Result<T>,
        apply: impl AsyncFnOnce(&Petalfall, &str, T) -> Result<()>,
    ) -> Result<SubscribeSignedOutcome> {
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
                checked_at_ms: None,
            };
            write_binding(&version_dir, &binding).await?;
            write_seen(&version_dir, &signed).await?;

            let grouped = self.group_downloads(events);
            let stage = grouped.stage(announce);
            let base_hold = stage.hold();
            let fetch_hold = stage.hold();
            let (missing_assets, fetched) = petalfall_download::join_or_stop(
                grouped.stop(),
                CoreError::is_cancelled,
                Box::pin(install_base(
                    grouped.petalfall(),
                    &name,
                    &version_dir,
                    &signed.manifest,
                    &stage,
                    base_hold,
                )),
                Box::pin(async {
                    let _hold = fetch_hold;
                    fetch(grouped.petalfall(), &name, &signed).await
                }),
            )
            .await?;
            drop(stage);
            drop(grouped);

            apply(self, &name, fetched).await?;

            MarkerStore::for_version_dir(&version_dir).clear().await?;
            emit(
                events,
                CoreEvent::stage(format!("已订阅签名整合包并创建实例 {name}")),
            );
            Ok(missing_assets)
        }
        .await;

        match populate {
            Ok(missing_assets) => Ok(SubscribeSignedOutcome {
                instance_id: name,
                version_dir,
                pinned_servers,
                missing_assets,
            }),
            Err(err) => {
                self.keep_downloads(&dir_created).await;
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
        if read_binding(&version_dir).await?.is_none() {
            return Err(SignedSyncError::NotSubscribed(id.to_owned()).into());
        }

        let (parsed, signed, allow_lan) = self.fetch_and_verify_link(link, is_revoked).await?;
        verify_preview_digest(
            &parsed.manifest_url,
            allow_lan,
            &signed.bytes,
            &parsed.signer,
            digest,
        )?;
        check_signed_manifest(&signed.manifest, id)?;

        // 网络拉取完成后写盘前再次复核绑定仍在位，防止并发退订后被重新复活。
        let old_binding = read_binding(&version_dir)
            .await?
            .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;

        let subscribed_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(CoreError::SystemClock)?
            .as_secs();
        let new_groups = carry_over_groups(
            &old_binding.groups,
            &old_binding.known_groups,
            &signed.manifest,
        );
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
            // 新清单尚未对齐应用，沿用旧已应用清单的推荐内存与 Java 主版本下限。
            recommended_memory_mb: old_binding.recommended_memory_mb,
            java_major: old_binding.java_major,
            subscribed_at,
            // 换了订阅地址，旧地址上的检查时刻不再作数。
            checked_at_ms: None,
        };
        // 先提交新绑定再写 seen：若写绑定失败不会覆写旧绑定的 seen 高水位；
        // 若写 seen 失败，新绑定已生效且 read_seen 会安全忽略旧签名者缓存。
        write_binding(&version_dir, &new_binding).await?;
        write_seen(&version_dir, &signed).await?;

        Ok(build_status(
            &new_binding,
            &parsed.signer,
            Some(&signed),
            None,
            is_revoked(&parsed.signer),
            Utc::now(),
        ))
    }

    /// 读取实例的签名档订阅状态；非签名档实例返回 `None`。不发起网络请求。
    pub async fn get_signed_status_with(
        &self,
        id: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<Option<SignedStatus>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let Some(binding) = read_binding(&version_dir).await? else {
            return Ok(None);
        };
        let status = load_status(&version_dir, &binding, is_revoked).await?;
        Ok(Some(status))
    }

    /// 切换签名档实例的例行更新模式（自动或每次先问）；切到自动同时解除暂停。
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
        // 选「自动更新」就是要求恢复例行更新，留着暂停会让启动与检查继续跳过取清单；与平台整合包开启自动跟随时
        // 清暂停一致。切到「每次先问」只换确认方式，回到上一版留下的暂停保留到用恢复按钮解除。
        if mode == SignedMode::Auto {
            binding.paused = false;
        }
        write_binding(&version_dir, &binding).await?;
        load_status(&version_dir, &binding, is_revoked).await
    }

    /// 解除回到上一版留下的暂停，更新模式不变：先问模式下恢复之后仍每次先问。
    pub async fn resume_signed_updates_with(
        &self,
        id: &str,
        is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
    ) -> Result<SignedStatus> {
        self.guard_game_dir(GuardMode::Use).await?;
        let version_dir = self.existing_instance_dir(id).await?;
        let mut binding = read_binding(&version_dir)
            .await?
            .ok_or_else(|| SignedSyncError::NotSubscribed(id.to_owned()))?;
        binding.paused = false;
        write_binding(&version_dir, &binding).await?;
        load_status(&version_dir, &binding, is_revoked).await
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
        let seen = read_seen_with_fallback(
            &version_dir,
            &signer,
            &manifest_url,
            &binding.confirmed_hosts,
        )
        .await?;

        let selected = match seen.as_ref() {
            Some(seen) => validate_selected_groups(&seen.manifest, groups)?,
            None => dedup_strings(groups),
        };
        binding.groups = selected;
        write_binding(&version_dir, &binding).await?;
        let ledger = load_state(&version_dir).await?;
        Ok(build_status(
            &binding,
            &signer,
            seen.as_ref(),
            ledger.as_ref(),
            is_revoked(&signer),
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
            if !disabled_names.is_empty() {
                match tokio::fs::try_exists(binding_path(&version_dir)).await {
                    Ok(true) => {
                        // 绑定文件仍在位，说明退订未提交，允许回滚刚停用的受管 Mod。
                        rollback_disabled_mods(
                            self,
                            id,
                            &disabled_names,
                            "取消订阅清理状态失败后恢复受管 Mod 启用态",
                        )
                        .await;
                    }
                    Ok(false) => {
                        tracing::warn!(
                            id,
                            "绑定文件已删除，退订已生效，不再回滚重新启用已停用的受管 Mod"
                        );
                    }
                    Err(check_err) => {
                        tracing::warn!(
                            id,
                            error = %check_err,
                            "无法确认签名绑定文件是否仍在位，为安全起见不重新启用已停用的受管 Mod"
                        );
                    }
                }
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

/// 首次签名订阅任务的完整步骤表：游戏本体、加载器与整合包文件合成一步下载，Forge 系再排队执行安装器，最后应用落地。
/// 没有元数据一步：下载那一步开工前就拿好了守卫，基础安装不再自己报元数据。
pub(crate) fn signed_subscribe_phases(loader: Option<PackLoaderKind>) -> Vec<InstallPhase> {
    let mut plan = vec![InstallPhase::Downloads];
    if let Some(PackLoaderKind::Forge | PackLoaderKind::NeoForge) = loader {
        plan.extend([InstallPhase::LoaderQueue, InstallPhase::LoaderProcessors]);
    }
    plan.push(InstallPhase::ModpackSyncApply);
    plan
}

async fn load_status(
    version_dir: &Path,
    binding: &SignedBinding,
    is_revoked: &(dyn Fn(&SignerKey) -> bool + Sync),
) -> Result<SignedStatus> {
    let signer = parse_stored_signer(&binding.signer, version_dir)?;
    let manifest_url = Url::parse(&binding.manifest_url)
        .map_err(|err| SignedSyncError::LinkInvalid(format!("已保存的清单地址无效：{err}")))?;
    let seen = read_seen_with_fallback(
        version_dir,
        &signer,
        &manifest_url,
        &binding.confirmed_hosts,
    )
    .await?;
    let ledger = load_state(version_dir).await?;
    Ok(build_status(
        binding,
        &signer,
        seen.as_ref(),
        ledger.as_ref(),
        is_revoked(&signer),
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
    ledger: Option<&SyncState>,
    revoked: bool,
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
    } else if seen.is_some_and(|s| {
        // 迁址落地后 manifest_url 已换成新地址，旧 seen.json 要等新址发版才换掉，它的 moved_to 指的就是当前地址
        s.manifest
            .moved_to
            .as_ref()
            .is_some_and(|to| to.as_str() != binding.manifest_url)
    }) {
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
    } else if seen.is_some_and(|s| is_newer_release(binding, &s.manifest)) {
        SignedState::UpdateAvailable
    } else if let (Some(signed), Some(ledger)) = (seen, ledger)
        && binding.applied.as_ref() == Some(&signed.manifest.release.stamp)
        && pending_group_changes(binding, &signed.manifest, ledger).is_some()
    {
        SignedState::GroupsPending
    } else {
        SignedState::Ok
    };
    // 停服、过期与暂停时新版本不会应用；迁址的那一版确认新主机后照常应用。
    let update_notes = seen
        .filter(|_| matches!(state, SignedState::UpdateAvailable | SignedState::Moved))
        .and_then(|signed| update_notes(binding, &signed.manifest));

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
        checked_at: binding.checked_at_ms,
        update_notes,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_preview(
    link: &SubscriptionLink,
    signed: &SignedManifest,
    allow_lan: bool,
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
    let restricted_files = manifest
        .files
        .iter()
        .filter(|file| file.group.is_none() && is_restricted_curseforge(file))
        .count() as u64;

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
        digest: preview_digest(&link.manifest_url, allow_lan, &signed.bytes, &link.signer),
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
        restricted_files,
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
            let mut restricted_files = 0u64;
            for file in &manifest.files {
                if file.group.as_deref() == Some(group.id.as_str()) {
                    files += 1;
                    bytes = bytes.saturating_add(file.size);
                    if is_restricted_curseforge(file) {
                        restricted_files += 1;
                    }
                }
            }
            SignedGroupInfo {
                id: group.id.clone(),
                name: sanitize_single_line(&group.name),
                summary: group.summary.as_deref().map(sanitize_multiline),
                default: group.default,
                files,
                bytes,
                restricted_files,
            }
        })
        .collect()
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

fn carry_over_groups(
    old_selected: &[String],
    old_known: &[String],
    manifest: &SyncManifest,
) -> Vec<String> {
    let old_set: HashSet<&str> = old_selected.iter().map(String::as_str).collect();
    let known_set: HashSet<&str> = old_known.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for group in &manifest.groups {
        let was_selected = old_set.contains(group.id.as_str());
        let is_new_default = !known_set.contains(group.id.as_str()) && group.default;
        if was_selected || is_new_default {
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

/// 第三方文字命中登录链接、带上下文登录代码或系统命令骗局时的统一隐藏占位文案（与前端一致）。
const THIRD_PARTY_HIDDEN: &str = "已隐藏可疑内容";
/// 第三方文字命中官方/产品冒充字样时的逐字遮罩字符（与前端一致）。
const THIRD_PARTY_MASK: char = '＊';

/// 微软登录与设备码页面地址片段（判定前统一小写并将表意句号折为 `.`）。
const LOGIN_ADDRESSES: &[&str] = &[
    "microsoft.com/link",
    "microsoft.com/devicelogin",
    "aka.ms",
    "login.live.com",
    "login.microsoftonline.com",
];

/// 与登录代码共同出现时才触发隐藏的上下文词（避免误伤纯版本号或简称）。中文词简体、繁体各列一份，
/// 同前端 `domain/third-party-text.ts`。
const CODE_CONTEXT: &[&str] = &[
    "微软",
    "微軟",
    "microsoft",
    "登录",
    "登入",
    "登錄",
    "login",
    "link",
    "代码",
    "代碼",
    "code",
    "验证",
    "驗證",
    "输入",
    "輸入",
    "披风",
    "披風",
    "cape",
];

/// 冒充本产品、微软、Mojang 或官方渠道的字样。
const IMPERSONATION_WORDS: &[&str] = &[
    APP_NAME,
    APP_NAME_ZH_TW,
    APP_NAME_EN,
    "微软",
    "微軟",
    "Microsoft",
    "Mojang",
    "客服",
    "安全中心",
];

/// 诱导玩家运行系统命令的常见骗局关键字。
const SYSTEM_COMMAND_WORDS: &[&str] = &[
    "powershell",
    "pwsh",
    "mshta",
    "cmd.exe",
    "wscript",
    "cscript",
    "rundll32",
    "regsvr32",
    "certutil",
];

enum FilteredThirdParty {
    Clean(String),
    Hidden,
}

/// 过滤第三方单行文字：先清不可见字符（控制符、零宽、BiDi）与全角拆字规整，
/// 再按第三方文字安全规则筛查登录链接/设备码、系统命令与官方冒充字样。
fn sanitize_single_line(raw: &str) -> String {
    match filter_third_party_single_line(raw) {
        FilteredThirdParty::Clean(text) => text,
        FilteredThirdParty::Hidden => THIRD_PARTY_HIDDEN.to_owned(),
    }
}

/// 过滤第三方多行文字：保留常规换行与制表符，清危险控制符、零宽与 BiDi，
/// 并执行与单行一致的登录链接/设备码、系统命令与官方冒充过滤。
pub(super) fn sanitize_multiline(raw: &str) -> String {
    let cleaned = normalize_multiline_text(raw);
    if cleaned.is_empty() {
        return cleaned;
    }
    let collapsed = collapse_whitespace(&cleaned);
    let probe = probe_of(&collapsed);
    if should_hide_third_party(&collapsed, &probe) {
        return THIRD_PARTY_HIDDEN.to_owned();
    }
    mask_impersonation(&cleaned)
}

fn filter_third_party_single_line(raw: &str) -> FilteredThirdParty {
    let cleaned = normalize_single_line_text(raw);
    if cleaned.is_empty() {
        return FilteredThirdParty::Clean(cleaned);
    }
    let probe = probe_of(&cleaned);
    if should_hide_third_party(&cleaned, &probe) {
        return FilteredThirdParty::Hidden;
    }
    FilteredThirdParty::Clean(mask_impersonation(&cleaned))
}

fn should_hide_third_party(cleaned: &str, probe: &str) -> bool {
    LOGIN_ADDRESSES.iter().any(|addr| probe.contains(addr))
        || has_login_code(cleaned, probe)
        || has_system_command(probe)
}

fn normalize_single_line_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if is_invisible_third_party(ch) {
            continue;
        }
        if ch.is_whitespace() || ch == '\u{3000}' {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(normalize_evasion_char(ch));
    }
    out
}

fn normalize_multiline_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if is_invisible_third_party(ch) {
            continue;
        }
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
            continue;
        }
        if ch == '\n' || ch == '\t' {
            out.push(ch);
            continue;
        }
        if ch.is_control() {
            continue;
        }
        out.push(normalize_evasion_char(ch));
    }
    out.trim().to_owned()
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch == '\u{3000}' {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

/// 将容易用于绕过关键字检测的全角 ASCII 字母、数字与路径/命令符号折回半角。
fn normalize_evasion_char(ch: char) -> char {
    match ch {
        '\u{FF10}'..='\u{FF19}'
        | '\u{FF21}'..='\u{FF3A}'
        | '\u{FF41}'..='\u{FF5A}'
        | '\u{FF0B}'
        | '\u{FF0D}'
        | '\u{FF0E}'
        | '\u{FF0F}'
        | '\u{FF3F}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
        '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{FE58}' | '\u{FE63}' => '-',
        _ => ch,
    }
}

/// 判定用文本：所有全角 ASCII 折为半角、统一小写，并将中文表意句号与半角句号折为 `.`。
fn probe_of(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let folded = match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '。' | '\u{FF61}' => '.',
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{FE58}' | '\u{FE63}' => '-',
            '\u{3000}' | '\u{00A0}' => ' ',
            other => other,
        };
        for lower in folded.to_lowercase() {
            out.push(lower);
        }
    }
    out
}

fn has_login_code(cleaned: &str, probe: &str) -> bool {
    if !CODE_CONTEXT.iter().any(|word| probe.contains(word)) {
        return false;
    }
    has_dashed_code(cleaned) || has_code_token(cleaned)
}

/// 匹配 `[A-Z0-9]{4}-[A-Z0-9]{4}` 形状的设备登录码。
fn has_dashed_code(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 9 {
        return false;
    }
    for window in chars.windows(9) {
        if window[4] == '-'
            && window[..4]
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && window[5..]
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

/// 匹配独立 8 到 9 位大写字母/数字记号（至少含一个大写字母）。
fn has_code_token(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let slice = &chars[start..i];
        if (8..=9).contains(&slice.len())
            && slice
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && slice.iter().any(|c| c.is_ascii_uppercase())
        {
            return true;
        }
    }
    false
}

fn has_system_command(probe: &str) -> bool {
    if SYSTEM_COMMAND_WORDS.iter().any(|word| probe.contains(word)) {
        return true;
    }
    has_win_plus_r(probe)
}

/// 匹配 `win\s*\+\s*r`（`probe` 已全部转小写）。
fn has_win_plus_r(probe: &str) -> bool {
    let bytes = probe.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"win" {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'+' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'r' {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn mask_impersonation(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let patterns: Vec<Vec<char>> = IMPERSONATION_WORDS
        .iter()
        .map(|w| w.chars().map(|c| c.to_ascii_lowercase()).collect())
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let mut matched_len = None;
        for pattern in &patterns {
            if i + pattern.len() <= chars.len()
                && chars[i..i + pattern.len()]
                    .iter()
                    .zip(pattern.iter())
                    .all(|(ch, pat)| ch.to_ascii_lowercase() == *pat)
            {
                matched_len = Some(pattern.len());
                break;
            }
        }
        if let Some(len) = matched_len {
            for _ in 0..len {
                out.push(THIRD_PARTY_MASK);
            }
            i += len;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn is_invisible_third_party(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// 由未经信任的整合包名与标识推导建议实例名：若名称触发第三方文字整段隐藏则改回退到标识或兜底名。
fn suggest_instance_name_from_pack(raw_pack_name: &str, raw_pack_id: &str) -> String {
    if let FilteredThirdParty::Clean(clean_name) = filter_third_party_single_line(raw_pack_name)
        && let Some(valid) = sanitize_instance_name(&clean_name)
    {
        return valid;
    }
    if let FilteredThirdParty::Clean(clean_id) = filter_third_party_single_line(raw_pack_id)
        && let Some(valid) = sanitize_instance_name(&clean_id)
    {
        return valid;
    }
    FALLBACK_INSTANCE_NAME.to_owned()
}

/// 由整合包名称推导出一定满足 Windows 文件夹命名规则的建议实例名。
#[cfg(test)]
pub(crate) fn suggest_instance_name(pack_name: &str, pack_id: &str) -> String {
    suggest_instance_name_from_pack(pack_name, pack_id)
}

fn sanitize_instance_name(raw: &str) -> Option<String> {
    let filtered: String = raw
        .chars()
        .filter(|c| {
            !ILLEGAL_NAME_CHARS.contains(c)
                && !c.is_control()
                && !is_invisible_third_party(*c)
                && java_readable_name(c.encode_utf8(&mut [0; 4])).is_ok()
        })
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

/// 取消订阅清理顺序：`sync-journal.json` -> `remove_signed_state`（先 `pack-sync-signed/`，再删
/// `pack-sync-signed.json` 作为原子提交点）-> `sync-state.json`。
///
/// 将 `sync-state.json` 留在提交点之后删除，保证提交点之前或提交点本身失败并回滚 Mod 后，
/// 重试取消订阅仍能读到完整账本并停用全部受管 Mod；若提交点已删而 `sync-state.json` 删除失败，
/// 外层见绑定已不存在不会回滚重新启用已停用 Mod。
async fn remove_signed_and_ledger(version_dir: &Path) -> Result<()> {
    let meta = meta_dir(version_dir);
    let journal_path = meta.join(SYNC_JOURNAL_FILE);
    match tokio::fs::remove_file(&journal_path).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: journal_path,
                source,
            }
            .into());
        }
    }

    remove_signed_state(version_dir).await?;

    let state_path = meta.join(SYNC_STATE_FILE);
    match tokio::fs::remove_file(&state_path).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: state_path,
                source,
            }
            .into());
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
        if !disabled.is_empty() {
            rollback_disabled_mods(
                petalfall,
                instance_id,
                &disabled,
                "停用受管 Mod 中途失败后恢复已停用项",
            )
            .await;
        }
        return Err(err);
    }
    Ok(disabled)
}

/// 将本次停用的受管 Mod 恢复为启用态，并逐项核查 `ModToggleOutcome.result`（不静默吞掉单文件回滚失败）。
async fn rollback_disabled_mods(
    petalfall: &Petalfall,
    instance_id: &str,
    disabled: &[String],
    context: &str,
) {
    match petalfall
        .set_mods_enabled(instance_id, disabled, true)
        .await
    {
        Ok(outcomes) => {
            for outcome in outcomes {
                if let Err(item_err) = outcome.result {
                    tracing::warn!(
                        instance_id,
                        file = %outcome.file_name,
                        error = %item_err,
                        "{context}时单个受管 Mod 恢复启用失败"
                    );
                }
            }
        }
        Err(rollback_err) => {
            tracing::warn!(
                instance_id,
                error = %rollback_err,
                "{context}失败"
            );
        }
    }
}

#[cfg(test)]
mod tests;
