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

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use petalfall_base::brand::{APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW};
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

use super::classify::{
    FileSource, check_signed_manifest, first_http_only_file, host_policy_for,
    is_restricted_curseforge, manifest_allows_http,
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

/// 收集确认页展示的非平台主机列表：清单主机排首（`Manifest`），其余非平台文件主机按字母序排后（`Files`）。
async fn collect_preview_hosts(
    manifest_url: &Url,
    manifest: &SyncManifest,
    manifest_lan: bool,
) -> Vec<SignedHostInfo> {
    let manifest_host = normalized_url_host(manifest_url);
    let manifest_https = manifest_url.scheme().eq_ignore_ascii_case("https");
    // HTTPS 清单下的 http 地址不会被请求，不列出、不标「不加密」，与下载时的主机策略一致。
    let allow_http = manifest_allows_http(manifest_url);

    // 追踪每台非平台主机是否出现过明文 http 或明确的 https 下载地址。
    let mut http_hosts: HashSet<String> = HashSet::new();
    let mut https_hosts: HashSet<String> = HashSet::new();
    let mut extra_file_hosts: BTreeSet<String> = BTreeSet::new();

    if let Some(ref host) = manifest_host {
        if manifest_https {
            https_hosts.insert(host.clone());
        } else {
            http_hosts.insert(host.clone());
        }
    }

    if let Some(base) = &manifest.files_base
        && (allow_http || base.scheme().eq_ignore_ascii_case("https"))
        && let Some(host) = normalized_url_host(base)
    {
        if base.scheme().eq_ignore_ascii_case("https") {
            https_hosts.insert(host.clone());
        } else {
            http_hosts.insert(host.clone());
        }
        if !is_platform_host(&host) && manifest_host.as_deref() != Some(host.as_str()) {
            extra_file_hosts.insert(host);
        }
    }

    for file in &manifest.files {
        for url in &file.downloads {
            if !allow_http && !url.scheme().eq_ignore_ascii_case("https") {
                continue;
            }
            if let Some(host) = normalized_url_host(url) {
                if url.scheme().eq_ignore_ascii_case("https") {
                    https_hosts.insert(host.clone());
                } else {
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
        } else if https_hosts.contains(&host) {
            true
        } else {
            // 仅在 manifest.hosts 中声明且无明确 https 来源的主机，若清单自身走 http 不误标为全加密。
            manifest_https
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
/// 与确认页一致，HTTPS 清单下的 http 地址不会被请求，其主机不因它记入。
fn collect_confirmed_hosts(manifest_url: &Url, manifest: &SyncManifest) -> Vec<String> {
    let manifest_host = normalized_url_host(manifest_url);
    let allow_http = manifest_allows_http(manifest_url);
    let usable = |url: &Url| allow_http || url.scheme().eq_ignore_ascii_case("https");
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
        && usable(base)
        && let Some(host) = normalized_url_host(base)
        && !is_platform_host(&host)
        && manifest_host.as_deref() != Some(host.as_str())
    {
        set.insert(host);
    }
    for file in &manifest.files {
        for url in &file.downloads {
            if usable(url)
                && let Some(host) = normalized_url_host(url)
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
mod tests {
    use std::collections::BTreeMap;

    use petalfall_base::minisign::{GeneratedKey, generate_key, sign_detached};
    use petalfall_instance::IncompleteKind;
    use petalfall_modpack::sync_manifest::{parse_sync_manifest, trusted_comment_for};
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::read_seen;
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
                { "name": "星穹生存主服", "address": "mc.lotus.example.org:25565" },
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
            &sample_payload(&pack_server.uri(), "星穹测试服", 1),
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
        assert_eq!(
            preview.digest,
            preview_digest(&url, true, &bytes, &key.public)
        );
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
        assert_eq!(preview.suggested_name, "星穹测试服");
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

    const CF_SHA1_CORE: &str = "c000000000000000000000000000000000000001";
    const CF_SHA1_SKY: &str = "c000000000000000000000000000000000000002";
    const CF_SHA1_PLAIN: &str = "c000000000000000000000000000000000000003";

    fn cf_file(
        path: &str,
        sha1: &str,
        size: u64,
        group: Option<&str>,
        file_id: u32,
        restricted: bool,
    ) -> serde_json::Value {
        let name = path.rsplit('/').next().unwrap();
        let mut file = json!({
            "path": path,
            "sha256": SHA256_A,
            "sha1": sha1,
            "size": size,
            "downloads": [format!(
                "https://edge.forgecdn.net/files/{}/{}/{name}",
                file_id / 1000,
                file_id % 1000
            )],
            "curseforge": { "project": file_id / 100, "file": file_id, "restricted": restricted },
        });
        if let Some(group) = group {
            file["group"] = json!(group);
        }
        file
    }

    /// 不属于任何组的受限文件一个、光影组里受限文件一个、音效组里不受限的 CurseForge 文件一个，外加服主自供一个。
    fn restricted_payload(base_uri: &str) -> serde_json::Value {
        let mut payload = sample_payload(base_uri, "受限测试服", 1);
        payload["files"] = json!([
            cf_file("mods/core.jar", CF_SHA1_CORE, 300, None, 5_000_001, true),
            cf_file("shaderpacks/sky.zip", CF_SHA1_SKY, 400, Some("shaders"), 5_000_002, true),
            cf_file("mods/plain.jar", CF_SHA1_PLAIN, 500, Some("audio"), 5_000_003, false),
            { "path": "mods/custom-server.jar", "sha256": SHA256_B, "size": 2500 }
        ]);
        payload
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_counts_restricted_curseforge_files_and_curseforge_platform_files() {
        let pack_server = MockServer::start().await;
        let platform = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
        let (bytes, sig) =
            sign_manifest_json(&url, &key, "pass", &restricted_payload(&pack_server.uri()));
        mount_signed_manifest(&pack_server, "/manifest.json", bytes, sig).await;
        let cf_object = |id: u32, mod_id: u32, name: &str, sha1: &str, length: u64| {
            json!({
                "id": id,
                "modId": mod_id,
                "displayName": name,
                "fileName": name,
                "hashes": [{ "value": sha1, "algo": 1 }],
                "fileLength": length,
                "downloadUrl": null,
                "fileStatus": 4,
                "isAvailable": true,
            })
        };
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [
                cf_object(5_000_001, 50_000, "core.jar", CF_SHA1_CORE, 300),
                cf_object(5_000_002, 50_000, "sky.zip", CF_SHA1_SKY, 400),
                cf_object(5_000_003, 50_000, "plain.jar", CF_SHA1_PLAIN, 500),
            ] })))
            .mount(&platform)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &platform.uri())
            .with_curseforge_key("test-key")
            .with_curseforge_base(platform.uri());
        let link = super::super::link::subscription_link(&url, &key.public);
        let preview = facade
            .preview_signed_subscription_with(&link, &no_revocation)
            .await
            .unwrap();

        assert_eq!(preview.restricted_files, 1);
        assert_eq!(
            preview
                .groups
                .iter()
                .map(|group| (group.id.as_str(), group.restricted_files))
                .collect::<Vec<_>>(),
            vec![("shaders", 1), ("audio", 0)]
        );
        assert!(preview.platform_checked);
        assert_eq!(preview.platform_files.count, 3);
        assert_eq!(preview.platform_files.bytes, 1200);
        assert_eq!(preview.owner_files.count, 1);
        assert_eq!(preview.owner_files.jars.len(), 1);
        assert_eq!(preview.owner_files.jars[0].path, "mods/custom-server.jar");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prepare_requires_restricted_download_setting_for_selected_content() {
        let pack_server = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let url_a = Url::parse(&format!("{}/a/manifest.json", pack_server.uri())).unwrap();
        let (bytes_a, sig_a) = sign_manifest_json(
            &url_a,
            &key,
            "pass",
            &restricted_payload(&pack_server.uri()),
        );
        mount_signed_manifest(&pack_server, "/a/manifest.json", bytes_a.clone(), sig_a).await;
        // 受限文件只在默认不选的音效组里。
        let url_b = Url::parse(&format!("{}/b/manifest.json", pack_server.uri())).unwrap();
        let mut payload_b = sample_payload(&pack_server.uri(), "受限测试服", 1);
        payload_b["files"] = json!([cf_file(
            "resourcepacks/rain.zip",
            CF_SHA1_SKY,
            400,
            Some("audio"),
            5_000_004,
            true
        )]);
        let (bytes_b, sig_b) = sign_manifest_json(&url_b, &key, "pass", &payload_b);
        mount_signed_manifest(&pack_server, "/b/manifest.json", bytes_b.clone(), sig_b).await;

        let dir = tempfile::tempdir().unwrap();
        // 这条路径不该向任何平台发请求，平台地址指向不可达端口。
        let mut facade = test_facade(dir.path(), "http://127.0.0.1:9");
        let request = |url: &Url, bytes: &[u8]| SubscribeSignedRequest {
            link: super::super::link::subscription_link(url, &key.public),
            digest: preview_digest(url, true, bytes, &key.public),
            name: Some("受限测试服".into()),
            groups: vec!["shaders".into()],
            pin_servers: vec![],
            mode: SignedMode::Auto,
        };

        // 1. 设置关着：不属于任何组的与选中光影组里的各一个，共 2 个；不建实例目录。
        let err = facade
            .prepare_signed_subscription_with(&request(&url_a, &bytes_a), &no_revocation)
            .await
            .err()
            .expect("所选内容有受限的 CurseForge 文件且设置关着时应拒绝");
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::RestrictedFilesDisabled { count: 2 })
        ));
        assert!(!dir.path().join("game/versions/受限测试服").exists());

        // 2. 受限文件只在没选的组里：照常通过。
        let prepared = facade
            .prepare_signed_subscription_with(&request(&url_b, &bytes_b), &no_revocation)
            .await
            .unwrap();
        assert_eq!(prepared.name(), "受限测试服");

        // 3. 设置开着：通过。
        facade.set_download_restricted_curseforge_files(true);
        let prepared = facade
            .prepare_signed_subscription_with(&request(&url_a, &bytes_a), &no_revocation)
            .await
            .unwrap();
        assert_eq!(prepared.groups, vec!["shaders".to_owned()]);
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
            &sample_payload(&pack_server.uri(), "星穹测试服", 1),
        );
        mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

        let dir = tempfile::tempdir().unwrap();
        let mut facade = test_facade(dir.path(), &modrinth.uri());
        let link = super::super::link::subscription_link(&url, &key.public);

        // 1. 摘要不符（包括预览时为公网、提交时升级为局域网的场景）均报 signed_preview_stale。
        let stale_req = SubscribeSignedRequest {
            link: link.clone(),
            digest: preview_digest(&url, false, &bytes, &key.public),
            name: Some("我的签名服".into()),
            groups: vec!["shaders".into()],
            pin_servers: vec![0],
            mode: SignedMode::Auto,
        };
        let err = facade
            .prepare_signed_subscription_with(&stale_req, &no_revocation)
            .await
            .err()
            .expect("局域网标记升级后摘要不符应失败");
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::PreviewStale)
        ));

        // 2. 正确摘要通过准备并建实例。
        let digest = preview_digest(&url, true, &bytes, &key.public);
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
                None,
                async |_p, name, version_dir, _m, _stage, _hold| {
                    write_minimal_instance_json(version_dir, name);
                    Ok(2)
                },
                async |p, name, signed| {
                    // 假甲段：绑定与 seen 应在两路开跑前落盘，applied 初始为 None。
                    let version_dir = p.existing_instance_dir(name).await?;
                    let binding = read_binding(&version_dir).await?.expect("绑定应已写入");
                    assert!(binding.applied.is_none());
                    assert!(
                        read_seen(&version_dir, &signed.signer, &url)
                            .await?
                            .is_some()
                    );
                    Ok((version_dir, signed.manifest.release.stamp.clone()))
                },
                async |_p, _name, (version_dir, stamp)| {
                    let mut binding = read_binding(&version_dir).await?.expect("绑定应已写入");
                    binding.applied = Some(stamp);
                    write_binding(&version_dir, &binding).await?;
                    Ok(())
                },
            )
            .await
            .unwrap();

        assert_eq!(outcome.instance_id, "我的签名服");
        assert_eq!(
            outcome.missing_assets, 2,
            "基础安装放过的资源文件数要带出来"
        );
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
            digest: preview_digest(&url, true, &bytes, &key.public),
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
                None,
                async |_p, _name, version_dir, _m, _stage, _hold| {
                    let marker = MarkerStore::for_version_dir(version_dir)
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
                async |_p, _n, _s| Ok(()),
                async |_p, _n, ()| Ok(()),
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
    async fn subscribe_starts_pack_fetch_before_base_install_finishes() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let pack_server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        let key = generate_key("pass").unwrap();
        let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
        let (bytes, sig) = sign_manifest_json(
            &url,
            &key,
            "pass",
            &sample_payload(&pack_server.uri(), "并行测试服", 1),
        );
        mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri());
        let link = super::super::link::subscription_link(&url, &key.public);
        let req = SubscribeSignedRequest {
            link,
            digest: preview_digest(&url, true, &bytes, &key.public),
            name: Some("并行实例".into()),
            groups: vec![],
            pin_servers: vec![],
            mode: SignedMode::Auto,
        };
        let prepared = facade
            .prepare_signed_subscription_with(&req, &no_revocation)
            .await
            .unwrap();

        let fetch_started = tokio::sync::Notify::new();
        let base_done = AtomicBool::new(false);
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            facade.execute_signed_subscription_with(
                prepared,
                "task-par-1",
                None,
                None,
                async |_p, name, version_dir, _m, _stage, _hold| {
                    // 基础安装等甲段开跑才收尾：两路先后跑的话这里永远等不到。
                    fetch_started.notified().await;
                    write_minimal_instance_json(version_dir, name);
                    base_done.store(true, Ordering::SeqCst);
                    Ok(0)
                },
                async |_p, _name, _signed| {
                    let base_finished_first = base_done.load(Ordering::SeqCst);
                    fetch_started.notify_one();
                    Ok(base_finished_first)
                },
                async |_p, _name, base_finished_first| {
                    assert!(!base_finished_first, "甲段开跑时基础安装不该已经完成");
                    assert!(base_done.load(Ordering::SeqCst), "乙段要等基础安装完成");
                    Ok(())
                },
            ),
        )
        .await
        .expect("整合包文件的下载要与基础安装同时开跑")
        .unwrap();

        assert!(
            MarkerStore::for_version_dir(&outcome.version_dir)
                .load()
                .await
                .unwrap()
                .is_none()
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
        let mut new_payload = sample_payload(&pack_server.uri(), "新服", 5);
        new_payload["groups"] = json!([
            { "id": "shaders", "name": "光影", "summary": "可选光影", "default": true },
            { "id": "audio", "name": "音效", "default": false },
            { "id": "extra", "name": "扩展纹理", "default": true }
        ]);
        let (new_bytes, new_sig) = sign_manifest_json(&new_url, &new_key, "new", &new_payload);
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
                recommended_memory_mb: Some(4096),
                java_major: Some(17),
                subscribed_at: 100,
                checked_at_ms: None,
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

        // 模拟 DNS 重绑定升级局域网：以 allow_lan = false 算出的旧摘要提交必须被拒。
        let lan_escalated_err = facade
            .resubscribe_signed_with(
                "我的服",
                &new_link,
                &preview_digest(&new_url, false, &new_bytes, &new_key.public),
                &no_revocation,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            lan_escalated_err,
            CoreError::SignedSync(SignedSyncError::PreviewStale)
        ));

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
        // 已知且曾被玩家主动取消勾选的默认组（shaders）不得被重新勾回；新增默认组（extra）应默认勾选。
        assert_eq!(
            status.selected_groups,
            vec!["audio".to_owned(), "extra".to_owned()]
        );
        // 新清单尚未应用（applied = None），应保留旧已应用清单的推荐内存与 Java 主版本。
        let updated_binding = read_binding(&version_dir).await.unwrap().unwrap();
        assert!(updated_binding.applied.is_none());
        assert_eq!(updated_binding.recommended_memory_mb, Some(4096));
        assert_eq!(updated_binding.java_major, Some(17));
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
                checked_at_ms: None,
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
            suggest_instance_name("星穹:生存/服?", "lotus"),
            "星穹生存服"
        );
        assert_eq!(suggest_instance_name("CON", "lotus-pack"), "lotus-pack");
        assert_eq!(suggest_instance_name("...", "///"), FALLBACK_INSTANCE_NAME);
        // 含零宽字符与诱骗链接的名称不得直出：零宽剔除、诱骗名称退回 pack_id。
        assert_eq!(
            suggest_instance_name("星\u{200B}穹\u{FEFF}服", "lotus"),
            "星穹服"
        );
        assert_eq!(
            suggest_instance_name("访问 microsoft.com/link 领披风", "lotus-pack"),
            "lotus-pack"
        );
        let long = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五";
        let suggested = suggest_instance_name(long, "lotus");
        assert!(check_name_format(&suggested).is_ok());
        assert!(suggested.encode_utf16().count() <= MAX_NAME_UNITS);
    }

    #[test]
    fn third_party_text_sanitization_filters_zero_width_login_impersonation_and_commands() {
        // 零宽与 BiDi 剔除后仍可识别拆字的登录链接与设备码。
        assert_eq!(
            sanitize_single_line("请访问 micro\u{200B}soft。com/link 领取奖励"),
            THIRD_PARTY_HIDDEN
        );
        assert_eq!(
            sanitize_single_line("ｍｉｃｒｏｓｏｆｔ．ｃｏｍ／ｄｅｖｉｃｅｌｏｇｉｎ"),
            THIRD_PARTY_HIDDEN
        );
        assert_eq!(
            sanitize_single_line("登录\u{00AD}代码 A\u{200C}BCD-1234"),
            THIRD_PARTY_HIDDEN
        );
        assert_eq!(
            sanitize_single_line("输入微软验证码 ABCD1234 激活"),
            THIRD_PARTY_HIDDEN
        );
        // 繁体写法的上下文词逐个生效。
        for raw in [
            "微軟 ABCD1234",
            "登入 ABCD1234",
            "登錄 ABCD1234",
            "代碼 ABCD1234",
            "驗證 ABCD1234",
            "輸入 ABCD1234",
            "領取披風 ABCD-1234",
        ] {
            assert_eq!(sanitize_single_line(raw), THIRD_PARTY_HIDDEN, "{raw}");
        }
        // 纯版本号与整合包简称无登录上下文不受误伤。
        assert_eq!(
            sanitize_single_line("ATM10 BETTERMC 1.21.1"),
            "ATM10 BETTERMC 1.21.1"
        );

        // 系统命令骗局（含全角与零宽拆字）整段隐藏。
        assert_eq!(
            sanitize_single_line("按 Ｗｉｎ＋Ｒ 粘贴 p\u{FEFF}owershell -enc xxx"),
            THIRD_PARTY_HIDDEN
        );
        assert_eq!(
            sanitize_multiline("更新说明\n请运行 cmd.exe /c foo"),
            THIRD_PARTY_HIDDEN
        );

        // 官方与产品冒充字样逐字遮罩（含零宽拆字与大小写）。
        assert_eq!(
            sanitize_single_line("落\u{200D}樱官方生存服"),
            "＊＊官方生存服"
        );
        assert_eq!(
            sanitize_single_line("Petalfall 客服主服"),
            "＊＊＊＊＊＊＊＊＊ ＊＊主服"
        );
        assert_eq!(sanitize_single_line("落櫻與微軟聯名"), "＊＊與＊＊聯名");
        assert_eq!(
            sanitize_multiline("第一行\nMicrosoft 安全中心通知"),
            "第一行\n＊＊＊＊＊＊＊＊＊ ＊＊＊＊通知"
        );
    }

    #[test]
    fn preview_digest_changes_with_url_and_allow_lan() {
        let key = generate_key("pass").unwrap();
        let url_a = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let url_b = Url::parse("https://mirror.example.org/manifest.json").unwrap();
        let bytes = br#"{"format":"petalfall-sync"}"#;

        let d_public = preview_digest(&url_a, false, bytes, &key.public);
        let d_lan = preview_digest(&url_a, true, bytes, &key.public);
        let d_other_url = preview_digest(&url_b, false, bytes, &key.public);

        assert_ne!(d_public, d_lan, "allow_lan 变化必须改变确认摘要");
        assert_ne!(d_public, d_other_url, "清单 URL 变化必须改变确认摘要");
    }

    #[tokio::test]
    async fn collect_preview_hosts_marks_hosts_only_entry_unencrypted_when_manifest_is_http() {
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "demo", "name": "示例" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "hosts": ["mirror.example.org"],
            "files": []
        });
        let http_url = Url::parse("http://127.0.0.1:8080/manifest.json").unwrap();
        let manifest_http =
            parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &http_url).unwrap();
        let http_hosts = collect_preview_hosts(&http_url, &manifest_http, true).await;
        let mirror_http = http_hosts
            .iter()
            .find(|h| h.host == "mirror.example.org")
            .expect("应列出 hosts 声明的镜像主机");
        assert!(
            !mirror_http.encrypted,
            "清单走 http 且 hosts 主机无明确 https 来源时不得误标加密"
        );

        let https_url = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let manifest_https =
            parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &https_url).unwrap();
        let https_hosts = collect_preview_hosts(&https_url, &manifest_https, false).await;
        let mirror_https = https_hosts
            .iter()
            .find(|h| h.host == "mirror.example.org")
            .expect("应列出 hosts 声明的镜像主机");
        assert!(mirror_https.encrypted);
    }

    #[tokio::test]
    async fn collect_hosts_skip_http_urls_under_https_manifest() {
        let https_url = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "demo", "name": "示例" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "hosts": ["files.example.org"],
            "files": [{
                "path": "mods/a.jar",
                "sha256": "a".repeat(64),
                "size": 1,
                "downloads": ["https://files.example.org/a.jar"]
            }]
        });
        let mut manifest =
            parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &https_url).unwrap();
        // 解析只核对主机是否在表内，不看协议；直接放进 http 地址与 http 基址，只测主机收集这一步。
        manifest.files[0]
            .downloads
            .insert(0, Url::parse("http://mirror.example.org/a.jar").unwrap());
        manifest.files_base = Some(Url::parse("http://base.example.org/files/").unwrap());

        let hosts = collect_preview_hosts(&https_url, &manifest, false).await;
        let files = hosts
            .iter()
            .find(|h| h.host == "files.example.org")
            .expect("应列出 https 地址的文件主机");
        assert!(files.encrypted);
        assert!(
            hosts
                .iter()
                .all(|h| h.host != "mirror.example.org" && h.host != "base.example.org"),
            "HTTPS 清单下只用 http 的主机不会被请求，不应列出：{hosts:?}"
        );
        assert!(
            hosts.iter().all(|h| h.encrypted),
            "HTTPS 清单下不应列出不加密的主机：{hosts:?}"
        );

        assert_eq!(
            collect_confirmed_hosts(&https_url, &manifest),
            vec!["files.example.org".to_owned()]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_keeps_binding_intact_when_pre_commit_cleanup_fails() {
        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), "http://127.0.0.1:1");
        let version_dir = dir.path().join("game/versions/退订失败回滚");
        std::fs::create_dir_all(version_dir.join("mods")).unwrap();
        write_minimal_instance_json(&version_dir, "退订失败回滚");
        VersionSettingsStore::for_version_dir(&version_dir)
            .save(&VersionSettings {
                isolation: IsolationOverride::Enabled,
                ..VersionSettings::default()
            })
            .await
            .unwrap();
        std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack").unwrap();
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
                checked_at_ms: None,
            },
        )
        .await
        .unwrap();

        // 在 sync-journal.json 位置放一个目录使 remove_file 确定性失败（跨平台），
        // 核验最后提交点 pack-sync-signed.json 仍完好且刚停用的 Mod 已被回滚恢复。
        let journal_dir = meta_dir(&version_dir).join(SYNC_JOURNAL_FILE);
        std::fs::create_dir_all(&journal_dir).unwrap();

        let err = facade
            .unsubscribe_signed("退订失败回滚", true)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::Base(petalfall_base::Error::Io { .. })
        ));
        assert!(
            read_binding(&version_dir).await.unwrap().is_some(),
            "清理前期步骤失败时不得先删掉 pack-sync-signed.json"
        );
        assert!(
            version_dir.join("mods/pack-a.jar").is_file(),
            "绑定仍在位时应安全回滚已停用 Mod"
        );
        assert!(!version_dir.join("mods/pack-a.jar.disabled").exists());
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_retry_after_seen_lock_still_disables_all_managed_mods() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), "http://127.0.0.1:1");
        let version_dir = dir.path().join("game/versions/退订重试");
        std::fs::create_dir_all(version_dir.join("mods")).unwrap();
        write_minimal_instance_json(&version_dir, "退订重试");
        VersionSettingsStore::for_version_dir(&version_dir)
            .save(&VersionSettings {
                isolation: IsolationOverride::Enabled,
                ..VersionSettings::default()
            })
            .await
            .unwrap();
        std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack-a").unwrap();
        std::fs::write(version_dir.join("mods/pack-b.jar"), b"pack-b").unwrap();
        save_state(&version_dir, &sample_ledger(&["pack-a.jar", "pack-b.jar"]))
            .await
            .unwrap();

        let key = generate_key("pass").unwrap();
        let url = Url::parse("https://pack.example/manifest.json").unwrap();
        let (bytes, sig) = sign_manifest_json(
            &url,
            &key,
            "pass",
            &sample_payload("https://pack.example", "重试服", 1),
        );
        let signed = open_signed_manifest(&bytes, &sig, &key.public, &url).unwrap();
        write_seen(&version_dir, &signed).await.unwrap();
        write_binding(
            &version_dir,
            &SignedBinding {
                schema: BINDING_SCHEMA,
                manifest_url: url.to_string(),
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
                checked_at_ms: None,
            },
        )
        .await
        .unwrap();

        // 1. 独占锁住 pack-sync-signed/seen.json，使首次退订在删除缓存目录阶段失败。
        let seen_path = meta_dir(&version_dir)
            .join(super::super::SIGNED_DIR)
            .join(super::super::SEEN_MANIFEST_FILE);
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&seen_path)
            .unwrap();
        let err = facade
            .unsubscribe_signed("退订重试", true)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::Base(petalfall_base::Error::Io { .. })
        ));
        // 提交点与账本必须全部完好，Mod 已被回滚恢复为启用态。
        assert!(read_binding(&version_dir).await.unwrap().is_some());
        assert!(load_state(&version_dir).await.unwrap().is_some());
        assert!(version_dir.join("mods/pack-a.jar").is_file());
        assert!(version_dir.join("mods/pack-b.jar").is_file());

        // 2. 释放文件锁后重试退订：仍能读到账本，全部受管 Mod 必须停用为 .disabled 且绑定/账本清空。
        drop(lock);
        facade.unsubscribe_signed("退订重试", true).await.unwrap();
        assert!(read_binding(&version_dir).await.unwrap().is_none());
        assert!(load_state(&version_dir).await.unwrap().is_none());
        assert!(!version_dir.join("mods/pack-a.jar").exists());
        assert!(!version_dir.join("mods/pack-b.jar").exists());
        assert!(version_dir.join("mods/pack-a.jar.disabled").is_file());
        assert!(version_dir.join("mods/pack-b.jar.disabled").is_file());
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_does_not_reenable_mods_when_state_removal_fails_after_commit() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), "http://127.0.0.1:1");
        let version_dir = dir.path().join("game/versions/退订提交后失败");
        std::fs::create_dir_all(version_dir.join("mods")).unwrap();
        write_minimal_instance_json(&version_dir, "退订提交后失败");
        VersionSettingsStore::for_version_dir(&version_dir)
            .save(&VersionSettings {
                isolation: IsolationOverride::Enabled,
                ..VersionSettings::default()
            })
            .await
            .unwrap();
        std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack-a").unwrap();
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
                checked_at_ms: None,
            },
        )
        .await
        .unwrap();

        // 以 FILE_SHARE_READ (1) 而不含 FILE_SHARE_DELETE 打开 sync-state.json：
        // 允许退订前期正常读取账本并停用 Mod，但令提交点 pack-sync-signed.json 删完之后删除 sync-state.json 失败；
        // 此时绑定已不存在，绝不允许回滚重新启用已停用 Mod。
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(meta_dir(&version_dir).join(SYNC_STATE_FILE))
            .unwrap();
        let err = facade
            .unsubscribe_signed("退订提交后失败", true)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::Base(petalfall_base::Error::Io { .. })
        ));
        assert!(read_binding(&version_dir).await.unwrap().is_none());
        assert!(!version_dir.join("mods/pack-a.jar").exists());
        assert!(
            version_dir.join("mods/pack-a.jar.disabled").is_file(),
            "提交点已删时绝不可回滚重新启用已停用的受管 Mod"
        );
    }

    fn sha256_hex_bytes(data: &[u8]) -> String {
        let digest = Sha256::digest(data);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    fn sha1_hex_bytes(data: &[u8]) -> String {
        use sha1::{Digest as _, Sha1};
        let digest = Sha1::digest(data);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    fn sha512_hex_bytes(data: &[u8]) -> String {
        use sha2::Sha512;
        let digest = Sha512::digest(data);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    async fn mount_minimal_vanilla(server: &MockServer, mc: &str) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/mc/version_manifest_v2.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"{mc}","snapshot":"{mc}"}},
                    "versions":[{{"id":"{mc}","type":"release","url":"{base}/mc/{mc}.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/mc/{mc}.json")))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"{mc}","type":"release","mainClass":"net.minecraft.client.main.Main"}}"#
            )))
            .mount(server)
            .await;
    }

    // 检查与更新的 future 都很大，未优化构建下一起内联进全链路测试会撑爆测试线程的栈，所以放到堆上。
    async fn launch_gate(facade: &Petalfall, id: &str) -> crate::pack_gate::PackGateVerdict {
        use crate::pack_gate::{GateInputs, GateMode};
        use crate::revocation::SwitchState;

        let switches = SwitchState::default();
        let inputs = GateInputs {
            revocations: None,
            switches: &switches,
            cached_latest: None,
            platform_unreachable: None,
        };
        Box::pin(facade.pack_gate(id, GateMode::Full, inputs))
            .await
            .unwrap()
            .verdict
    }

    async fn apply_gate_update(facade: &Petalfall, id: &str, version_id: &str, digest: String) {
        use crate::pack_sync::model::{PlanChoices, UpdateRequest};

        let target = Box::pin(facade.begin_modpack_update(id, version_id))
            .await
            .unwrap();
        let request = UpdateRequest {
            digest,
            choices: PlanChoices::default(),
            confirmed: Vec::new(),
        };
        Box::pin(facade.update_modpack(id, target, &request, "task-gate-update", None))
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_signed_subscribe_initial_align_gate_update_and_rollback_full_chain() {
        use crate::pack_gate::{GateInputs, GateMode, PackGateVerdict, SignedConfirmReason};
        use crate::pack_signed::ReleaseStamp;
        use crate::pack_sync::model::{PlanChoices, UpdateRequest};
        use crate::revocation::SwitchState;

        let server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        mount_minimal_vanilla(&server, "1.21.1").await;

        let key = generate_key("pass").unwrap();
        let manifest_url = Url::parse(&format!("{}/pack/manifest.json", server.uri())).unwrap();

        let mod_v1 = b"managed-mod-v1-content";
        let mod_v1_sha256 = sha256_hex_bytes(mod_v1);
        let mod_v1_sha1 = sha1_hex_bytes(mod_v1);
        let shader_v1 = b"optional-shader-v1";
        let shader_v1_sha256 = sha256_hex_bytes(shader_v1);
        let extra_v1 = b"unselected-group-file";
        let extra_v1_sha256 = sha256_hex_bytes(extra_v1);

        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{mod_v1_sha256}",
                &mod_v1_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v1.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{shader_v1_sha256}",
                &shader_v1_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(shader_v1.to_vec()))
            .mount(&server)
            .await;

        let payload_v1 = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "e2e-pack", "name": "全链路测试服" },
            "release": { "epoch": 1, "serial": 1, "version": "1.0.1" },
            "game": { "minecraft": "1.21.1" },
            "recommended": { "memory_mb": 4096, "java_major": 21 },
            "files_base": format!("{}/files/", server.uri()),
            "groups": [
                { "id": "shaders", "name": "光影", "default": true },
                { "id": "audio", "name": "音效", "default": false }
            ],
            "files": [
                {
                    "path": "mods/core.jar",
                    "sha256": mod_v1_sha256,
                    "sha1": mod_v1_sha1,
                    "size": mod_v1.len()
                },
                {
                    "path": "shaderpacks/glow.zip",
                    "sha256": shader_v1_sha256,
                    "size": shader_v1.len(),
                    "group": "shaders"
                },
                {
                    "path": "resourcepacks/audio.zip",
                    "sha256": extra_v1_sha256,
                    "size": extra_v1.len(),
                    "group": "audio"
                }
            ]
        });
        let (bytes_v1, sig_v1) = sign_manifest_json(&manifest_url, &key, "pass", &payload_v1);
        mount_signed_manifest(&server, "/pack/manifest.json", bytes_v1.clone(), sig_v1).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri())
            .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
        let link = super::super::link::subscription_link(&manifest_url, &key.public);

        let preview = facade
            .preview_signed_subscription_with(&link, &no_revocation)
            .await
            .unwrap();
        let prepared = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link,
                    digest: preview.digest,
                    name: Some("全链路实例".into()),
                    groups: vec!["shaders".into()],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = facade
            .execute_signed_subscription(prepared, None, "task-e2e-sub", Some(&tx))
            .await
            .unwrap();
        drop(tx);

        // 校验首次订阅完整步骤表按序递增（原版 4 步 + 对齐 3 步）。
        let expected_plan = signed_subscribe_phases(None);
        let mut phases = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let CoreEvent::Phase { plan, index } = ev {
                assert_eq!(plan, expected_plan);
                phases.push(index);
            }
        }
        assert_eq!(phases, (0..expected_plan.len()).collect::<Vec<_>>());

        // 校验文件落盘、sync-state.json 与 binding.applied、未写 modpack.json、状态为 Ok。
        let version_dir = outcome.version_dir;
        assert_eq!(
            std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
            mod_v1
        );
        assert_eq!(
            std::fs::read(version_dir.join("shaderpacks/glow.zip")).unwrap(),
            shader_v1
        );
        assert!(!version_dir.join("resourcepacks/audio.zip").exists());
        assert!(read_instance_modpack(&version_dir).await.unwrap().is_none());

        let ledger = load_state(&version_dir)
            .await
            .unwrap()
            .expect("首次对齐应落盘 sync-state.json");
        assert_eq!(
            ledger.pack.version.as_ref().map(|v| v.version_id.as_str()),
            Some("signed-1-1")
        );
        assert_eq!(ledger.files.len(), 2);

        let binding = read_binding(&version_dir).await.unwrap().unwrap();
        assert_eq!(
            binding.applied,
            Some(ReleaseStamp {
                epoch: 1,
                serial: 1
            })
        );
        let status = facade
            .get_signed_status_with("全链路实例", &no_revocation)
            .await
            .unwrap()
            .expect("应读取到签名状态");
        assert_eq!(status.state, SignedState::Ok);
        assert_eq!(status.applied_serial, Some(1));
        assert_eq!(status.seen_serial, Some(1));
        assert_eq!(status.checked_at, None, "订阅后还没检查过");

        // 改选可选组：服主没发新版，下一次启动前检查也照已应用的这一版补下音效、移走光影，落地后不再重复。
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{extra_v1_sha256}",
                &extra_v1_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(extra_v1.to_vec()))
            .mount(&server)
            .await;
        let picked = facade
            .set_signed_groups_with("全链路实例", &["audio".into()], &no_revocation)
            .await
            .unwrap();
        assert_eq!(picked.state, SignedState::GroupsPending);
        match launch_gate(&facade, "全链路实例").await {
            PackGateVerdict::Update {
                version_id,
                plan_digest,
                ..
            } => {
                assert_eq!(version_id, "signed-1-1");
                apply_gate_update(&facade, "全链路实例", &version_id, plan_digest).await;
            }
            other => panic!("自动模式改选可选组应直接更新，实际为 {other:?}"),
        }
        assert_eq!(
            std::fs::read(version_dir.join("resourcepacks/audio.zip")).unwrap(),
            extra_v1
        );
        assert!(!version_dir.join("shaderpacks/glow.zip").exists());
        let settled = facade
            .get_signed_status_with("全链路实例", &no_revocation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(settled.state, SignedState::Ok);
        assert_eq!(settled.selected_groups, vec!["audio"]);
        let again = launch_gate(&facade, "全链路实例").await;
        assert!(
            matches!(again, PackGateVerdict::Proceed { .. }),
            "改选已落地应直接放行，实际为 {again:?}"
        );

        // 先问模式给出的是改选可选组这条理由，不说发现新版本。
        facade
            .set_signed_mode_with("全链路实例", SignedMode::Ask, &no_revocation)
            .await
            .unwrap();
        facade
            .set_signed_groups_with("全链路实例", &["shaders".into()], &no_revocation)
            .await
            .unwrap();
        match launch_gate(&facade, "全链路实例").await {
            PackGateVerdict::Confirm {
                version_id,
                plan_digest,
                reasons,
                signed: Some(check),
                ..
            } => {
                assert!(reasons.is_empty(), "{reasons:?}");
                assert_eq!(
                    check.confirm,
                    vec![SignedConfirmReason::GroupsChanged {
                        added: vec!["光影".into()],
                        removed: vec!["音效".into()],
                    }]
                );
                apply_gate_update(&facade, "全链路实例", &version_id, plan_digest).await;
            }
            other => panic!("先问模式改选可选组应先确认，实际为 {other:?}"),
        }
        assert_eq!(
            std::fs::read(version_dir.join("shaderpacks/glow.zip")).unwrap(),
            shader_v1
        );
        assert!(!version_dir.join("resourcepacks/audio.zip").exists());
        let back_to_auto = facade
            .set_signed_mode_with("全链路实例", SignedMode::Auto, &no_revocation)
            .await
            .unwrap();
        assert_eq!(back_to_auto.state, SignedState::Ok);

        // 挂载第 2 版清单（替换 core.jar 并新增 helper.jar），经 pack_gate -> update_modpack -> rollback_modpack。
        server.reset().await;
        let mod_v2 = b"managed-mod-v2-upgraded";
        let mod_v2_sha256 = sha256_hex_bytes(mod_v2);
        let helper_v2 = b"helper-mod-v2-added";
        let helper_v2_sha256 = sha256_hex_bytes(helper_v2);
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{mod_v2_sha256}",
                &mod_v2_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v2.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{helper_v2_sha256}",
                &helper_v2_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(helper_v2.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{shader_v1_sha256}",
                &shader_v1_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(shader_v1.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{extra_v1_sha256}",
                &extra_v1_sha256[..2]
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(extra_v1.to_vec()))
            .mount(&server)
            .await;

        let payload_v2 = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "e2e-pack", "name": "全链路测试服" },
            "release": {
                "epoch": 1,
                "serial": 2,
                "version": "1.0.2",
                "notes": "新增 helper\n\n修复进服崩溃"
            },
            "game": { "minecraft": "1.21.1" },
            "recommended": { "memory_mb": 6144, "java_major": 21 },
            "files_base": format!("{}/files/", server.uri()),
            "groups": [
                { "id": "shaders", "name": "光影", "default": true },
                { "id": "audio", "name": "音效", "default": false }
            ],
            "files": [
                {
                    "path": "mods/core.jar",
                    "sha256": mod_v2_sha256,
                    "size": mod_v2.len()
                },
                {
                    "path": "mods/helper.jar",
                    "sha256": helper_v2_sha256,
                    "size": helper_v2.len()
                },
                {
                    "path": "shaderpacks/glow.zip",
                    "sha256": shader_v1_sha256,
                    "size": shader_v1.len(),
                    "group": "shaders"
                },
                {
                    "path": "resourcepacks/audio.zip",
                    "sha256": extra_v1_sha256,
                    "size": extra_v1.len(),
                    "group": "audio"
                }
            ]
        });
        let (bytes_v2, sig_v2) = sign_manifest_json(&manifest_url, &key, "pass", &payload_v2);
        mount_signed_manifest(&server, "/pack/manifest.json", bytes_v2, sig_v2).await;

        let switches = SwitchState::default();
        let gate = facade
            .pack_gate(
                "全链路实例",
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: &switches,
                    cached_latest: None,
                    platform_unreachable: None,
                },
            )
            .await
            .unwrap();
        let notes_v2 = Some("新增 helper\n\n修复进服崩溃".to_owned());
        let (target_version_id, plan_digest) = match gate.verdict {
            PackGateVerdict::Update {
                version_id,
                plan_digest,
                signed: Some(check),
                ..
            } => {
                assert_eq!(
                    check.update_notes, notes_v2,
                    "启动前检查要带上这一版的更新说明"
                );
                (version_id, plan_digest)
            }
            other => panic!("自动模式常规升级应返回 Update，实际为 {other:?}"),
        };
        assert_eq!(target_version_id, "signed-1-2");
        let status_pending = facade
            .get_signed_status_with("全链路实例", &no_revocation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status_pending.state, SignedState::UpdateAvailable);
        assert_eq!(status_pending.update_notes, notes_v2);

        let target = facade
            .begin_modpack_update("全链路实例", &target_version_id)
            .await
            .unwrap();
        let update_outcome = facade
            .update_modpack(
                "全链路实例",
                target,
                &UpdateRequest {
                    digest: plan_digest,
                    choices: PlanChoices::default(),
                    confirmed: Vec::new(),
                },
                "task-e2e-update",
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
            mod_v2
        );
        assert_eq!(
            std::fs::read(version_dir.join("mods/helper.jar")).unwrap(),
            helper_v2
        );
        assert!(!update_outcome.backup_ids.is_empty());
        let history = crate::pack_sync::store::load_history(&version_dir)
            .await
            .unwrap();
        assert_eq!(history.entries.last().unwrap().update_notes, notes_v2);

        // 更新之后反复改选可选组：每次都照第 2 版重新对齐，不占掉回到第 1 版要用的那份备份。
        for groups in [
            vec!["shaders".to_owned(), "audio".into()],
            vec!["shaders".into()],
            vec!["shaders".into(), "audio".into()],
        ] {
            facade
                .set_signed_groups_with("全链路实例", &groups, &no_revocation)
                .await
                .unwrap();
            match launch_gate(&facade, "全链路实例").await {
                PackGateVerdict::Update {
                    version_id,
                    plan_digest,
                    signed: Some(check),
                    ..
                } => {
                    assert_eq!(check.update_notes, None, "照已应用的版本重新对齐不是新版本");
                    apply_gate_update(&facade, "全链路实例", &version_id, plan_digest).await
                }
                other => panic!("自动模式改选可选组应直接更新，实际为 {other:?}"),
            }
        }
        assert!(version_dir.join("resourcepacks/audio.zip").exists());

        let status_v2 = facade
            .get_signed_status_with("全链路实例", &no_revocation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status_v2.state, SignedState::Ok);
        assert_eq!(status_v2.applied_serial, Some(2));
        assert_eq!(status_v2.update_notes, None, "已应用的版本不再显示更新说明");
        let checked_at = status_v2
            .checked_at
            .expect("取到清单的那次检查应记下时刻，更新落地后仍在");

        // 回到上一版（serial 1），应恢复 v1 文件、移除 helper.jar 与更新之后才选上的音效，并暂停自动更新。
        let pack_backup_id = update_outcome.backup_ids[0].clone();
        facade
            .rollback_modpack("全链路实例", &pack_backup_id, false, "task-e2e-rb", None)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
            mod_v1
        );
        assert!(!version_dir.join("mods/helper.jar").exists());
        assert!(!version_dir.join("resourcepacks/audio.zip").exists());

        let status_after_rb = facade
            .get_signed_status_with("全链路实例", &no_revocation)
            .await
            .unwrap()
            .unwrap();
        assert!(status_after_rb.paused);
        assert_eq!(status_after_rb.state, SignedState::Paused);
        assert_eq!(status_after_rb.applied_serial, Some(1));

        let (server_ref, facade_ref, switches_ref) = (&server, &facade, &switches);
        let manifest_requests = move || async move {
            server_ref
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|req| req.url.path() == "/pack/manifest.json")
                .count()
        };
        let gate_full = move || async move {
            facade_ref
                .pack_gate(
                    "全链路实例",
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: switches_ref,
                        cached_latest: None,
                        platform_unreachable: None,
                    },
                )
                .await
                .unwrap()
        };

        // 暂停期间启动前检查不取清单，直接放行，检查时刻不动。
        let fetched_before = manifest_requests().await;
        let paused_gate = gate_full().await;
        assert!(
            matches!(paused_gate.verdict, PackGateVerdict::Proceed { .. }),
            "暂停期间应直接放行，实际为 {:?}",
            paused_gate.verdict
        );
        assert_eq!(manifest_requests().await, fetched_before);
        assert_eq!(
            read_binding(&version_dir)
                .await
                .unwrap()
                .unwrap()
                .checked_at_ms,
            Some(checked_at)
        );

        // 只切到「每次先问」不算恢复，暂停保留。
        let asked = facade
            .set_signed_mode_with("全链路实例", SignedMode::Ask, &no_revocation)
            .await
            .unwrap();
        assert_eq!(asked.mode, SignedMode::Ask);
        assert!(asked.paused);
        assert_eq!(asked.state, SignedState::Paused);

        // 先问模式下恢复：只清暂停，模式仍是先问，随后的检查取清单并先确认第 2 版。
        let resumed = facade
            .resume_signed_updates_with("全链路实例", &no_revocation)
            .await
            .unwrap();
        assert_eq!(resumed.mode, SignedMode::Ask);
        assert!(!resumed.paused);
        assert_eq!(resumed.state, SignedState::UpdateAvailable);
        match launch_gate(&facade, "全链路实例").await {
            PackGateVerdict::Confirm {
                version_id,
                signed: Some(check),
                ..
            } => {
                assert_eq!(version_id, "signed-1-2");
                assert_eq!(
                    check.confirm,
                    vec![SignedConfirmReason::AskMode {
                        serial: 2,
                        version: Some("1.0.2".into()),
                    }]
                );
            }
            other => panic!("先问模式恢复更新后应先确认第 2 版，实际为 {other:?}"),
        }

        // 暂停时切到「自动更新」同样清掉暂停，随后的检查给出第 2 版。
        let mut repaused = read_binding(&version_dir).await.unwrap().unwrap();
        repaused.paused = true;
        write_binding(&version_dir, &repaused).await.unwrap();
        let fetched_before = manifest_requests().await;
        let resumed = facade
            .set_signed_mode_with("全链路实例", SignedMode::Auto, &no_revocation)
            .await
            .unwrap();
        assert_eq!(resumed.mode, SignedMode::Auto);
        assert!(!resumed.paused);
        assert_eq!(resumed.state, SignedState::UpdateAvailable);
        assert!(!read_binding(&version_dir).await.unwrap().unwrap().paused);

        let resumed_gate = gate_full().await;
        assert!(manifest_requests().await > fetched_before);
        match resumed_gate.verdict {
            PackGateVerdict::Update { version_id, .. } => assert_eq!(version_id, "signed-1-2"),
            other => panic!("切到自动更新后应重新给出第 2 版，实际为 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_signed_subscribe_empty_files_writes_sync_state_and_status_ok() {
        use crate::pack_signed::ReleaseStamp;

        let server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        mount_minimal_vanilla(&server, "1.21.1").await;

        let key = generate_key("pass").unwrap();
        let manifest_url = Url::parse(&format!("{}/empty/manifest.json", server.uri())).unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "empty-pack", "name": "空文件测试服" },
            "release": { "epoch": 1, "serial": 1, "version": "1.0.0" },
            "game": { "minecraft": "1.21.1" },
            "files": []
        });
        let (bytes, sig) = sign_manifest_json(&manifest_url, &key, "pass", &payload);
        mount_signed_manifest(&server, "/empty/manifest.json", bytes, sig).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri())
            .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
        let link = super::super::link::subscription_link(&manifest_url, &key.public);

        let preview = facade
            .preview_signed_subscription_with(&link, &no_revocation)
            .await
            .unwrap();
        let prepared = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link,
                    digest: preview.digest,
                    name: Some("空清单实例".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();

        let outcome = facade
            .execute_signed_subscription(prepared, None, "task-empty-sub", None)
            .await
            .unwrap();
        let ledger = load_state(&outcome.version_dir)
            .await
            .unwrap()
            .expect("空文件清单首次对齐也必须生成 sync-state.json");
        assert!(ledger.files.is_empty());
        assert_eq!(
            ledger.pack.version.as_ref().map(|v| v.version_id.as_str()),
            Some("signed-1-1")
        );
        let binding = read_binding(&outcome.version_dir).await.unwrap().unwrap();
        assert_eq!(
            binding.applied,
            Some(ReleaseStamp {
                epoch: 1,
                serial: 1
            })
        );
        let status = facade
            .get_signed_status_with("空清单实例", &no_revocation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status.state, SignedState::Ok);
        assert_eq!(status.applied_serial, Some(1));
    }

    /// 首次订阅在下载这一步没成（有一个文件下不到）：半成品实例照常删掉，已下好的文件留进重试位。再订阅时先取回，
    /// 核对得上就不再下载，只补没下完的那一个。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retrying_a_failed_first_subscription_reuses_the_downloaded_files() {
        let server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        mount_minimal_vanilla(&server, "1.21.1").await;

        let key = generate_key("pass").unwrap();
        let manifest_url = Url::parse(&format!("{}/retry/manifest.json", server.uri())).unwrap();
        let (core, late) = (&b"core-mod-content"[..], &b"late-mod-content"[..]);
        let (core_sha256, late_sha256) = (sha256_hex_bytes(core), sha256_hex_bytes(late));
        let core_route = format!("/files/{}/{core_sha256}", &core_sha256[..2]);
        let late_route = format!("/files/{}/{late_sha256}", &late_sha256[..2]);
        // late 先不挂：假服务器回 404，这一个文件下不到。
        Mock::given(method("GET"))
            .and(path(core_route.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(core.to_vec()))
            .mount(&server)
            .await;
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "retry-pack", "name": "续下测试服" },
            "release": { "epoch": 1, "serial": 1, "version": "1.0.0" },
            "game": { "minecraft": "1.21.1" },
            "files_base": format!("{}/files/", server.uri()),
            "files": [
                { "path": "mods/core.jar", "sha256": core_sha256, "size": core.len() },
                { "path": "mods/late.jar", "sha256": late_sha256, "size": late.len() }
            ]
        });
        let (bytes, sig) = sign_manifest_json(&manifest_url, &key, "pass", &payload);
        mount_signed_manifest(&server, "/retry/manifest.json", bytes, sig).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri())
            .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
        let link = super::super::link::subscription_link(&manifest_url, &key.public);
        let subscribe = || async {
            let preview = facade
                .preview_signed_subscription_with(&link, &no_revocation)
                .await
                .unwrap();
            let prepared = facade
                .prepare_signed_subscription_with(
                    &SubscribeSignedRequest {
                        link: link.clone(),
                        digest: preview.digest,
                        name: Some("续下实例".into()),
                        groups: vec![],
                        pin_servers: vec![],
                        mode: SignedMode::Auto,
                    },
                    &no_revocation,
                )
                .await
                .unwrap();
            Box::pin(facade.execute_signed_subscription(prepared, None, "task-retry-sub", None))
                .await
        };
        let fetched = |route: String| {
            let server = &server;
            async move {
                server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .filter(|request| request.url.path() == route)
                    .count()
            }
        };

        let err = subscribe().await.unwrap_err();
        assert!(matches!(err, CoreError::Download(_)), "{err:?}");
        let version_dir = facade.game_dir().join("versions").join("续下实例");
        assert!(!version_dir.exists(), "半成品实例照常删掉");
        let slots = dir.path().join("data").join("cache").join("modpacks");
        let kept: Vec<String> = std::fs::read_dir(&slots)
            .unwrap()
            .flat_map(|slot| std::fs::read_dir(slot.unwrap().path()).unwrap())
            .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept, vec![format!("sha256-{core_sha256}")]);

        Mock::given(method("GET"))
            .and(path(late_route.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(late.to_vec()))
            .mount(&server)
            .await;
        let outcome = subscribe().await.unwrap();

        assert_eq!(
            std::fs::read(outcome.version_dir.join("mods/core.jar")).unwrap(),
            core
        );
        assert_eq!(
            std::fs::read(outcome.version_dir.join("mods/late.jar")).unwrap(),
            late
        );
        assert_eq!(fetched(core_route).await, 1, "取回的 core 没有再下");
        assert_eq!(fetched(late_route).await, 2);
        assert_eq!(
            std::fs::read_dir(&slots).unwrap().count(),
            0,
            "取空的重试位删掉"
        );
    }

    /// 声明了 tacz@1 的清单：预览把服主自己提供的枪包算进文件数与字节数，但不逐个列名；订阅后枪包原样落在实例的
    /// tacz/ 下、记成受管；启动前检查对同一版放行，服主换了枪包时给出更新。枪包以压缩包头开头，签名文件照样放。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tacz_gun_packs_subscribe_as_managed_files_and_update_at_launch() {
        use crate::pack_gate::{GateInputs, GateMode, PackGateVerdict, SignedCheck};
        use crate::revocation::SwitchState;

        const GUN_PACK: &str = "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip";

        let server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        mount_minimal_vanilla(&server, "1.21.1").await;
        let key = generate_key("pass").unwrap();
        let manifest_url = Url::parse(&format!("{}/tacz/manifest.json", server.uri())).unwrap();

        let jar = b"server-core-jar".as_slice();
        let gun_v1 = b"PK\x03\x04gun-pack-v1".as_slice();
        let file = |path: &str, bytes: &[u8]| {
            json!({
                "path": path,
                "sha256": sha256_hex_bytes(bytes),
                "size": bytes.len()
            })
        };
        let payload = |serial: u64, gun: &[u8]| {
            json!({
                "format": "petalfall-sync",
                "requires": ["sync@1", "tacz@1"],
                "pack": { "id": "tacz-pack", "name": "枪包测试服" },
                "release": { "epoch": 1, "serial": serial, "version": format!("1.0.{serial}") },
                "game": { "minecraft": "1.21.1" },
                "files_base": format!("{}/files/", server.uri()),
                "files": [file("mods/server-core.jar", jar), file(GUN_PACK, gun)]
            })
        };
        for bytes in [jar, gun_v1] {
            let sha256 = sha256_hex_bytes(bytes);
            Mock::given(method("GET"))
                .and(path(format!("/files/{}/{sha256}", &sha256[..2])))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
                .mount(&server)
                .await;
        }
        let (bytes_v1, sig_v1) =
            sign_manifest_json(&manifest_url, &key, "pass", &payload(1, gun_v1));
        mount_signed_manifest(&server, "/tacz/manifest.json", bytes_v1, sig_v1).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri())
            .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
        let link = super::super::link::subscription_link(&manifest_url, &key.public);

        let preview = facade
            .preview_signed_subscription_with(&link, &no_revocation)
            .await
            .unwrap();
        assert_eq!(preview.platform_files.count, 0);
        assert_eq!(preview.owner_files.count, 2);
        assert_eq!(preview.owner_files.bytes, (jar.len() + gun_v1.len()) as u64);
        assert_eq!(
            preview
                .owner_files
                .jars
                .iter()
                .map(|listed| listed.path.as_str())
                .collect::<Vec<_>>(),
            vec!["mods/server-core.jar"]
        );

        let prepared = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link,
                    digest: preview.digest,
                    name: Some("枪包实例".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();
        let version_dir = facade
            .execute_signed_subscription(prepared, None, "task-tacz-sub", None)
            .await
            .unwrap()
            .version_dir;
        assert_eq!(std::fs::read(version_dir.join(GUN_PACK)).unwrap(), gun_v1);
        let ledger = load_state(&version_dir).await.unwrap().unwrap();
        let recorded = ledger
            .files
            .iter()
            .find(|file| file.path == GUN_PACK)
            .expect("枪包应记进账本");
        assert_eq!(recorded.policy, Lenient::Known(FilePolicy::Managed));
        assert_eq!(recorded.provenance, Lenient::Known(Provenance::Bundled));

        let switches = SwitchState::default();
        let (facade_ref, switches_ref) = (&facade, &switches);
        let gate = move || async move {
            facade_ref
                .pack_gate(
                    "枪包实例",
                    GateMode::Full,
                    GateInputs {
                        revocations: None,
                        switches: switches_ref,
                        cached_latest: None,
                        platform_unreachable: None,
                    },
                )
                .await
                .unwrap()
                .verdict
        };
        // 取到了清单、比过版本才放行，不是连不上时的放行。
        assert_eq!(
            gate().await,
            PackGateVerdict::Proceed {
                notice: None,
                signed: Some(SignedCheck::default()),
            }
        );

        let gun_v2 = b"PK\x03\x04gun-pack-v2".as_slice();
        let (bytes_v2, sig_v2) =
            sign_manifest_json(&manifest_url, &key, "pass", &payload(2, gun_v2));
        server.reset().await;
        mount_signed_manifest(&server, "/tacz/manifest.json", bytes_v2, sig_v2).await;
        match gate().await {
            PackGateVerdict::Update { version_id, .. } => assert_eq!(version_id, "signed-1-2"),
            other => panic!("服主换了枪包应给出更新，实际为 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn initial_subscribe_revoked_file_and_host_refusal_clean_up_instance_dir() {
        use crate::revocation::{RevocationList, RevokedHash};

        let server = MockServer::start().await;
        let modrinth = MockServer::start().await;
        mount_minimal_vanilla(&server, "1.21.1").await;

        let key = generate_key("pass").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &modrinth.uri())
            .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));

        // 场景 1：清单声明的 sha1 命中文件级吊销列表 -> 下载前即阻断并清理半成品目录。
        let bad_bytes = b"revoked-declared-mod-bytes";
        let bad_sha256 = sha256_hex_bytes(bad_bytes);
        let bad_sha1 = sha1_hex_bytes(bad_bytes);
        let url_declared = Url::parse(&format!("{}/rev1/manifest.json", server.uri())).unwrap();
        let payload_declared = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "rev-pack-1", "name": "吊销文件服一" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "files_base": format!("{}/files/", server.uri()),
            "files": [{
                "path": "mods/bad.jar",
                "sha256": bad_sha256,
                "sha1": bad_sha1,
                "size": bad_bytes.len()
            }]
        });
        let (b1, s1) = sign_manifest_json(&url_declared, &key, "pass", &payload_declared);
        mount_signed_manifest(&server, "/rev1/manifest.json", b1, s1).await;

        let rev_list = RevocationList {
            serial: 1,
            issued_at: "2026-01-01T00:00:00Z".into(),
            projects: vec![],
            versions: vec![],
            hashes: vec![RevokedHash {
                sha1: Some(bad_sha1.clone()),
                sha512: None,
            }],
            signer_keys: vec![],
            switches: vec![],
        };

        let link1 = super::super::link::subscription_link(&url_declared, &key.public);
        let preview1 = facade
            .preview_signed_subscription_with(&link1, &no_revocation)
            .await
            .unwrap();
        let prepared1 = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link: link1,
                    digest: preview1.digest,
                    name: Some("吊销清理一".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();
        let err1 = facade
            .execute_signed_subscription(prepared1, Some(&rev_list), "task-rev-1", None)
            .await
            .unwrap_err();
        assert!(matches!(err1, CoreError::PackRevoked { scope: "file", .. }));
        assert!(
            !facade.game_dir().join("versions/吊销清理一").exists(),
            "命中文件级吊销后应清理半成品实例目录"
        );

        // 场景 2：清单省略 sha1，但实际下载到暂存区后实算 sha1 命中文件级吊销 -> 落地前阻断并清理目录。
        Mock::given(method("GET"))
            .and(path(format!("/files/{}/{bad_sha256}", &bad_sha256[..2])))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bad_bytes.to_vec()))
            .mount(&server)
            .await;
        let url_undeclared = Url::parse(&format!("{}/rev2/manifest.json", server.uri())).unwrap();
        let payload_undeclared = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "rev-pack-2", "name": "吊销文件服二" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "files_base": format!("{}/files/", server.uri()),
            "files": [{
                "path": "mods/hidden-bad.jar",
                "sha256": bad_sha256,
                "size": bad_bytes.len()
            }]
        });
        let (b2, s2) = sign_manifest_json(&url_undeclared, &key, "pass", &payload_undeclared);
        mount_signed_manifest(&server, "/rev2/manifest.json", b2, s2).await;

        let link2 = super::super::link::subscription_link(&url_undeclared, &key.public);
        let preview2 = facade
            .preview_signed_subscription_with(&link2, &no_revocation)
            .await
            .unwrap();
        let prepared2 = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link: link2,
                    digest: preview2.digest.clone(),
                    name: Some("吊销清理二".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();
        let err2 = facade
            .execute_signed_subscription(prepared2, Some(&rev_list), "task-rev-2", None)
            .await
            .unwrap_err();
        assert!(matches!(err2, CoreError::PackRevoked { scope: "file", .. }));
        assert!(
            !facade.game_dir().join("versions/吊销清理二").exists(),
            "暂存后命中文件级吊销应清理半成品实例目录"
        );

        // 场景 2b：吊销列表仅填写 sha512（sha1 为 None），暂存后实算 sha512 命中 -> 阻断并清理目录。
        let sha512_rev_list = RevocationList {
            serial: 2,
            issued_at: "2026-01-01T00:00:00Z".into(),
            projects: vec![],
            versions: vec![],
            hashes: vec![RevokedHash {
                sha1: None,
                sha512: Some(sha512_hex_bytes(bad_bytes)),
            }],
            signer_keys: vec![],
            switches: vec![],
        };
        let prepared_sha512 = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link: super::super::link::subscription_link(&url_undeclared, &key.public),
                    digest: preview2.digest,
                    name: Some("吊销清理三".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();
        let err_sha512 = facade
            .execute_signed_subscription(
                prepared_sha512,
                Some(&sha512_rev_list),
                "task-rev-sha512",
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_sha512,
            CoreError::PackRevoked { scope: "file", .. }
        ));
        assert!(
            !facade.game_dir().join("versions/吊销清理三").exists(),
            "仅含 sha512 的文件级吊销命中后应清理半成品实例目录"
        );

        // 场景 3：下载跳转至未确认主机触发 HostPolicy 拒收 -> 报 HostRefused 并清理半成品目录。
        let redir_bytes = b"redirected-file-content";
        let redir_sha256 = sha256_hex_bytes(redir_bytes);
        Mock::given(method("GET"))
            .and(path(format!(
                "/files/{}/{redir_sha256}",
                &redir_sha256[..2]
            )))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "https://unconfirmed-host.invalid/mod.jar"),
            )
            .mount(&server)
            .await;
        let url_host = Url::parse(&format!("{}/host/manifest.json", server.uri())).unwrap();
        let payload_host = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "host-pack", "name": "主机受限服" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "files_base": format!("{}/files/", server.uri()),
            "files": [{
                "path": "mods/redir.jar",
                "sha256": redir_sha256,
                "size": redir_bytes.len()
            }]
        });
        let (b3, s3) = sign_manifest_json(&url_host, &key, "pass", &payload_host);
        mount_signed_manifest(&server, "/host/manifest.json", b3, s3).await;

        let link3 = super::super::link::subscription_link(&url_host, &key.public);
        let preview3 = facade
            .preview_signed_subscription_with(&link3, &no_revocation)
            .await
            .unwrap();
        let prepared3 = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link: link3,
                    digest: preview3.digest,
                    name: Some("主机受限清理".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();
        let err3 = facade
            .execute_signed_subscription(prepared3, None, "task-host-refused", None)
            .await
            .unwrap_err();
        assert!(
            matches!(err3, CoreError::SignedSync(SignedSyncError::HostRefused(_))),
            "未确认跳转主机应报 HostRefused，实际为 {err3:?}"
        );
        assert!(
            !facade.game_dir().join("versions/主机受限清理").exists(),
            "命中主机策略拒收后应清理半成品实例目录"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn moved_to_status_and_groups_read_seen_via_confirmed_hosts_fallback() {
        use crate::pack_signed::ReleaseStamp;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), "http://127.0.0.1:1");
        let version_dir = dir.path().join("game/versions/迁址状态服");
        std::fs::create_dir_all(version_dir.join("mods")).unwrap();
        write_minimal_instance_json(&version_dir, "迁址状态服");

        let key = generate_key("pass").unwrap();
        let old_url = Url::parse("https://old-host.example/manifest.json").unwrap();
        let new_url = Url::parse("https://new-host.example/manifest.json").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "moved-pack", "name": "迁址测试服" },
            "release": { "epoch": 1, "serial": 5, "version": "1.0.5" },
            "game": { "minecraft": "1.21.1" },
            "files_base": "https://old-host.example/files/",
            "groups": [
                { "id": "shaders", "name": "光影", "default": true }
            ],
            "files": []
        });
        let (bytes, sig) = sign_manifest_json(&old_url, &key, "pass", &payload);
        let signed = open_signed_manifest(&bytes, &sig, &key.public, &old_url).unwrap();

        // 模拟迁址落定：binding.manifest_url 已切换至 new-host，confirmed_hosts 保留 old-host，
        // 磁盘上的 seen.json 仍为旧主机签发。
        write_binding(
            &version_dir,
            &SignedBinding {
                schema: BINDING_SCHEMA,
                manifest_url: new_url.to_string(),
                signer: key.public.as_base64().to_owned(),
                epoch: 1,
                next_key: None,
                backup_keys: vec![],
                mode: SignedMode::Auto,
                groups: vec![],
                known_groups: vec!["shaders".into()],
                confirmed_hosts: vec!["old-host.example".into()],
                allow_lan: false,
                paused: false,
                applied: Some(ReleaseStamp {
                    epoch: 1,
                    serial: 5,
                }),
                recommended_memory_mb: None,
                java_major: None,
                subscribed_at: 100,
                checked_at_ms: None,
            },
        )
        .await
        .unwrap();
        write_seen(&version_dir, &signed).await.unwrap();

        let status = facade
            .get_signed_status_with("迁址状态服", &no_revocation)
            .await
            .unwrap()
            .expect("迁址后应能通过 confirmed_hosts 兜底读取旧 seen");
        assert_eq!(status.seen_serial, Some(5));
        assert_eq!(status.groups.len(), 1);
        assert_eq!(status.groups[0].id, "shaders");

        let updated = facade
            .set_signed_groups_with("迁址状态服", &["shaders".to_owned()], &no_revocation)
            .await
            .unwrap();
        assert_eq!(updated.selected_groups, vec!["shaders".to_owned()]);
        assert_eq!(updated.seen_serial, Some(5));
    }
}
