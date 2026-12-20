//! 自托管签名整合包接入对齐引擎的来源适配（主机策略、期望状态构建与启动前检查）。
//!
//! 职责：
//! - 将已验签的 [`SignedManifest`] 按绑定选中的可选组、逐文件策略（`managed`/`soft`/`seed`）与来源判定结果
//!   转为对齐引擎的 [`DesiredState`]，使用 `Checksum::sha256` 与受控下载路由 [`FileFetch::Guarded`]；
//! - 计算新增的非平台主机（含 `moved_to` 新地址、http 不加密与局域网标记）及新出现的可选组；
//! - 驱动启动前签名档检查：维护者吊销拦截、离线策略（`launch` / `ask`）、过期/停服/迁址提示、背书换钥与
//!   防回滚判定、计划计算与确认理由汇总。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use petalfall_base::minisign::SignerKey;
use petalfall_base::net_guard::{HostPolicy, is_lan_ip};
use petalfall_modpack::PackLoaderKind;
use petalfall_modpack::sync_manifest::{
    OfflinePolicy, ReleaseStamp, SIGNED_PLATFORM_HOSTS, SIGNED_REDIRECT_HOSTS, SignedManifest,
    SyncManifest, SyncManifestError, SyncPolicy,
};
use reqwest::Url;

use super::classify::{
    FileSource, check_signed_manifest, first_http_only_file, host_policy_for,
    is_restricted_curseforge, manifest_allows_http, usable_download_urls,
};
use super::identity::{self, IdentityVerdict};
use super::subscribe::sanitize_multiline;
use super::{
    SignedBinding, SignedMode, SignedSyncError, lock_signed_instance, read_binding,
    read_seen_with_fallback, update_binding_in_place, write_binding, write_seen,
};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_gate::{
    BlockCause, GateMode, GateResult, PackGateNotice, PackGateVerdict, SignedBlock, SignedCheck,
    SignedConfirmReason, SignedGameLine, SignedGroupInfo, SignedHostInfo, SignedHostRole,
    SignedNotice, SignerInfo,
};
use crate::pack_sync::backups;
use crate::pack_sync::disk;
use crate::pack_sync::hash::Checksum;
use crate::pack_sync::model::{
    DesiredFile, DesiredState, FileFetch, LineChange, PackFile, PackLine, PathKey, PlanChoices,
    PlanSummary, SignedDesired, VersionRef,
};
use crate::pack_sync::policy::FilePolicy;
use crate::pack_sync::store::{FileOrigin, SyncState, load_state};
use crate::revocation::{RevocationList, SwitchState};

/// 在 `UpdateRequest.confirmed` 中显式确认签名档新主机或迁址时使用的确认键。
pub(crate) const SIGNED_NEW_HOSTS_CONFIRM_KEY: &str = "signed_new_hosts";

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingSignedHostsConfirm {
    version_id: String,
    plan_digest: String,
    hosts_add: Vec<String>,
    moved_to: Option<String>,
}

/// 由 `signed_pack_gate` 发出 `Confirm(NewHosts)` 时登记的待确认表，按实例目录规范路径索引；
/// 仅用于向后续 `update_modpack` 证明本次 `plan_digest` 确经启动前门禁向玩家展示过新主机/迁址提示。
static SIGNED_GATE_CONFIRMATIONS: LazyLock<Mutex<HashMap<String, PendingSignedHostsConfirm>>> =
    LazyLock::new(Mutex::default);

fn confirmation_dir_key(version_dir: &Path) -> String {
    version_dir.to_string_lossy().to_lowercase()
}

fn normalize_host_set(hosts: &[String]) -> Vec<String> {
    hosts
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) fn record_signed_host_confirmation(
    version_dir: &Path,
    version_id: &str,
    plan_digest: &str,
    hosts_add: &[String],
    moved_to: Option<&str>,
) {
    let key = confirmation_dir_key(version_dir);
    let mut table = SIGNED_GATE_CONFIRMATIONS
        .lock()
        .expect("签名档新主机确认表锁已中毒");
    table.insert(
        key,
        PendingSignedHostsConfirm {
            version_id: version_id.to_owned(),
            plan_digest: plan_digest.to_owned(),
            hosts_add: normalize_host_set(hosts_add),
            moved_to: moved_to.map(str::to_owned),
        },
    );
}

pub(crate) fn clear_signed_host_confirmation(version_dir: &Path) {
    let key = confirmation_dir_key(version_dir);
    let mut table = SIGNED_GATE_CONFIRMATIONS
        .lock()
        .expect("签名档新主机确认表锁已中毒");
    table.remove(&key);
}

pub(crate) fn consume_signed_host_confirmation(
    version_dir: &Path,
    version_id: &str,
    plan_digest: &str,
    hosts_add: &[String],
    moved_to: Option<&str>,
) -> bool {
    let key = confirmation_dir_key(version_dir);
    let expected_hosts = normalize_host_set(hosts_add);
    let expected_moved = moved_to.map(str::to_owned);
    let mut table = SIGNED_GATE_CONFIRMATIONS
        .lock()
        .expect("签名档新主机确认表锁已中毒");
    let matches = table.get(&key).is_some_and(|entry| {
        entry.version_id == version_id
            && entry.plan_digest == plan_digest
            && entry.hosts_add == expected_hosts
            && entry.moved_to == expected_moved
    });
    if matches {
        table.remove(&key);
    }
    matches
}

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

/// 清单是不是比已应用的更新；还没同步过时见到的都算新版本。
pub(crate) fn is_newer_release(binding: &SignedBinding, manifest: &SyncManifest) -> bool {
    binding
        .applied
        .as_ref()
        .is_none_or(|applied| manifest.release.stamp > *applied)
}

/// 待应用的新版本的更新说明（已过滤）；服主没写时为 `None`。
///
/// 改选可选组与补回缺失的文件会照已应用的那一版重新对齐，那时没有新版本，说明不再给一遍。
pub(crate) fn update_notes(binding: &SignedBinding, manifest: &SyncManifest) -> Option<String> {
    manifest
        .release
        .notes
        .as_deref()
        .filter(|_| is_newer_release(binding, manifest))
        .map(sanitize_multiline)
        .filter(|notes| !notes.is_empty())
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
                name: group.name.clone(),
                summary: group.summary.clone(),
                default: group.default,
                files,
                bytes,
                restricted_files,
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

/// 选中的可选组与账本对不上的地方：等着补下与等着移除的组，按清单里的先后，记的是组名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// 同一版清单下，选中的可选组与账本记着的文件差在哪里；没有差异为 `None`。
///
/// 对齐之后账本里恰是不分组的文件加选中各组的文件（玩家删掉的也还记着），所以拿清单与账本就比得出改选之后
/// 还没落地的部分，不必另存一份「已应用的组」。只能拿已应用的那一版清单来比，换了版本差的就不止可选组。
pub(crate) fn pending_group_changes(
    binding: &SignedBinding,
    manifest: &SyncManifest,
    ledger: &SyncState,
) -> Option<GroupChanges> {
    let selected = effective_selected_groups(binding, manifest);
    let tracked = ledger.index();
    let mut changes = GroupChanges {
        added: Vec::new(),
        removed: Vec::new(),
    };
    for group in &manifest.groups {
        let is_selected = selected.contains(&group.id);
        let out_of_step = manifest
            .files
            .iter()
            .filter(|file| file.group.as_deref() == Some(group.id.as_str()))
            .any(|file| tracked.contains_key(&PathKey::of(file.path.as_str())) != is_selected);
        if out_of_step {
            let names = if is_selected {
                &mut changes.added
            } else {
                &mut changes.removed
            };
            names.push(group.name.clone());
        }
    }
    (!changes.added.is_empty() || !changes.removed.is_empty()).then_some(changes)
}

/// 判断主机是否属于编进程序的平台主机或跳转目标主机（无需玩家额外确认）。
pub(crate) fn is_builtin_platform_host(host: &str) -> bool {
    SIGNED_PLATFORM_HOSTS
        .iter()
        .chain(SIGNED_REDIRECT_HOSTS.iter())
        .any(|known| known.eq_ignore_ascii_case(host))
}

/// 列出本次清单中需要玩家确认的新主机（含 `moved_to` 迁址目标与未在 `confirmed_hosts`/平台主机/当前清单主机中的文件主机）。
/// 文件主机只按实际会请求的地址算：HTTPS 清单下的 http 地址不会被请求，不进确认。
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

    // 汇总未确认的新文件主机与加密状态。HTTPS 清单下的 http 地址（含 http 的 files_base）不会被请求，不进确认。
    let manifest_is_https = manifest_url.scheme().eq_ignore_ascii_case("https");
    let allow_http = manifest_allows_http(manifest_url);
    let selected_groups = effective_selected_groups(binding, manifest);
    let selected_set: BTreeSet<&str> = selected_groups.iter().map(String::as_str).collect();
    let mut file_hosts: BTreeMap<String, bool> = BTreeMap::new();

    for host in &manifest.hosts {
        let lower = host.to_ascii_lowercase();
        if !allowed.contains(&lower) && !is_builtin_platform_host(&lower) {
            file_hosts.entry(lower).or_insert(manifest_is_https);
        }
    }

    let mut record_url = |url: &Url| {
        let Some(host) = url.host_str() else {
            return;
        };
        let lower = host.to_ascii_lowercase();
        let encrypted = url.scheme().eq_ignore_ascii_case("https");
        if !allowed.contains(&lower) && !is_builtin_platform_host(&lower) {
            file_hosts
                .entry(lower)
                .and_modify(|enc| *enc &= encrypted)
                .or_insert(encrypted);
        }
    };

    if let Some(base) = &manifest.files_base
        && (allow_http || base.scheme().eq_ignore_ascii_case("https"))
    {
        record_url(base);
    }

    for file in &manifest.files {
        if let Some(group_id) = &file.group
            && !selected_set.contains(group_id.as_str())
        {
            continue;
        }
        for url in usable_download_urls(file, manifest.files_base.as_ref(), manifest_url) {
            record_url(&url);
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

/// 构造本次下载文件所用的 [`HostPolicy`]：
/// - `allow_lan` 严格取自 `binding.allow_lan`，绝不因清单中的任意文件地址或 `files_base` 放大为全局局域网权限；
/// - `allow_http` 严格取自 `manifest_url` 协议（HTTPS 清单绝不放开明文降级）；
/// - 仅在 `include_new_hosts == true` 时附加已选可选组文件实际会请求的地址所用的主机，忽略未选可选组。
pub(crate) fn host_policy_for_manifest(
    manifest_url: &Url,
    binding: &SignedBinding,
    manifest: &SyncManifest,
    selected_groups: &BTreeSet<&str>,
    include_new_hosts: bool,
) -> Arc<HostPolicy> {
    let mut extra_hosts: Vec<String> = binding.confirmed_hosts.clone();
    if include_new_hosts {
        for file in &manifest.files {
            if let Some(group_id) = &file.group
                && !selected_groups.contains(group_id.as_str())
            {
                continue;
            }
            for url in usable_download_urls(file, manifest.files_base.as_ref(), manifest_url) {
                if let Some(host) = url.host_str()
                    && !extra_hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
                {
                    extra_hosts.push(host.to_ascii_lowercase());
                }
            }
        }
    }
    host_policy_with_confirmed_hosts(manifest_url, binding, &extra_hosts)
}

/// 基于 `manifest_url`、`binding` 与经确认允许的附加主机组装受控下载策略。
pub(crate) fn host_policy_with_confirmed_hosts(
    manifest_url: &Url,
    binding: &SignedBinding,
    extra_confirmed: &[String],
) -> Arc<HostPolicy> {
    let mut extra_hosts: Vec<String> = binding.confirmed_hosts.clone();
    for host in extra_confirmed {
        if !extra_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            extra_hosts.push(host.to_ascii_lowercase());
        }
    }
    let allow_http = manifest_allows_http(manifest_url);
    let allow_lan = binding.allow_lan;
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

impl Petalfall {
    /// 由已验签清单与实例绑定构建对齐引擎使用的 [`DesiredState`]。
    ///
    /// - 校验服务器地址与受保护路径；
    /// - 按绑定选中可选组（新出现的组按其 `default` 决定）过滤文件；
    /// - HTTPS 清单下只请求 https 地址，所选内容有文件只给了 http 地址时报 [`SignedSyncError::HttpOnlyDownloads`]；
    /// - 所选内容有受限的 CurseForge 文件而对应设置关着时报 [`SignedSyncError::RestrictedFilesDisabled`]；
    /// - 向 Modrinth 与 CurseForge 核对文件来源，区分 `Platform` 与 `Owner`；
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

        let selected_groups = effective_selected_groups(binding, manifest);
        let selected_set: BTreeSet<&str> = selected_groups.iter().map(String::as_str).collect();
        if let Some(path) = first_http_only_file(manifest, &manifest_url, &selected_set) {
            return Err(SignedSyncError::HttpOnlyDownloads {
                path: path.to_owned(),
            }
            .into());
        }
        if let Some(count) = self.restricted_curseforge_blocked(manifest, &selected_set) {
            return Err(SignedSyncError::RestrictedFilesDisabled { count }.into());
        }
        let classification = self.classify_signed_files(manifest).await?;
        let host_policy = host_policy_for_manifest(
            &manifest_url,
            binding,
            manifest,
            &selected_set,
            include_new_hosts,
        );

        let mut files: Vec<DesiredFile> = Vec::new();
        for (file, source) in manifest.files.iter().zip(classification.sources.iter()) {
            if let Some(group_id) = &file.group
                && !selected_set.contains(group_id.as_str())
            {
                continue;
            }
            let urls: Vec<String> =
                usable_download_urls(file, manifest.files_base.as_ref(), &manifest_url)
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
                update_notes: update_notes(binding, manifest),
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
                send_cdn_credential: false,
            },
            name: manifest.pack.name.clone(),
            minecraft: manifest.game.minecraft.clone(),
            loader: manifest.game.loader.clone(),
            recommended_ram_mb: manifest.recommended.memory_mb,
            source_format: None,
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

        let seen =
            read_seen_with_fallback(dir, &current_key, &manifest_url, &binding.confirmed_hosts)
                .await?;

        // 1b. 本机已安装账本文件命中文件级吊销列表（跳过 kept_away）：LocalOnly 与 Full 均阻断启动。
        let local_ledger = load_state(dir).await?;
        if let (Some(list), Some(state)) = (revocations, local_ledger.as_ref())
            && let Some(revoked_path) = first_revoked_ledger_file(state, list)
        {
            let can_roll_back = signed_can_roll_back(
                dir,
                &fallback_version_id(&binding, seen.as_ref()),
                revocations,
            )
            .await;
            return Ok(GateResult {
                verdict: PackGateVerdict::Blocked {
                    cause: BlockCause::RevokedFile { path: revoked_path },
                    can_roll_back,
                    signed: None,
                },
                fresh_latest: None,
                unreachable: None,
            });
        }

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
        let answer = tokio::time::timeout(
            latest_budget,
            self.fetch_signed_manifest(dir, &manifest_url, fetch_policy, None),
        )
        .await;
        // 服务器有回应就算检查过一次，回应的清单用不了也算；连不上时不动这个时刻，卡上仍写上一次核对是什么时候。
        if matches!(
            answer,
            Ok(Ok(_)) | Ok(Err(CoreError::SignedSync(SignedSyncError::Manifest(_))))
        ) {
            update_binding_in_place(dir, |latest| {
                latest.checked_at_ms = u64::try_from(now.timestamp_millis()).ok();
                true
            })
            .await?;
        }
        let fetched = match answer {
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

        // 6. 身份固定、单调防回滚与背书换钥判定（含跨版本 pack.id 强绑定）。
        let revoked_fn =
            |key: &SignerKey| revocations.is_some_and(|list| list.is_signer_revoked(key));
        let eval = identity::evaluate(
            &binding,
            seen.as_ref().map(|s| &s.manifest.release.stamp),
            seen.as_ref().map(|s| s.manifest.pack.id.as_str()),
            &fetched,
            &manifest_url,
            &revoked_fn,
        );

        let mut notices: Vec<SignedNotice> = Vec::new();
        let mut active_binding = binding.clone();
        let mut group_changes: Option<GroupChanges> = None;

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
                        update_notes: None,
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
                        update_notes: None,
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
                    // 改选可选组不会让服主的版本变新，差异要在这里比出来，照已应用的这一版重新对齐。
                    group_changes = ledger.as_ref().and_then(|state| {
                        pending_group_changes(&binding, &cached_seen.manifest, state)
                    });
                    if !needs_repair && group_changes.is_none() {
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
                        update_notes: None,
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

                // 持实例锁复核版本 JSON 与磁盘绑定身份，仅原地合并身份字段，保留并发修改的 mode/groups，
                // 绝不复活已并发退订或删除的实例。
                {
                    let _guard = lock_signed_instance(dir).await;
                    let instance_json_exists =
                        tokio::fs::try_exists(dir.join(format!("{instance_id}.json")))
                            .await
                            .unwrap_or(false);
                    let disk_binding = if instance_json_exists {
                        read_binding(dir).await?
                    } else {
                        None
                    };
                    match disk_binding {
                        Some(mut latest_binding)
                            if latest_binding.manifest_url == binding.manifest_url
                                && latest_binding.signer == binding.signer
                                && latest_binding.epoch == binding.epoch =>
                        {
                            let binding_changed =
                                identity::apply_verdict_to_binding(&mut latest_binding, &verdict);
                            let owned = match verdict {
                                IdentityVerdict::Current(signed)
                                | IdentityVerdict::Rotated {
                                    manifest: signed, ..
                                } => signed,
                                IdentityVerdict::NotNewer => unreachable!(),
                            };
                            write_seen(dir, &owned).await?;
                            if binding_changed {
                                write_binding(dir, &latest_binding).await?;
                            }
                            active_binding = latest_binding;
                            owned
                        }
                        _ => {
                            return Ok(signed_proceed(SignedCheck::default()));
                        }
                    }
                }
            }
        };

        // 7. 停服：停止同步并按本地版本启动。
        if target_signed.manifest.retired {
            notices.push(SignedNotice::Retired);
            return Ok(signed_proceed(SignedCheck {
                confirm: Vec::new(),
                block: None,
                notices,
                update_notes: None,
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
        let new_hosts_names: Vec<String> = {
            let mut names = Vec::new();
            for info in &new_hosts {
                if !names
                    .iter()
                    .any(|h: &String| h.eq_ignore_ascii_case(&info.host))
                {
                    names.push(info.host.clone());
                }
            }
            names
        };
        let moved_to_target = target_signed
            .manifest
            .moved_to
            .as_ref()
            .filter(|url| url.as_str() != active_binding.manifest_url)
            .map(|url| url.as_str().to_owned());
        if !new_hosts.is_empty() {
            signed_confirm.push(SignedConfirmReason::NewHosts { hosts: new_hosts });
        }

        let version_id = signed_version_id(&target_signed.manifest.release.stamp);
        let version_label = signed_version_label(&target_signed.manifest);
        let notes = update_notes(&active_binding, &target_signed.manifest);

        // 要在算计划之前拦：计划里的期望状态会因同一原因报错，走到下面就只剩一条笼统的「未能核对」。
        // 只给了 http 地址的文件确认了主机也下载不了，所以先于主机确认拦下，不弹新主机确认。
        let target_groups = effective_selected_groups(&active_binding, &target_signed.manifest);
        let target_set: BTreeSet<&str> = target_groups.iter().map(String::as_str).collect();
        let block = match first_http_only_file(&target_signed.manifest, &manifest_url, &target_set)
        {
            Some(path) => Some(SignedBlock::HttpOnlyDownloads {
                path: path.to_owned(),
            }),
            None => self
                .restricted_curseforge_blocked(&target_signed.manifest, &target_set)
                .map(|count| SignedBlock::RestrictedFilesDisabled { count }),
        };
        if let Some(block) = block {
            // 换钥到这里已经落盘，下次检查不会再判出「签名者已更换」；通知不随拦截项带出去就永久丢了。
            return Ok(GateResult {
                verdict: PackGateVerdict::Confirm {
                    version_id,
                    version_label,
                    plan_digest: String::new(),
                    reasons: Vec::new(),
                    summary: PlanSummary::default(),
                    signed: Some(SignedCheck {
                        confirm: Vec::new(),
                        block: Some(block),
                        notices,
                        update_notes: notes,
                    }),
                },
                fresh_latest: None,
                unreachable: None,
            });
        }

        // 「未能核对」按当前版本启动，通知里要写已应用的版本，不是没装上的目标版本。
        let current_label = applied_version_label(&active_binding, local_ledger.as_ref());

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
                            version_label: current_label,
                        }),
                        signed: Some(SignedCheck {
                            confirm: Vec::new(),
                            block: None,
                            notices,
                            update_notes: None,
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
                            version_label: current_label,
                        }),
                        signed: Some(SignedCheck {
                            confirm: Vec::new(),
                            block: None,
                            notices,
                            update_notes: None,
                        }),
                    },
                    fresh_latest: None,
                    unreachable: None,
                });
            }
        };

        // 目标文件命中文件级吊销列表时不自动应用（跳过 kept_away，覆盖新放/替换文件的 sha1 与已有文件哈希）。
        if revocations.is_some_and(|list| {
            first_revoked_ledger_file(&planned.plan.ledger_after, list).is_some()
        }) {
            clear_signed_host_confirmation(dir);
            return Ok(GateResult {
                verdict: PackGateVerdict::Proceed {
                    notice: Some(PackGateNotice::NotVerified {
                        version_label: current_label,
                    }),
                    signed: Some(SignedCheck {
                        confirm: Vec::new(),
                        block: None,
                        notices,
                        update_notes: None,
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

        let asks = active_binding.mode == SignedMode::Ask;
        match group_changes {
            // 自动模式下改选照常直接应用；因别的理由要确认时一并说明，否则确认卡看着像服主发了新版本。
            Some(GroupChanges { added, removed })
                if asks || !planned.reasons.is_empty() || !signed_confirm.is_empty() =>
            {
                signed_confirm.push(SignedConfirmReason::GroupsChanged { added, removed });
            }
            None if asks => signed_confirm.push(SignedConfirmReason::AskMode {
                serial: target_signed.manifest.release.stamp.serial,
                version: target_signed.manifest.release.version.clone(),
            }),
            _ => {}
        }

        let check = SignedCheck {
            confirm: signed_confirm,
            block: None,
            notices,
            update_notes: notes,
        };
        if planned.reasons.is_empty() && check.confirm.is_empty() {
            clear_signed_host_confirmation(dir);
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
            if !new_hosts_names.is_empty() || moved_to_target.is_some() {
                record_signed_host_confirmation(
                    dir,
                    &version_id,
                    &planned.digest,
                    &new_hosts_names,
                    moved_to_target.as_deref(),
                );
            } else {
                clear_signed_host_confirmation(dir);
            }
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

/// 检查账本中非 `kept_away` 文件是否命中文件级吊销列表，返回首个命中路径。
fn first_revoked_ledger_file(ledger: &SyncState, list: &RevocationList) -> Option<String> {
    ledger
        .files
        .iter()
        .filter(|file| !file.kept_away)
        .find(|file| {
            let sha1 = file
                .sha1
                .as_deref()
                .or_else(|| file.pack.as_str().strip_prefix("sha1:"));
            list.is_hash_revoked(sha1, file.sha512.as_deref())
        })
        .map(|file| file.path.clone())
}

/// 当签名档实例因单文件吊销被阻断时，检查是否存在可安全回滚的上一版备份（且上一版账本与备份文件均不命中文件级吊销）。
async fn signed_can_roll_back(
    dir: &Path,
    current_version_id: &str,
    revocations: Option<&RevocationList>,
) -> bool {
    let Ok(Some(target)) = backups::rollback_target(dir, current_version_id).await else {
        return false;
    };
    if let Some(list) = revocations {
        match crate::pack_gate::backup_has_revoked_file(dir, &target.pack_backup, list).await {
            Ok(false) => {}
            Ok(true) | Err(_) => return false,
        }
    }
    true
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
                update_notes: None,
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
                update_notes: None,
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
                    update_notes: None,
                }),
            },
            fresh_latest: None,
            unreachable: None,
        },
        OfflinePolicy::Launch => signed_proceed(SignedCheck {
            confirm: Vec::new(),
            block: None,
            notices: vec![SignedNotice::Unreachable { serial, ask: false }],
            update_notes: None,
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

/// 当前已应用版本的称呼。订阅记录只存纪元与序号，版本号要从账本（对齐时写下的 `pack.version`）取；
/// 账本记的不是已应用的那一版或没有版本号时按 `#<serial>`。
fn applied_version_label(binding: &SignedBinding, ledger: Option<&SyncState>) -> String {
    let applied_id = binding.applied.as_ref().map(signed_version_id);
    ledger
        .and_then(|state| state.pack.version.as_ref())
        .filter(|version| applied_id.as_deref() == Some(version.version_id.as_str()))
        .and_then(|version| version.version_number.clone())
        .filter(|label| !label.trim().is_empty())
        .unwrap_or_else(|| fallback_version_label(binding, None))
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
    use petalfall_instance::{IsolationPolicy, PETALFALL_META_DIR};
    use petalfall_modpack::sync_manifest::{
        open_signed_manifest, parse_sync_manifest, trusted_comment_for,
    };
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::pack_signed::BINDING_SCHEMA;
    use crate::pack_sync::store::{
        Established, HashSource, Lenient, PackRecord, SYNC_STATE_FORMAT, save_state,
    };
    use crate::revocation::RevokedHash;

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
            checked_at_ms: None,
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
                // HTTPS 清单下 http 的 files_base 不会被请求，不算数；这台主机只因在 hosts 里声明才列出，
                // 对它的请求只会走 https。
                SignedHostInfo {
                    host: "192.168.1.20".into(),
                    encrypted: true,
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

        // 清单本身走 http 时，http 的 files_base 照常请求，主机标为不加密。
        let http_url = Url::parse("http://pack.lotus.example.org/manifest.json").unwrap();
        let http_binding = base_binding(&key.public, &http_url);
        let http_signed = make_signed(
            &key,
            &http_url,
            json!({
                "format": "petalfall-sync",
                "requires": ["sync@1"],
                "pack": { "id": "lotus", "name": "Lotus" },
                "release": { "epoch": 1, "serial": 2 },
                "game": { "minecraft": "1.21.1" },
                "hosts": ["192.168.1.20"],
                "files_base": "http://192.168.1.20:8000/files/",
                "files": [{ "path": "mods/a.jar", "sha256": SHA256_A, "size": 100 }]
            }),
        );
        assert_eq!(
            detect_new_hosts(&http_binding, &http_signed.manifest, &http_url),
            vec![SignedHostInfo {
                host: "192.168.1.20".into(),
                encrypted: false,
                lan: true,
                role: SignedHostRole::Files,
            }]
        );
    }

    #[tokio::test]
    async fn build_signed_desired_skips_http_urls_under_https_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = facade(dir.path());
        let key = keypair();
        let url = Url::parse("https://pack.lotus.example.org/manifest.json").unwrap();
        let binding = base_binding(&key.public, &url);
        let manifest_with = |core: serde_json::Value, voice: serde_json::Value| {
            make_signed(
                &key,
                &url,
                json!({
                    "format": "petalfall-sync",
                    "requires": ["sync@1"],
                    "pack": { "id": "lotus", "name": "Lotus" },
                    "release": { "epoch": 1, "serial": 2 },
                    "game": { "minecraft": "1.21.1" },
                    "hosts": ["cdn.lotus.example.org"],
                    "groups": [
                        { "id": "shaders", "name": "光影", "default": false },
                        { "id": "voice", "name": "语音", "default": false }
                    ],
                    "files": [
                        { "path": "mods/core.jar", "sha256": SHA256_A, "size": 100,
                          "downloads": core },
                        { "path": "mods/voice.jar", "sha256": SHA256_B, "size": 40,
                          "group": "voice", "downloads": voice }
                    ]
                }),
            )
        };
        let https_voice = json!(["https://cdn.lotus.example.org/voice.jar"]);

        // 1. 所选内容里的文件只给了 http 地址：确认主机也下载不了，直接报错。
        let http_only = manifest_with(
            json!(["http://cdn.lotus.example.org/core.jar"]),
            https_voice.clone(),
        );
        let err = petalfall
            .build_signed_desired("Lotus", &binding, &http_only, true)
            .await
            .expect_err("HTTPS 清单里只给了 http 地址的文件应拒绝");
        match err {
            CoreError::SignedSync(SignedSyncError::HttpOnlyDownloads { path }) => {
                assert_eq!(path, "mods/core.jar");
            }
            other => panic!("期望 HttpOnlyDownloads，实际为 {other:?}"),
        }

        // 2. 同时给了 https 地址：下载列表只剩 https，已确认的主机不再要求确认。
        let mixed = manifest_with(
            json!([
                "http://cdn.lotus.example.org/core.jar",
                "https://cdn.lotus.example.org/core.jar"
            ]),
            https_voice,
        );
        let desired = petalfall
            .build_signed_desired("Lotus", &binding, &mixed, true)
            .await
            .unwrap();
        let core = desired
            .files
            .iter()
            .find(|f| f.path.as_str() == "mods/core.jar")
            .expect("mods/core.jar 应在期望状态里");
        match &core.fetch {
            FileFetch::Guarded { urls, .. } => {
                assert_eq!(
                    urls,
                    &vec!["https://cdn.lotus.example.org/core.jar".to_owned()]
                );
            }
            other => panic!("期望 FileFetch::Guarded，实际为 {other:?}"),
        }
        assert!(
            desired
                .signed
                .as_ref()
                .unwrap()
                .confirmed_hosts_add
                .is_empty()
        );

        // 3. 只给了 http 地址的文件在没选的组里：照常构建，期望状态里没有它。
        let unselected = manifest_with(
            json!(["https://cdn.lotus.example.org/core.jar"]),
            json!(["http://cdn.lotus.example.org/voice.jar"]),
        );
        let desired = petalfall
            .build_signed_desired("Lotus", &binding, &unselected, true)
            .await
            .unwrap();
        assert_eq!(
            desired
                .files
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            vec!["mods/core.jar"]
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

    const CF_SHA1: &str = "c000000000000000000000000000000000000001";

    /// `group` 组里有一个受限的 CurseForge 文件；[`base_binding`] 只选了光影组。
    fn restricted_in_group(key: &GeneratedKey, url: &Url, group: &str) -> SignedManifest {
        make_signed(
            key,
            url,
            json!({
                "format": "petalfall-sync",
                "requires": ["sync@1"],
                "pack": { "id": "lotus", "name": "Lotus" },
                "release": { "epoch": 1, "serial": 2 },
                "game": { "minecraft": "1.21.1" },
                "hosts": ["cdn.lotus.example.org"],
                "groups": [
                    { "id": "shaders", "name": "光影", "default": false },
                    { "id": "voice", "name": "语音", "default": false }
                ],
                "files": [
                    { "path": "mods/core.jar", "sha256": SHA256_A, "size": 100,
                      "downloads": ["https://cdn.lotus.example.org/core.jar"] },
                    {
                        "path": "shaderpacks/sky.zip",
                        "sha256": SHA256_B,
                        "sha1": CF_SHA1,
                        "size": 400,
                        "group": group,
                        "downloads": ["https://edge.forgecdn.net/files/5000/1/sky.zip"],
                        "curseforge": { "project": 50000, "file": 5000001, "restricted": true }
                    }
                ]
            }),
        )
    }

    async fn mount_restricted_cf_file(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [{
                "id": 5000001,
                "modId": 50000,
                "displayName": "sky.zip",
                "fileName": "sky.zip",
                "hashes": [{ "value": CF_SHA1, "algo": 1 }],
                "fileLength": 400,
                "downloadUrl": null,
                "fileStatus": 4,
                "isAvailable": true,
            }] })))
            .mount(server)
            .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn build_signed_desired_requires_restricted_download_setting_for_selected_content() {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        mount_restricted_cf_file(&server).await;
        let mut petalfall = facade(dir.path())
            .with_curseforge_key("test-key")
            .with_curseforge_base(server.uri());
        let key = keypair();
        let url = Url::parse("https://pack.lotus.example.org/manifest.json").unwrap();
        let binding = base_binding(&key.public, &url);
        let selected = restricted_in_group(&key, &url, "shaders");

        // 1. 设置关着、受限文件在已选组里：报错，不去平台核对。
        let err = petalfall
            .build_signed_desired("Lotus", &binding, &selected, false)
            .await
            .expect_err("所选内容有受限的 CurseForge 文件且设置关着时应拒绝");
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::RestrictedFilesDisabled { count: 1 })
        ));
        assert!(server.received_requests().await.unwrap().is_empty());

        // 2. 受限文件只在没选的组里：照常构建，期望状态里没有它。
        let unselected = restricted_in_group(&key, &url, "voice");
        let desired = petalfall
            .build_signed_desired("Lotus", &binding, &unselected, false)
            .await
            .unwrap();
        assert_eq!(
            desired
                .files
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            vec!["mods/core.jar"]
        );

        // 3. 设置开着：受限文件进期望状态，经 CurseForge 核对记为平台文件。
        petalfall.set_download_restricted_curseforge_files(true);
        let desired = petalfall
            .build_signed_desired("Lotus", &binding, &selected, false)
            .await
            .unwrap();
        let sky = desired
            .files
            .iter()
            .find(|f| f.path.as_str() == "shaderpacks/sky.zip")
            .expect("受限文件应在期望状态里");
        match &sky.fetch {
            FileFetch::Guarded {
                urls,
                platform_verified,
                ..
            } => {
                assert_eq!(
                    urls,
                    &vec!["https://edge.forgecdn.net/files/5000/1/sky.zip".to_owned()]
                );
                assert!(*platform_verified);
            }
            other => panic!("期望 FileFetch::Guarded，实际为 {other:?}"),
        }
    }

    #[test]
    fn host_policy_and_new_hosts_skip_http_under_https_and_prevent_lan_and_group_leak() {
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
                "hosts": ["cdn.lotus.example.org", "unselected.lotus.example.org", "192.168.1.20"],
                "groups": [
                    { "id": "shaders", "name": "光影", "default": false },
                    { "id": "lan-extra", "name": "局域网扩展", "default": false }
                ],
                "files": [
                    {
                        "path": "mods/core.jar",
                        "sha256": SHA256_A,
                        "size": 100,
                        "downloads": ["http://cdn.lotus.example.org/core.jar"]
                    },
                    {
                        "path": "mods/lan.jar",
                        "sha256": SHA256_B,
                        "size": 50,
                        "group": "lan-extra",
                        "downloads": ["http://192.168.1.20:8000/lan.jar", "https://unselected.lotus.example.org/lan.jar"]
                    }
                ]
            }),
        );

        // 1. HTTPS 清单下的 http 地址不会被请求，已确认主机出现 http 地址也不进确认，更不会标成不加密。
        let hosts = detect_new_hosts(&binding, &signed.manifest, &url);
        assert!(
            hosts.iter().all(|h| h.host != "cdn.lotus.example.org"),
            "已确认主机的 http 地址不应触发确认：{hosts:?}"
        );
        assert!(
            hosts.iter().all(|h| h.encrypted),
            "HTTPS 清单下不应列出不加密的主机：{hosts:?}"
        );

        // 2. HostPolicy：allow_lan 严格取 binding.allow_lan (false)，allow_http 严格取 manifest_url 协议 (false)，
        //    且不纳入未勾选可选组的主机。
        let selected_groups = effective_selected_groups(&binding, &signed.manifest);
        let selected_set: BTreeSet<&str> = selected_groups.iter().map(String::as_str).collect();
        let policy =
            host_policy_for_manifest(&url, &binding, &signed.manifest, &selected_set, true);
        assert!(
            !policy.allow_lan(),
            "公网订阅绝不能被文件 URL 放大 allow_lan"
        );
        assert!(
            !policy.allow_http(),
            "HTTPS 订阅绝不能被单个 http 文件 URL 全局打开 allow_http"
        );
        assert!(
            policy
                .admits(&Url::parse("https://cdn.lotus.example.org/core.jar").unwrap())
                .is_ok()
        );
        assert!(
            policy
                .admits(&Url::parse("http://cdn.lotus.example.org/core.jar").unwrap())
                .is_err()
        );
        assert!(
            policy
                .admits(&Url::parse("https://unselected.lotus.example.org/lan.jar").unwrap())
                .is_err(),
            "未勾选可选组主机不应进入下载白名单"
        );
        assert!(
            policy
                .admits(&Url::parse("http://192.168.1.20:8000/lan.jar").unwrap())
                .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn not_verified_notice_names_applied_version_not_target() {
        const INSTANCE: &str = "Lotus";
        const BAD_SHA1: &str = "1111111111111111111111111111111111111111";

        /// 已应用 1.0.0（#1）的实例对着服务器上的 1.1.0（#2）跑一次启动前检查。
        async fn run_gate(
            url: &Url,
            key: &SignerKey,
            isolation: IsolationPolicy,
            revocations: Option<&RevocationList>,
        ) -> PackGateVerdict {
            let tmp = tempfile::tempdir().unwrap();
            let mut petalfall = facade(tmp.path());
            petalfall.set_isolation_policy(isolation);
            let dir = tmp.path().join("mc").join("versions").join(INSTANCE);
            tokio::fs::create_dir_all(dir.join(PETALFALL_META_DIR))
                .await
                .unwrap();
            let version_json = json!({
                "id": INSTANCE,
                "inheritsFrom": "1.20.1",
                "type": "release",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries": [{"name": "net.fabricmc:fabric-loader:0.15.11"}]
            });
            tokio::fs::write(
                dir.join(format!("{INSTANCE}.json")),
                version_json.to_string(),
            )
            .await
            .unwrap();
            let mut binding = base_binding(key, url);
            binding.allow_lan = true;
            write_binding(&dir, &binding).await.unwrap();
            save_state(
                &dir,
                &SyncState {
                    format: SYNC_STATE_FORMAT,
                    established: Lenient::Known(Established::Import),
                    established_at: 1_767_225_600_000,
                    pack: PackRecord {
                        platform: None,
                        project_id: None,
                        version: Some(VersionRef {
                            version_id: "signed-1-1".into(),
                            version_number: Some("1.0.0".into()),
                            name: Some("Lotus".into()),
                            published_at: None,
                        }),
                        sha512: None,
                        size: None,
                        hash_source: Lenient::Known(HashSource::Computed),
                        minecraft: "1.20.1".into(),
                        loader: None,
                        extra: Default::default(),
                    },
                    files: Vec::new(),
                    extra: Default::default(),
                },
            )
            .await
            .unwrap();

            petalfall
                .signed_pack_gate(
                    INSTANCE,
                    &dir,
                    binding,
                    GateMode::Full,
                    revocations,
                    &SwitchState::default(),
                    Duration::from_secs(5),
                    Duration::from_secs(5),
                    DateTime::from_timestamp_millis(1_770_000_000_000).unwrap(),
                )
                .await
                .unwrap()
                .verdict
        }

        let server = MockServer::start().await;
        let url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let key = keypair();
        let bytes = serde_json::to_vec_pretty(&json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "Lotus" },
            "release": { "epoch": 1, "serial": 2, "version": "1.1.0" },
            "game": { "minecraft": "1.20.1" },
            "files_base": format!("{}/files/", server.uri()),
            "files": [
                { "path": "mods/new.jar", "sha256": SHA256_A, "sha1": BAD_SHA1, "size": 100 }
            ]
        }))
        .unwrap();
        let comment = trusted_comment_for(&parse_sync_manifest(&bytes, &url).unwrap());
        let sig = sign_detached(&key.secret, PASS, &bytes, &comment).unwrap();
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
        let revoked_new_file = RevocationList {
            serial: 1,
            issued_at: "2026-06-01T00:00:00Z".into(),
            projects: Vec::new(),
            versions: Vec::new(),
            hashes: vec![RevokedHash {
                sha1: Some(BAD_SHA1.into()),
                sha512: None,
            }],
            signer_keys: Vec::new(),
            switches: Vec::new(),
        };
        let applied_notice = PackGateVerdict::Proceed {
            notice: Some(PackGateNotice::NotVerified {
                version_label: "1.0.0".into(),
            }),
            signed: Some(SignedCheck::default()),
        };

        // 计划算得出时，要更新的是新版本 1.1.0。
        match run_gate(&url, &key.public, IsolationPolicy::All, None).await {
            PackGateVerdict::Update { version_label, .. }
            | PackGateVerdict::Confirm { version_label, .. } => {
                assert_eq!(version_label, "1.1.0");
            }
            other => panic!("期望更新或确认 1.1.0，实际为 {other:?}"),
        }

        // 不隔离时算计划报错、新版本含被吊销的文件：都按当前版本启动，通知写已应用的 1.0.0。
        let cases = [
            (IsolationPolicy::Disabled, None),
            (IsolationPolicy::All, Some(&revoked_new_file)),
        ];
        for (isolation, revocations) in cases {
            assert_eq!(
                run_gate(&url, &key.public, isolation, revocations).await,
                applied_notice,
                "isolation={isolation:?} revoked={}",
                revocations.is_some()
            );
        }

        // 账本没有对得上的版本号时退回已应用的序号。
        let binding = base_binding(&key.public, &url);
        assert_eq!(applied_version_label(&binding, None), "#1");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gate_blocks_update_with_restricted_files_when_setting_is_off() {
        const INSTANCE: &str = "Lotus";

        async fn run_gate(
            server: &MockServer,
            url: &Url,
            key: &SignerKey,
            allowed: bool,
        ) -> PackGateVerdict {
            let tmp = tempfile::tempdir().unwrap();
            let mut petalfall = facade(tmp.path())
                .with_curseforge_key("test-key")
                .with_curseforge_base(server.uri());
            petalfall.set_isolation_policy(IsolationPolicy::All);
            petalfall.set_download_restricted_curseforge_files(allowed);
            let dir = tmp.path().join("mc").join("versions").join(INSTANCE);
            tokio::fs::create_dir_all(dir.join(PETALFALL_META_DIR))
                .await
                .unwrap();
            tokio::fs::write(
                dir.join(format!("{INSTANCE}.json")),
                json!({
                    "id": INSTANCE,
                    "inheritsFrom": "1.20.1",
                    "type": "release",
                    "mainClass": "net.minecraft.client.main.Main",
                    "libraries": []
                })
                .to_string(),
            )
            .await
            .unwrap();
            let mut binding = base_binding(key, url);
            binding.allow_lan = true;
            write_binding(&dir, &binding).await.unwrap();

            petalfall
                .signed_pack_gate(
                    INSTANCE,
                    &dir,
                    binding,
                    GateMode::Full,
                    None,
                    &SwitchState::default(),
                    Duration::from_secs(5),
                    Duration::from_secs(10),
                    DateTime::from_timestamp_millis(1_770_000_000_000).unwrap(),
                )
                .await
                .unwrap()
                .verdict
        }

        let server = MockServer::start().await;
        let url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let key = keypair();
        let bytes = serde_json::to_vec_pretty(&json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "Lotus" },
            "release": { "epoch": 1, "serial": 2, "version": "1.1.0" },
            "game": { "minecraft": "1.20.1" },
            "groups": [{ "id": "extras", "name": "附加内容", "default": false }],
            "files": [{
                "path": "shaderpacks/sky.zip",
                "sha256": SHA256_B,
                "sha1": CF_SHA1,
                "size": 400,
                "downloads": ["https://edge.forgecdn.net/files/5000/1/sky.zip"],
                "curseforge": { "project": 50000, "file": 5000001, "restricted": true }
            }]
        }))
        .unwrap();
        let comment = trusted_comment_for(&parse_sync_manifest(&bytes, &url).unwrap());
        let sig = sign_detached(&key.secret, PASS, &bytes, &comment).unwrap();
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
        mount_restricted_cf_file(&server).await;

        assert_eq!(
            run_gate(&server, &url, &key.public, false).await,
            PackGateVerdict::Confirm {
                version_id: "signed-1-2".into(),
                version_label: "1.1.0".into(),
                plan_digest: String::new(),
                reasons: Vec::new(),
                summary: PlanSummary::default(),
                signed: Some(SignedCheck {
                    confirm: Vec::new(),
                    block: Some(SignedBlock::RestrictedFilesDisabled { count: 1 }),
                    // 拦下之前收集到的通知要一并带出：换钥这类通知只在这一次检查里出现。
                    notices: vec![SignedNotice::NewGroups {
                        groups: vec![SignedGroupInfo {
                            id: "extras".into(),
                            name: "附加内容".into(),
                            summary: None,
                            default: false,
                            files: 0,
                            bytes: 0,
                            restricted_files: 0,
                        }],
                    }],
                    update_notes: None,
                }),
            }
        );

        match run_gate(&server, &url, &key.public, true).await {
            PackGateVerdict::Update {
                version_id,
                version_label,
                plan_digest,
                ..
            } => {
                assert_eq!(version_id, "signed-1-2");
                assert_eq!(version_label, "1.1.0");
                assert!(!plan_digest.is_empty());
            }
            other => panic!("设置开着时应照常更新，实际为 {other:?}"),
        }
    }
}
