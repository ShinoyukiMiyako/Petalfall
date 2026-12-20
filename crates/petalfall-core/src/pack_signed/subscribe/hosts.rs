use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;
use std::time::Duration;

use petalfall_base::net_guard::is_lan_ip;
use petalfall_modpack::sync_manifest::{SIGNED_PLATFORM_HOSTS, SyncManifest};
use reqwest::Url;

use super::super::classify::manifest_allows_http;
use super::{SignedHostInfo, SignedHostRole};

/// 预览阶段对域名做本地局域网地址探测的时限（仅用于确认页局域网标记，超时按非局域网处理）。
pub(super) const LAN_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// 收集确认页展示的非平台主机列表：清单主机排首（`Manifest`），其余非平台文件主机按字母序排后（`Files`）。
pub(super) async fn collect_preview_hosts(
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
pub(super) fn collect_confirmed_hosts(manifest_url: &Url, manifest: &SyncManifest) -> Vec<String> {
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

pub(super) fn is_platform_host(host: &str) -> bool {
    SIGNED_PLATFORM_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

pub(super) fn normalized_url_host(url: &Url) -> Option<String> {
    url.host_str().map(normalize_host_text)
}

pub(super) fn normalize_host_text(raw: &str) -> String {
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

pub(super) async fn is_url_lan(url: &Url) -> bool {
    let Some(host) = normalized_url_host(url) else {
        return false;
    };
    let port = url.port_or_known_default().unwrap_or(443);
    is_host_str_lan(&host, port).await
}

pub(super) async fn is_host_str_lan(host: &str, port: u16) -> bool {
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
