//! 自托管签名整合包接入对齐引擎的来源适配（主机策略、期望状态构建与启动前检查）。
//!
//! 职责：
//! - 将已验签的 [`SignedManifest`] 按绑定选中的可选组、逐文件策略（`managed`/`soft`/`seed`）与来源判定结果
//!   转为对齐引擎的 [`DesiredState`]，使用 `Checksum::sha256` 与受控下载路由 [`FileFetch::Guarded`]；
//! - 计算新增的非平台主机（含 `moved_to` 新地址、http 不加密与局域网标记）及新出现的可选组；
//! - 驱动启动前签名档检查：维护者吊销拦截、离线策略（`launch` / `ask`）、过期/停服/迁址提示、背书换钥与
//!   防回滚判定、计划计算与确认理由汇总。

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use petalfall_base::minisign::SignerKey;
use petalfall_base::net_guard::{HostPolicy, is_lan_ip};
use petalfall_modpack::sync_manifest::{
    OfflinePolicy, ReleaseStamp, SIGNED_PLATFORM_HOSTS, SIGNED_REDIRECT_HOSTS, SignedManifest,
    SyncManifest, SyncManifestError, SyncPolicy,
};
use petalfall_modpack::{PackLoader, PackLoaderKind};
use reqwest::Url;

use super::classify::{FileSource, check_signed_manifest, host_policy_for};
use super::identity::{self, IdentityVerdict};
use super::{SignedBinding, SignedMode, SignedSyncError, read_seen, write_binding, write_seen};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_gate::{
    BlockCause, GateMode, GateResult, PackGateNotice, PackGateVerdict, SignedBlock, SignedCheck,
    SignedConfirmReason, SignedGameLine, SignedGroupInfo, SignedHostInfo, SignedHostRole,
    SignedNotice, SignerInfo,
};
use crate::pack_sync::disk;
use crate::pack_sync::hash::Checksum;
use crate::pack_sync::model::{
    DesiredFile, DesiredState, FileFetch, LineChange, PackFile, PackLine, PathKey, PlanChoices,
    PlanSummary, SignedDesired, VersionRef,
};
use crate::pack_sync::policy::FilePolicy;
use crate::pack_sync::store::{FileOrigin, SyncState, load_state};
use crate::revocation::{RevocationList, SwitchState};

/// 签名档版本 id 编码：`signed-<epoch>-<serial>`。
pub(crate) fn signed_version_id(stamp: &ReleaseStamp) -> String {
    format!("signed-{}-{}", stamp.epoch, stamp.serial)
}

/// 从签名档版本 id（`signed-<epoch>-<serial>`）解析单调戳。
pub(crate) fn parse_signed_version_id(version_id: &str) -> Option<ReleaseStamp> {
    let rest = version_id.strip_prefix("signed-")?;
    let (epoch_str, serial_str) = rest.split_once('-')?;
    let epoch = epoch_str.parse::<u64>().ok()?;
    let serial = serial_str.parse::<u64>().ok()?;
    (epoch > 0 && serial > 0).then_some(ReleaseStamp { epoch, serial })
}

/// 面向界面的版本称呼：优先 `release.version`，缺省按 `#<serial>`。
pub(crate) fn signed_version_label(manifest: &SyncManifest) -> String {
    manifest
        .release
        .version
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| format!("#{}", manifest.release.stamp.serial))
}

/// 判断主机名或 IP 字面量是否属于局域网地址。
pub(crate) fn is_lan_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return is_lan_ip(ip);
    }
    trimmed
        .trim_end_matches('.')
        .eq_ignore_ascii_case("localhost")
}

/// 判断 URL 主机是否为局域网地址。
pub(crate) fn is_lan_url(url: &Url) -> bool {
    url.host_str().is_some_and(is_lan_host)
}

/// 将清单的可选组汇总为带文件数与字节数的展示列表。
pub(crate) fn collect_groups(manifest: &SyncManifest) -> Vec<SignedGroupInfo> {
    manifest
        .groups
        .iter()
        .map(|group| {
            let mut files = 0usize;
            let mut bytes = 0u64;
            for file in &manifest.files {
                if file.group.as_deref() == Some(group.id.as_str()) {
                    files += 1;
                    bytes = bytes.saturating_add(file.size);
                }
            }
            SignedGroupInfo {
                id: group.id.clone(),
                name: group.name.clone(),
                summary: group.summary.clone(),
                default: group.default,
                files,
                bytes,
            }
        })
        .collect()
}

/// 返回本次清单中新出现（不在 `binding.known_groups` 内）的可选组。
pub(crate) fn detect_new_groups(
    binding: &SignedBinding,
    manifest: &SyncManifest,
) -> Vec<SignedGroupInfo> {
    let known: BTreeSet<&str> = binding.known_groups.iter().map(String::as_str).collect();
    collect_groups(manifest)
        .into_iter()
        .filter(|group| !known.contains(group.id.as_str()))
        .collect()
}

/// 计算本次对齐生效的已选可选组：沿用绑定已选且仍存在的组，新出现的组按其 `default` 决定是否勾选。
pub(crate) fn effective_selected_groups(
    binding: &SignedBinding,
    manifest: &SyncManifest,
) -> Vec<String> {
    let known: BTreeSet<&str> = binding.known_groups.iter().map(String::as_str).collect();
    let selected: BTreeSet<&str> = binding.groups.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for group in &manifest.groups {
        let include = if known.contains(group.id.as_str()) {
            selected.contains(group.id.as_str())
        } else {
            selected.contains(group.id.as_str()) || group.default
        };
        if include {
            out.push(group.id.clone());
        }
    }
    out
}

/// 判断主机是否属于编进程序的平台主机或跳转目标主机（无需玩家额外确认）。
fn is_builtin_platform_host(host: &str) -> bool {
    SIGNED_PLATFORM_HOSTS
        .iter()
        .chain(SIGNED_REDIRECT_HOSTS.iter())
        .any(|known| known.eq_ignore_ascii_case(host))
}

/// 列出本次清单中需要玩家确认的新主机（含 `moved_to` 迁址目标，以及未在 `confirmed_hosts`/平台主机/当前清单主机中的文件主机）。
pub(crate) fn detect_new_hosts(
    binding: &SignedBinding,
    manifest: &SyncManifest,
    manifest_url: &Url,
) -> Vec<SignedHostInfo> {
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    if let Some(host) = manifest_url.host_str() {
        allowed.insert(host.to_ascii_lowercase());
    }
    for host in &binding.confirmed_hosts {
        allowed.insert(host.to_ascii_lowercase());
    }

    let mut out = Vec::new();

    // 迁址目标一律当作新主机走确认，确认后才切换 manifest_url。
    if let Some(moved) = &manifest.moved_to
        && moved.as_str() != binding.manifest_url
        && let Some(host) = moved.host_str()
    {
        let host_lower = host.to_ascii_lowercase();
        out.push(SignedHostInfo {
            host: host_lower,
            encrypted: moved.scheme().eq_ignore_ascii_case("https"),
            lan: is_lan_url(moved),
            role: SignedHostRole::Manifest,
        });
    }

    // 汇总全部文件主机与加密状态：只要该主机存在任一 http 地址即标为不加密。
    let default_encrypted = manifest_url.scheme().eq_ignore_ascii_case("https");
    let mut file_hosts: BTreeMap<String, bool> = BTreeMap::new();

    for host in &manifest.hosts {
        let lower = host.to_ascii_lowercase();
        if !allowed.contains(&lower) && !is_builtin_platform_host(&lower) {
            file_hosts.entry(lower).or_insert(default_encrypted);
        }
    }

    if let Some(base) = &manifest.files_base
        && let Some(host) = base.host_str()
    {
        let lower = host.to_ascii_lowercase();
        if !allowed.contains(&lower) && !is_builtin_platform_host(&lower) {
            let encrypted = base.scheme().eq_ignore_ascii_case("https");
            file_hosts
                .entry(lower)
                .and_modify(|enc| *enc &= encrypted)
                .or_insert(encrypted);
        }
    }

    for file in &manifest.files {
        for url in &file.downloads {
            if let Some(host) = url.host_str() {
                let lower = host.to_ascii_lowercase();
                if !allowed.contains(&lower) && !is_builtin_platform_host(&lower) {
                    let encrypted = url.scheme().eq_ignore_ascii_case("https");
                    file_hosts
                        .entry(lower)
                        .and_modify(|enc| *enc &= encrypted)
                        .or_insert(encrypted);
                }
            }
        }
    }

    for (host, encrypted) in file_hosts {
        let lan = is_lan_host(&host);
        out.push(SignedHostInfo {
            host,
            encrypted,
            lan,
            role: SignedHostRole::Files,
        });
    }

    out
}

/// 构造本次下载文件所用的 [`HostPolicy`]：合并清单自身主机、已确认主机、可选的清单新增主机、平台主机与跳转目标；
/// 当清单地址或任一选定文件的下载地址使用 `http` 时开启 `allow_http`。
pub(crate) fn host_policy_for_manifest(
    manifest_url: &Url,
    binding: &SignedBinding,
    manifest: &SyncManifest,
    include_new_hosts: bool,
) -> Arc<HostPolicy> {
    let mut extra_hosts: Vec<String> = binding.confirmed_hosts.clone();
    if include_new_hosts {
        for host in &manifest.hosts {
            if !extra_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
                extra_hosts.push(host.to_ascii_lowercase());
            }
        }
        if let Some(base) = &manifest.files_base
            && let Some(host) = base.host_str()
            && !extra_hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
        {
            extra_hosts.push(host.to_ascii_lowercase());
        }
        for file in &manifest.files {
            for url in &file.downloads {
                if let Some(host) = url.host_str()
                    && !extra_hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
                {
                    extra_hosts.push(host.to_ascii_lowercase());
                }
            }
        }
    }

    let allow_http = manifest_url.scheme().eq_ignore_ascii_case("http")
        || manifest
            .files_base
            .as_ref()
            .is_some_and(|u| u.scheme().eq_ignore_ascii_case("http"))
        || manifest.files.iter().any(|f| {
            f.downloads
                .iter()
                .any(|u| u.scheme().eq_ignore_ascii_case("http"))
        });
    let allow_lan = binding.allow_lan
        || (include_new_hosts
            && (manifest.files_base.as_ref().is_some_and(is_lan_url)
                || manifest
                    .files
                    .iter()
                    .any(|f| f.downloads.iter().any(is_lan_url))));

    let all_hosts = manifest_url
        .host_str()
        .map(str::to_owned)
        .into_iter()
        .chain(extra_hosts)
        .chain(SIGNED_PLATFORM_HOSTS.iter().map(|h| (*h).to_owned()))
        .chain(SIGNED_REDIRECT_HOSTS.iter().map(|h| (*h).to_owned()));
    Arc::new(HostPolicy::new(all_hosts, allow_lan, allow_http))
}

/// 将清单的 `SyncPolicy` 映射到对齐引擎的 `FilePolicy`。
fn map_sync_policy(policy: SyncPolicy) -> FilePolicy {
    match policy {
        SyncPolicy::Managed => FilePolicy::Managed,
        SyncPolicy::Soft => FilePolicy::Soft,
        SyncPolicy::Seed => FilePolicy::Seed,
    }
}

/// 将 `PackLine` 与加载器版本拼成前端 `SignedGameLine` 展示格式（如 `Fabric 0.16.10`）。
fn format_game_line(line: &PackLine, loader_version: Option<&str>) -> SignedGameLine {
    let loader = line.loader.map(|kind| {
        let name = match kind {
            PackLoaderKind::Fabric => "Fabric",
            PackLoaderKind::Quilt => "Quilt",
            PackLoaderKind::Forge => "Forge",
            PackLoaderKind::NeoForge => "NeoForge",
        };
        match loader_version.map(str::trim).filter(|v| !v.is_empty()) {
            Some(ver) => format!("{name} {ver}"),
            None => name.to_owned(),
        }
    });
    SignedGameLine {
        minecraft: line.minecraft.clone(),
        loader,
    }
}

/// 由 `PackLoader` 直接格式化为展示字符串（用于与清单比较）。
#[allow(dead_code)]
fn format_pack_loader(loader: &PackLoader) -> String {
    let name = match loader.kind {
        PackLoaderKind::Fabric => "Fabric",
        PackLoaderKind::Quilt => "Quilt",
        PackLoaderKind::Forge => "Forge",
        PackLoaderKind::NeoForge => "NeoForge",
    };
    if loader.version.trim().is_empty() {
        name.to_owned()
    } else {
        format!("{name} {}", loader.version)
    }
}

impl Petalfall {
    /// 由已验签清单与实例绑定构建对齐引擎使用的 [`DesiredState`]。
    ///
    /// - 校验服务器地址与受保护路径；
    /// - 按绑定选中可选组（新出现的组按其 `default` 决定）过滤文件；
    /// - 向 Modrinth 核对文件来源，区分 `Platform` 与 `Owner`；
    /// - 组装受控下载策略 [`HostPolicy`] 与 `Checksum::sha256` 期望条目。
    pub(crate) async fn build_signed_desired(
        &self,
        instance_name: &str,
        binding: &SignedBinding,
        signed: &SignedManifest,
        include_new_hosts: bool,
    ) -> Result<DesiredState> {
        let manifest = &signed.manifest;
        check_signed_manifest(manifest, instance_name)?;
        let manifest_url = Url::parse(&binding.manifest_url)
            .map_err(|err| SignedSyncError::LinkInvalid(format!("绑定中的清单地址无效：{err}")))?;

        let classification = self.classify_signed_files(manifest).await?;
        let selected_groups = effective_selected_groups(binding, manifest);
        let selected_set: BTreeSet<&str> = selected_groups.iter().map(String::as_str).collect();
        let host_policy =
            host_policy_for_manifest(&manifest_url, binding, manifest, include_new_hosts);

        let mut files: Vec<DesiredFile> = Vec::new();
        for (file, source) in manifest.files.iter().zip(classification.sources.iter()) {
            if let Some(group_id) = &file.group
                && !selected_set.contains(group_id.as_str())
            {
                continue;
            }
            let urls: Vec<String> = file
                .candidate_urls(manifest.files_base.as_ref())
                .into_iter()
                .map(|url| url.to_string())
                .collect();
            files.push(DesiredFile {
                key: PathKey::of(file.path.as_str()),
                path: file.path.clone(),
                origin: FileOrigin::Remote,
                policy: map_sync_policy(file.policy),
                pack: Checksum::sha256(&file.sha256),
                size: file.size,
                sha512: None,
                fetch: FileFetch::Guarded {
                    urls,
                    sha256: file.sha256.clone(),
                    sha1: file.sha1.clone(),
                    host_policy: Arc::clone(&host_policy),
                    platform_verified: *source == FileSource::Platform,
                },
                optional: file.group.is_some(),
                rewrite: None,
            });
        }
        files.sort_by(|a, b| a.key.cmp(&b.key));
        let remote_files = files.len();

        let new_hosts = detect_new_hosts(binding, manifest, &manifest_url);
        let mut confirmed_hosts_add: Vec<String> = Vec::new();
        for info in &new_hosts {
            if !confirmed_hosts_add
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&info.host))
            {
                confirmed_hosts_add.push(info.host.clone());
            }
        }
        let moved_to = manifest
            .moved_to
            .as_ref()
            .filter(|url| url.as_str() != binding.manifest_url)
            .map(|url| url.as_str().to_owned());

        let new_known_groups: Vec<String> = manifest.groups.iter().map(|g| g.id.clone()).collect();
        let stamp = manifest.release.stamp.clone();
        let version_id = signed_version_id(&stamp);

        Ok(DesiredState {
            binding: None,
            signed: Some(SignedDesired {
                pack_id: manifest.pack.id.clone(),
                stamp,
                manifest_url: binding.manifest_url.clone(),
                moved_to,
                confirmed_hosts_add,
                java_major: manifest.recommended.java_major,
                new_known_groups,
                new_selected_groups: selected_groups,
            }),
            version: VersionRef {
                version_id,
                version_number: manifest.release.version.clone(),
                name: Some(manifest.pack.name.clone()),
                published_at: manifest.release.published_at.map(|dt| dt.to_rfc3339()),
            },
            pack: PackFile {
                url: String::new(),
                file_name: String::new(),
                sha1: None,
                sha512: None,
                size: 0,
            },
            name: manifest.pack.name.clone(),
            minecraft: manifest.game.minecraft.clone(),
            loader: manifest.game.loader.clone(),
            recommended_ram_mb: manifest.recommended.memory_mb,
            files,
            remote_files,
            override_files: 0,
        })
    }

    /// 执行自托管签名整合包的启动前门禁检查。
    ///
    /// 严格遵守隐私与安全铁律：
    /// - 仅在点启动或手动「检查更新」时触发，不参与预取或后台轮询；
    /// - 当前签名者命中维护者吊销列表时在任何模式（含 `LocalOnly`）下强制阻断启动，不给「仍然启动」与「回到上一版」；
    /// - 签名无效、未背书新钥与缺少能力时只允许「按上次的内容启动」或「取消」，绝不提供「信任新的签名」；
    /// - 过期、停服与离线 `launch` 按本地已同步版本放行启动并给提示；离线 `ask` 弹出确认卡询问是否按上次内容启动。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn signed_pack_gate(
        &self,
        instance_id: &str,
        dir: &Path,
        binding: SignedBinding,
        mode: GateMode,
        revocations: Option<&RevocationList>,
        switches: &SwitchState,
        latest_budget: Duration,
        plan_budget: Duration,
        now: DateTime<Utc>,
    ) -> Result<GateResult> {
        let current_key = match SignerKey::from_base64(&binding.signer) {
            Ok(key) => key,
            Err(_) => {
                return Ok(signed_block_confirm(
                    fallback_version_id(&binding, None),
                    fallback_version_label(&binding, None),
                    SignedBlock::SignatureInvalid,
                ));
            }
        };

        // 1. 维护者吊销列表命中当前签名者：即使在 LocalOnly 模式下也强制阻断启动。
        if revocations.is_some_and(|list| list.is_signer_revoked(&current_key)) {
            return Ok(signed_revoked_blocked());
        }

        let manifest_url = match Url::parse(&binding.manifest_url) {
            Ok(url) => url,
            Err(_) => {
                return Ok(signed_block_confirm(
                    fallback_version_id(&binding, None),
                    fallback_version_label(&binding, None),
                    SignedBlock::SignatureInvalid,
                ));
            }
        };

        let seen = read_seen(dir, &current_key, &manifest_url).await?;

        // 2. 已暂停自动更新：不联网也不自动应用。
        if binding.paused {
            return Ok(signed_proceed(SignedCheck::default()));
        }

        // 3. 远程总开关生效时暂停自动同步并放行启动。
        if switches.stop_apply {
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::UpdatesPaused { scope: "apply" }),
                    signed: Some(SignedCheck::default()),
                },
                fresh_latest: None,
                unreachable: None,
            });
        }
        if switches.stop_auto {
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::UpdatesPaused { scope: "auto" }),
                    signed: Some(SignedCheck::default()),
                },
                fresh_latest: None,
                unreachable: None,
            });
        }

        // 4. LocalOnly 不联网，直接放行。
        if mode == GateMode::LocalOnly {
            return Ok(signed_proceed(SignedCheck::default()));
        }

        // 5. 联网获取清单与签名（带主体预算与主机策略）。
        let fetch_policy =
            host_policy_for(&manifest_url, &binding.confirmed_hosts, binding.allow_lan);
        let fetched = match tokio::time::timeout(
            latest_budget,
            self.fetch_signed_manifest(dir, &manifest_url, fetch_policy, None),
        )
        .await
        {
            Ok(Ok(fetched)) => fetched,
            Ok(Err(CoreError::SignedSync(SignedSyncError::Manifest(err)))) => {
                return Ok(map_manifest_error_to_verdict(&binding, seen.as_ref(), err));
            }
            Ok(Err(err)) => {
                tracing::warn!(
                    instance = instance_id,
                    error = %err,
                    "签名整合包拉取清单失败，按离线处理"
                );
                return Ok(offline_verdict(&binding, seen.as_ref()));
            }
            Err(_) => {
                tracing::warn!(instance = instance_id, "签名整合包拉取清单超时，按离线处理");
                return Ok(offline_verdict(&binding, seen.as_ref()));
            }
        };

        // 6. 身份固定、单调防回滚与背书换钥判定。
        let revoked_fn =
            |key: &SignerKey| revocations.is_some_and(|list| list.is_signer_revoked(key));
        let eval = identity::evaluate(
            &binding,
            seen.as_ref().map(|s| &s.manifest.release.stamp),
            &fetched,
            &manifest_url,
            &revoked_fn,
        );

        let mut notices: Vec<SignedNotice> = Vec::new();
        let mut active_binding = binding.clone();

        let target_signed: SignedManifest = match eval {
            Err(SignedSyncError::SignerRevoked) => return Ok(signed_revoked_blocked()),
            Err(SignedSyncError::UnknownSigner { key_id }) => {
                return Ok(signed_block_confirm(
                    fallback_version_id(&binding, seen.as_ref()),
                    fallback_version_label(&binding, seen.as_ref()),
                    SignedBlock::UnknownSigner { key_id },
                ));
            }
            Err(SignedSyncError::Manifest(err)) => {
                return Ok(map_manifest_error_to_verdict(&binding, seen.as_ref(), err));
            }
            Err(_) => {
                return Ok(signed_block_confirm(
                    fallback_version_id(&binding, seen.as_ref()),
                    fallback_version_label(&binding, seen.as_ref()),
                    SignedBlock::SignatureInvalid,
                ));
            }
            Ok(IdentityVerdict::NotNewer) => {
                let Some(cached_seen) = seen else {
                    return Ok(signed_proceed(SignedCheck::default()));
                };
                if cached_seen.manifest.retired {
                    return Ok(signed_proceed(SignedCheck {
                        confirm: Vec::new(),
                        block: None,
                        notices: vec![SignedNotice::Retired],
                    }));
                }
                if let Some(valid_until) = cached_seen.manifest.release.valid_until
                    && valid_until <= now
                {
                    return Ok(signed_proceed(SignedCheck {
                        confirm: Vec::new(),
                        block: None,
                        notices: vec![SignedNotice::Expired {
                            valid_until: valid_until.to_rfc3339(),
                        }],
                    }));
                }
                let already_applied =
                    binding.applied.as_ref() == Some(&cached_seen.manifest.release.stamp);
                if already_applied {
                    let ledger = load_state(dir).await?;
                    let needs_repair = match ledger.as_ref() {
                        Some(state) => has_missing_managed_files(dir, state).await?,
                        None => false,
                    };
                    if !needs_repair {
                        return Ok(signed_proceed(SignedCheck::default()));
                    }
                }
                cached_seen
            }
            Ok(verdict @ (IdentityVerdict::Current(_) | IdentityVerdict::Rotated { .. })) => {
                let candidate = match &verdict {
                    IdentityVerdict::Current(signed) => signed,
                    IdentityVerdict::Rotated { manifest, .. } => manifest,
                    IdentityVerdict::NotNewer => unreachable!(),
                };

                if let Err(err) = check_signed_manifest(&candidate.manifest, instance_id) {
                    tracing::warn!(
                        instance = instance_id,
                        error = %err,
                        "签名整合包清单未通过核心补充核对"
                    );
                    return Ok(signed_block_confirm(
                        fallback_version_id(&binding, seen.as_ref()),
                        fallback_version_label(&binding, seen.as_ref()),
                        SignedBlock::SignatureInvalid,
                    ));
                }

                // 过期清单不应用任何变更，按当前本地版本启动并通知玩家。
                if let Some(valid_until) = candidate.manifest.release.valid_until
                    && valid_until <= now
                {
                    return Ok(signed_proceed(SignedCheck {
                        confirm: Vec::new(),
                        block: None,
                        notices: vec![SignedNotice::Expired {
                            valid_until: valid_until.to_rfc3339(),
                        }],
                    }));
                }

                if let IdentityVerdict::Rotated { manifest, via } = &verdict {
                    tracing::info!(
                        instance = instance_id,
                        via = ?via,
                        epoch = manifest.manifest.release.stamp.epoch,
                        fingerprint = %manifest.signer.fingerprint(),
                        "自托管签名整合包已按背书完成密钥轮换"
                    );
                    notices.push(SignedNotice::SignerRotated {
                        signer: SignerInfo::from_key(&manifest.signer),
                    });
                }

                // 将通过验签与有效期校验的新清单落入 seen，并同步背书/换钥后的绑定。
                let binding_changed =
                    identity::apply_verdict_to_binding(&mut active_binding, &verdict);
                let owned = match verdict {
                    IdentityVerdict::Current(signed)
                    | IdentityVerdict::Rotated {
                        manifest: signed, ..
                    } => signed,
                    IdentityVerdict::NotNewer => unreachable!(),
                };
                write_seen(dir, &owned).await?;
                if binding_changed {
                    write_binding(dir, &active_binding).await?;
                }
                owned
            }
        };

        // 7. 停服：停止同步并按本地版本启动。
        if target_signed.manifest.retired {
            notices.push(SignedNotice::Retired);
            return Ok(signed_proceed(SignedCheck {
                confirm: Vec::new(),
                block: None,
                notices,
            }));
        }

        // 8. 迁址提示与新增可选组提示。
        if let Some(moved_url) = &target_signed.manifest.moved_to
            && moved_url.as_str() != active_binding.manifest_url
        {
            notices.push(SignedNotice::Moved {
                to: moved_url.as_str().to_owned(),
            });
        }
        let new_groups = detect_new_groups(&active_binding, &target_signed.manifest);
        if !new_groups.is_empty() {
            notices.push(SignedNotice::NewGroups { groups: new_groups });
        }

        // 9. 确认理由（新增主机含 moved_to、ask 模式、以及由计划得出的跨版本线/大删除/大下载）。
        let mut signed_confirm: Vec<SignedConfirmReason> = Vec::new();
        let new_hosts = detect_new_hosts(&active_binding, &target_signed.manifest, &manifest_url);
        if !new_hosts.is_empty() {
            signed_confirm.push(SignedConfirmReason::NewHosts { hosts: new_hosts });
        }

        let version_id = signed_version_id(&target_signed.manifest.release.stamp);
        let version_label = signed_version_label(&target_signed.manifest);

        let planned = match tokio::time::timeout(
            plan_budget,
            self.plan_modpack_update(instance_id, &version_id, &PlanChoices::default(), None),
        )
        .await
        {
            Ok(Ok(planned)) => planned,
            Ok(Err(err)) => {
                tracing::warn!(
                    instance = instance_id,
                    target = %version_id,
                    error = %err,
                    "签名整合包计算更新计划失败，按未能核对放行"
                );
                return Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::NotVerified {
                            version_label: fallback_version_label(
                                &active_binding,
                                Some(&target_signed),
                            ),
                        }),
                        signed: Some(SignedCheck {
                            confirm: Vec::new(),
                            block: None,
                            notices,
                        }),
                    },
                    fresh_latest: None,
                    unreachable: None,
                });
            }
            Err(_) => {
                tracing::warn!(
                    instance = instance_id,
                    target = %version_id,
                    "签名整合包计算更新计划超时，按未能核对放行"
                );
                return Ok(GateResult {
                    verdict: PackGateVerdict::Proceed {
                        notice: Some(PackGateNotice::NotVerified {
                            version_label: fallback_version_label(
                                &active_binding,
                                Some(&target_signed),
                            ),
                        }),
                        signed: Some(SignedCheck {
                            confirm: Vec::new(),
                            block: None,
                            notices,
                        }),
                    },
                    fresh_latest: None,
                    unreachable: None,
                });
            }
        };

        // 目标文件命中文件级吊销列表时不自动应用。
        if revocations.is_some_and(|list| {
            planned
                .plan
                .ledger_after
                .files
                .iter()
                .any(|file| list.is_hash_revoked(file.sha1.as_deref(), file.sha512.as_deref()))
        }) {
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::NotVerified { version_label }),
                    signed: Some(SignedCheck {
                        confirm: Vec::new(),
                        block: None,
                        notices,
                    }),
                },
                fresh_latest: None,
                unreachable: None,
            });
        }

        if let LineChange::Line {
            from,
            to,
            loader_from,
            loader_to,
        } = &planned.plan.line_change
        {
            signed_confirm.push(SignedConfirmReason::GameChanged {
                from: format_game_line(from, loader_from.as_deref()),
                to: format_game_line(to, loader_to.as_deref()),
            });
        }

        if active_binding.mode == SignedMode::Ask {
            signed_confirm.push(SignedConfirmReason::AskMode {
                serial: target_signed.manifest.release.stamp.serial,
                version: target_signed.manifest.release.version.clone(),
            });
        }

        let check = SignedCheck {
            confirm: signed_confirm,
            block: None,
            notices,
        };
        if planned.reasons.is_empty() && check.confirm.is_empty() {
            Ok(GateResult {
                verdict: PackGateVerdict::Update {
                    version_id,
                    version_label,
                    plan_digest: planned.digest,
                    signed: Some(check),
                },
                fresh_latest: None,
                unreachable: None,
            })
        } else {
            Ok(GateResult {
                verdict: PackGateVerdict::Confirm {
                    version_id,
                    version_label,
                    plan_digest: planned.digest,
                    reasons: planned.reasons,
                    summary: planned.summary,
                    signed: Some(check),
                },
                fresh_latest: None,
                unreachable: None,
            })
        }
    }
}

fn signed_proceed(check: SignedCheck) -> GateResult {
    GateResult {
        verdict: PackGateVerdict::Proceed {
            notice: None,
            signed: Some(check),
        },
        fresh_latest: None,
        unreachable: None,
    }
}

fn signed_revoked_blocked() -> GateResult {
    GateResult {
        verdict: PackGateVerdict::Blocked {
            cause: BlockCause::RevokedProject,
            can_roll_back: false,
            signed: Some(SignedCheck {
                confirm: Vec::new(),
                block: Some(SignedBlock::SignerRevoked),
                notices: Vec::new(),
            }),
        },
        fresh_latest: None,
        unreachable: None,
    }
}

fn signed_block_confirm(
    version_id: String,
    version_label: String,
    block: SignedBlock,
) -> GateResult {
    GateResult {
        verdict: PackGateVerdict::Confirm {
            version_id,
            version_label,
            plan_digest: String::new(),
            reasons: Vec::new(),
            summary: PlanSummary::default(),
            signed: Some(SignedCheck {
                confirm: Vec::new(),
                block: Some(block),
                notices: Vec::new(),
            }),
        },
        fresh_latest: None,
        unreachable: None,
    }
}

fn map_manifest_error_to_verdict(
    binding: &SignedBinding,
    seen: Option<&SignedManifest>,
    err: SyncManifestError,
) -> GateResult {
    let block = match err {
        SyncManifestError::Unsupported { capabilities } => {
            SignedBlock::NeedsNewerLauncher { capabilities }
        }
        SyncManifestError::Signature(_)
        | SyncManifestError::CommentMismatch(_)
        | SyncManifestError::Invalid(_) => SignedBlock::SignatureInvalid,
    };
    signed_block_confirm(
        fallback_version_id(binding, seen),
        fallback_version_label(binding, seen),
        block,
    )
}

fn offline_verdict(binding: &SignedBinding, seen: Option<&SignedManifest>) -> GateResult {
    let policy = seen
        .map(|s| s.manifest.offline)
        .unwrap_or(OfflinePolicy::Launch);
    let serial = binding
        .applied
        .as_ref()
        .map(|stamp| stamp.serial)
        .or_else(|| seen.map(|s| s.manifest.release.stamp.serial));
    match policy {
        OfflinePolicy::Ask => GateResult {
            verdict: PackGateVerdict::Confirm {
                version_id: fallback_version_id(binding, seen),
                version_label: fallback_version_label(binding, seen),
                plan_digest: String::new(),
                reasons: Vec::new(),
                summary: PlanSummary::default(),
                signed: Some(SignedCheck {
                    confirm: Vec::new(),
                    block: None,
                    notices: vec![SignedNotice::Unreachable { serial, ask: true }],
                }),
            },
            fresh_latest: None,
            unreachable: None,
        },
        OfflinePolicy::Launch => signed_proceed(SignedCheck {
            confirm: Vec::new(),
            block: None,
            notices: vec![SignedNotice::Unreachable { serial, ask: false }],
        }),
    }
}

fn fallback_version_id(binding: &SignedBinding, seen: Option<&SignedManifest>) -> String {
    binding
        .applied
        .as_ref()
        .map(signed_version_id)
        .or_else(|| seen.map(|s| signed_version_id(&s.manifest.release.stamp)))
        .unwrap_or_else(|| format!("signed-{}-0", binding.epoch))
}

fn fallback_version_label(binding: &SignedBinding, seen: Option<&SignedManifest>) -> String {
    seen.map(|s| signed_version_label(&s.manifest))
        .or_else(|| binding.applied.as_ref().map(|s| format!("#{}", s.serial)))
        .unwrap_or_else(|| "#0".to_owned())
}

async fn has_missing_managed_files(dir: &Path, ledger: &SyncState) -> Result<bool> {
    let managed: Vec<_> = ledger
        .files
        .iter()
        .filter(|file| !file.kept_away && file.policy.known() == Some(&FilePolicy::Managed))
        .collect();
    if managed.is_empty() {
        return Ok(false);
    }
    let requests: Vec<_> = managed
        .iter()
        .map(|file| disk::ledger_request(file))
        .collect();
    let snapshot = disk::snapshot_skipping_links(dir, &requests, Some(ledger)).await?;
    Ok(managed
        .iter()
        .any(|file| !snapshot.files.contains_key(&PathKey::of(&file.path))))
}

#[cfg(test)]
mod tests {
    use petalfall_base::minisign::{GeneratedKey, generate_key, sign_detached};
    use petalfall_modpack::sync_manifest::{
        open_signed_manifest, parse_sync_manifest, trusted_comment_for,
    };
    use serde_json::json;

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::pack_signed::BINDING_SCHEMA;

    const PASS: &str = "source-test-pass";
    const SHA256_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA256_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHA256_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    fn facade(root: &Path) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("mc"),
        )
    }

    fn keypair() -> GeneratedKey {
        generate_key(PASS).unwrap()
    }

    fn make_signed(
        key: &GeneratedKey,
        manifest_url: &Url,
        body: serde_json::Value,
    ) -> SignedManifest {
        let bytes = serde_json::to_vec_pretty(&body).unwrap();
        let parsed = parse_sync_manifest(&bytes, manifest_url).unwrap();
        let comment = trusted_comment_for(&parsed);
        let sig = sign_detached(&key.secret, PASS, &bytes, &comment).unwrap();
        open_signed_manifest(&bytes, &sig, &key.public, manifest_url).unwrap()
    }

    fn base_binding(key: &SignerKey, manifest_url: &Url) -> SignedBinding {
        SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: manifest_url.to_string(),
            signer: key.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: Vec::new(),
            mode: SignedMode::Auto,
            groups: vec!["shaders".into()],
            known_groups: vec!["shaders".into()],
            confirmed_hosts: vec!["cdn.lotus.example.org".into()],
            allow_lan: false,
            paused: false,
            applied: Some(ReleaseStamp {
                epoch: 1,
                serial: 1,
            }),
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1_767_225_600,
        }
    }

    #[test]
    fn signed_version_id_round_trips() {
        let stamp = ReleaseStamp {
            epoch: 2,
            serial: 17,
        };
        let encoded = signed_version_id(&stamp);
        assert_eq!(encoded, "signed-2-17");
        assert_eq!(parse_signed_version_id(&encoded), Some(stamp));
        assert_eq!(parse_signed_version_id("signed-0-1"), None);
        assert_eq!(parse_signed_version_id("v1"), None);
    }

    #[test]
    fn detect_new_hosts_flags_moved_to_and_unconfirmed_http_and_lan_hosts() {
        let key = keypair();
        let url = Url::parse("https://pack.lotus.example.org/manifest.json").unwrap();
        let binding = base_binding(&key.public, &url);
        let signed = make_signed(
            &key,
            &url,
            json!({
                "format": "petalfall-sync",
                "requires": ["sync@1"],
                "pack": { "id": "lotus", "name": "Lotus" },
                "release": { "epoch": 1, "serial": 2 },
                "game": { "minecraft": "1.21.1" },
                "hosts": ["cdn.lotus.example.org", "files2.lotus.example.org", "192.168.1.20"],
                "files_base": "http://192.168.1.20:8000/files/",
                "moved_to": "https://new.lotus.example.org/manifest.json",
                "files": [
                    {
                        "path": "mods/a.jar",
                        "sha256": SHA256_A,
                        "size": 100,
                        "downloads": ["https://files2.lotus.example.org/a.jar"]
                    },
                    {
                        "path": "mods/b.jar",
                        "sha256": SHA256_B,
                        "size": 50,
                        "downloads": ["https://cdn.modrinth.com/data/x/y/b.jar"]
                    }
                ]
            }),
        );

        let hosts = detect_new_hosts(&binding, &signed.manifest, &url);
        assert_eq!(
            hosts,
            vec![
                SignedHostInfo {
                    host: "new.lotus.example.org".into(),
                    encrypted: true,
                    lan: false,
                    role: SignedHostRole::Manifest,
                },
                SignedHostInfo {
                    host: "192.168.1.20".into(),
                    encrypted: false,
                    lan: true,
                    role: SignedHostRole::Files,
                },
                SignedHostInfo {
                    host: "files2.lotus.example.org".into(),
                    encrypted: true,
                    lan: false,
                    role: SignedHostRole::Files,
                },
            ]
        );
    }

    #[tokio::test]
    async fn build_signed_desired_filters_groups_maps_policies_and_tracks_new_groups() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = facade(dir.path());
        let key = keypair();
        let url = Url::parse("https://pack.lotus.example.org/manifest.json").unwrap();
        let binding = base_binding(&key.public, &url);

        let signed = make_signed(
            &key,
            &url,
            json!({
                "format": "petalfall-sync",
                "requires": ["sync@1"],
                "pack": { "id": "lotus", "name": "Lotus" },
                "release": { "epoch": 1, "serial": 2, "version": "1.1.0" },
                "game": { "minecraft": "1.21.1" },
                "recommended": { "memory_mb": 6144, "java_major": 21 },
                "files_base": "https://pack.lotus.example.org/files/",
                "groups": [
                    { "id": "shaders", "name": "光影", "default": false },
                    { "id": "music", "name": "背景音乐", "default": true },
                    { "id": "voice", "name": "语音", "default": false }
                ],
                "files": [
                    { "path": "mods/core.jar", "sha256": SHA256_A, "size": 100, "policy": "managed" },
                    { "path": "config/a.toml", "sha256": SHA256_B, "size": 20, "policy": "soft", "group": "shaders" },
                    { "path": "resourcepacks/bgm.zip", "sha256": SHA256_C, "size": 30, "policy": "soft", "group": "music" },
                    { "path": "mods/voice.jar", "sha256": SHA256_C, "size": 40, "policy": "managed", "group": "voice" },
                    { "path": "options.txt", "sha256": SHA256_A, "size": 10, "policy": "seed" }
                ]
            }),
        );

        let new_groups = detect_new_groups(&binding, &signed.manifest);
        assert_eq!(
            new_groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["music", "voice"]
        );

        let desired = petalfall
            .build_signed_desired("Lotus", &binding, &signed, true)
            .await
            .unwrap();
        assert_eq!(
            desired.key(),
            crate::pack_sync::model::VersionKey::Signed {
                epoch: 1,
                serial: 2
            }
        );
        assert_eq!(desired.recommended_ram_mb, Some(6144));
        let meta = desired.signed.as_ref().unwrap();
        assert_eq!(meta.java_major, Some(21));
        assert_eq!(meta.new_selected_groups, vec!["shaders", "music"]);
        assert_eq!(meta.new_known_groups, vec!["shaders", "music", "voice"]);

        // voice 未被选中且 default=false，应被过滤掉；music 为新组且 default=true，应纳入。
        let paths: Vec<&str> = desired.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "config/a.toml",
                "mods/core.jar",
                "options.txt",
                "resourcepacks/bgm.zip",
            ]
        );
        assert_eq!(desired.files[0].policy, FilePolicy::Soft);
        assert_eq!(desired.files[1].policy, FilePolicy::Managed);
        assert_eq!(desired.files[2].policy, FilePolicy::Seed);
        assert_eq!(desired.files[1].pack, Checksum::sha256(SHA256_A));
        match &desired.files[1].fetch {
            FileFetch::Guarded { urls, sha256, .. } => {
                assert_eq!(
                    urls,
                    &vec![format!(
                        "https://pack.lotus.example.org/files/aa/{SHA256_A}"
                    )]
                );
                assert_eq!(sha256, SHA256_A);
            }
            other => panic!("期望 FileFetch::Guarded，实际为 {other:?}"),
        }
    }
}
