//! 自托管签名整合包的文件来源判定、门面层补充核对与主机策略组装。
//!
//! 规则：
//! - 只有全部下载地址位于 `https://cdn.modrinth.com`、提供 `sha1`、向 Modrinth 批量反查到可见版本、
//!   且该版本中同 `sha1` 文件的地址主机同为 `cdn.modrinth.com` 的文件才计为 [`FileSource::Platform`]；
//!   其余（含 GitHub、GitLab、CurseForge 与服主自托管）一律计为 [`FileSource::Owner`]。
//! - Modrinth 不可达或报错时全部退回 [`FileSource::Owner`] 并置 `platform_checked = false`，
//!   由确认页如实告知未能向 Modrinth 核对。

#![allow(dead_code)]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use petalfall_base::net_guard::HostPolicy;
use petalfall_download::Error as DownloadError;
use petalfall_install::GameLayout;
use petalfall_modpack::sync_manifest::{
    SIGNED_PLATFORM_HOSTS, SIGNED_REDIRECT_HOSTS, SyncFile, SyncManifest, SyncManifestError,
};
use petalfall_modplatform::ModrinthVersion;
use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::SignedSyncError;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::pack_landing::{fold_case, protected_landing};
use crate::servers::parse_server_address;

/// 唯一可经反查计为「来自平台」的 Modrinth 文件分发主机。
const MODRINTH_CDN_HOST: &str = "cdn.modrinth.com";
/// 一次 `POST /version_files` 携带的 SHA-1 上限，避免请求体与响应过大。
const HASHES_BATCH: usize = 500;

/// 清单文件的来源分类：平台已核对文件或服主自供文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileSource {
    Platform,
    Owner,
}

/// 整份清单的逐文件来源判定结果（`sources` 与 `manifest.files` 一一对应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Classification {
    pub sources: Vec<FileSource>,
    pub platform_checked: bool,
}

impl Petalfall {
    /// 判定清单中每个文件的来源（平台已核对或服主自供）。
    ///
    /// Modrinth 连不上或返回错误时全部记为 [`FileSource::Owner`] 并置 `platform_checked = false`。
    pub(crate) async fn classify_signed_files(
        &self,
        manifest: &SyncManifest,
    ) -> Result<Classification> {
        let mut candidates: Vec<Option<String>> = Vec::with_capacity(manifest.files.len());
        let mut unique_hashes: BTreeSet<String> = BTreeSet::new();

        for file in &manifest.files {
            let candidate =
                if !file.downloads.is_empty() && file.downloads.iter().all(is_modrinth_cdn) {
                    file.sha1.as_deref().map(str::to_ascii_lowercase)
                } else {
                    None
                };
            if let Some(ref sha1) = candidate {
                unique_hashes.insert(sha1.clone());
            }
            candidates.push(candidate);
        }

        if unique_hashes.is_empty() {
            return Ok(Classification {
                sources: vec![FileSource::Owner; manifest.files.len()],
                platform_checked: true,
            });
        }

        let hashes: Vec<String> = unique_hashes.into_iter().collect();
        let client = self.modrinth_client();
        let mut found: HashMap<String, ModrinthVersion> = HashMap::new();

        for batch in hashes.chunks(HASHES_BATCH) {
            let fetch = client.versions_by_hashes(batch);
            let result = match self.cancel_token() {
                Some(token) => match token.run_until_cancelled(fetch).await {
                    Some(result) => result,
                    None => return Err(CoreError::Download(DownloadError::Cancelled)),
                },
                None => fetch.await,
            };
            match result {
                Ok(versions) => {
                    found.extend(
                        versions
                            .into_iter()
                            .map(|(hash, version)| (hash.to_ascii_lowercase(), version)),
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        error = ?err,
                        "向 Modrinth 核对签名整合包文件来源失败，已全部记为服主提供"
                    );
                    return Ok(Classification {
                        sources: vec![FileSource::Owner; manifest.files.len()],
                        platform_checked: false,
                    });
                }
            }
        }

        let sources = candidates
            .into_iter()
            .zip(&manifest.files)
            .map(|(candidate, manifest_file)| match candidate {
                Some(sha1)
                    if found.get(&sha1).is_some_and(|version| {
                        is_verified_modrinth_version(version, &sha1, manifest_file)
                    }) =>
                {
                    FileSource::Platform
                }
                _ => FileSource::Owner,
            })
            .collect();

        Ok(Classification {
            sources,
            platform_checked: true,
        })
    }
}

/// core 这一层的补充核对：`servers` 的地址过 [`parse_server_address`]，路径过受保护路径判定与大小写折叠去重。
pub(crate) fn check_signed_manifest(manifest: &SyncManifest, instance_name: &str) -> Result<()> {
    for server in &manifest.servers {
        if let Err(err) = parse_server_address(&server.address) {
            return Err(
                SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                    "服务器地址无效（{}）：{err}",
                    server.address
                )))
                .into(),
            );
        }
    }

    // `protected_landing` 只从 `GameLayout` 取与实例同名的版本文件名，不访问磁盘。
    let layout = GameLayout::new("game");
    let mut seen_paths = HashSet::with_capacity(manifest.files.len());
    for file in &manifest.files {
        if protected_landing(&layout, instance_name, &file.path).is_some() {
            return Err(
                SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                    "文件路径落在受保护位置：{}",
                    file.path.as_str()
                )))
                .into(),
            );
        }
        let folded = fold_case(file.path.as_str());
        if !seen_paths.insert(folded) {
            return Err(
                SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                    "存在大小写折叠后重复的文件路径：{}",
                    file.path.as_str()
                )))
                .into(),
            );
        }
    }

    Ok(())
}

/// 组装本次请求与下载允许的主机策略：清单自身主机 ∪ `hosts`（已确认主机或清单 `hosts`）∪ 平台主机 ∪ 跳转目标。
pub(crate) fn host_policy_for(
    manifest_url: &Url,
    hosts: &[String],
    allow_lan: bool,
) -> Arc<HostPolicy> {
    let allow_http = manifest_url.scheme().eq_ignore_ascii_case("http");
    let all_hosts = manifest_url
        .host_str()
        .map(str::to_owned)
        .into_iter()
        .chain(hosts.iter().cloned())
        .chain(SIGNED_PLATFORM_HOSTS.iter().map(|host| (*host).to_owned()))
        .chain(SIGNED_REDIRECT_HOSTS.iter().map(|host| (*host).to_owned()));
    Arc::new(HostPolicy::new(all_hosts, allow_lan, allow_http))
}

fn is_modrinth_cdn(url: &Url) -> bool {
    url.scheme().eq_ignore_ascii_case("https")
        && url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(MODRINTH_CDN_HOST))
}

fn is_verified_modrinth_version(
    version: &ModrinthVersion,
    sha1_lower: &str,
    manifest_file: &SyncFile,
) -> bool {
    // 严格 fail-closed：仅放行明确标记为 listed 的版本，缺 status（None）或非 listed 一律退回 Owner。
    if version.status.as_deref() != Some("listed") {
        return false;
    }
    if manifest_file.downloads.is_empty() {
        return false;
    }
    version.files.iter().any(|file| {
        let hash_matches = file
            .hashes
            .sha1
            .as_deref()
            .is_some_and(|hash| hash.eq_ignore_ascii_case(sha1_lower));
        if !hash_matches || file.size != manifest_file.size {
            return false;
        }
        let Ok(modrinth_url) = Url::parse(&file.url) else {
            return false;
        };
        is_modrinth_cdn(&modrinth_url)
            && manifest_file
                .downloads
                .iter()
                .all(|download| download == &modrinth_url)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use petalfall_modpack::SafeRelativePath;
    use petalfall_modpack::sync_manifest::parse_sync_manifest;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const SHA256_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA256_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHA256_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const SHA256_D: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    const SHA256_E: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const SHA256_F: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

    const SHA1_A: &str = "1111111111111111111111111111111111111111";
    const SHA1_B: &str = "2222222222222222222222222222222222222222";
    const SHA1_C: &str = "3333333333333333333333333333333333333333";

    fn sample_manifest(files: serde_json::Value, servers: serde_json::Value) -> SyncManifest {
        let url = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus-pack", "name": "Lotus Pack" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "files_base": "https://pack.example.org/files/",
            "files": files,
            "servers": servers,
        });
        parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &url).unwrap()
    }

    fn test_facade(root: &std::path::Path, modrinth_base: &str) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("game"),
        )
        .with_modrinth_base(modrinth_base)
    }

    fn modrinth_version_json(
        id: &str,
        status: &str,
        sha1: &str,
        file_url: &str,
    ) -> serde_json::Value {
        json!({
            "id": id,
            "project_id": "proj1",
            "name": "1.0.0",
            "version_number": "1.0.0",
            "version_type": "release",
            "date_published": "2026-01-01T00:00:00Z",
            "status": status,
            "files": [{
                "hashes": { "sha1": sha1 },
                "url": file_url,
                "filename": "mod.jar",
                "primary": true,
                "size": 100
            }]
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_distinguishes_platform_and_owner() {
        let server = MockServer::start().await;
        let body = json!({
            SHA1_A: modrinth_version_json(
                "ver-a",
                "listed",
                SHA1_A,
                "https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar",
            ),
            SHA1_C: modrinth_version_json(
                "ver-c",
                "listed",
                SHA1_C,
                "https://other.example.org/c.jar",
            ),
        });
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let manifest = sample_manifest(
            json!([
                {
                    "path": "mods/a.jar",
                    "sha256": SHA256_A,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar"],
                },
                {
                    "path": "mods/b.jar",
                    "sha256": SHA256_B,
                    "sha1": SHA1_B,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj2/versions/ver-b/b.jar"],
                },
                {
                    "path": "mods/c.jar",
                    "sha256": SHA256_C,
                    "sha1": SHA1_C,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj3/versions/ver-c/c.jar"],
                },
                {
                    "path": "mods/d.jar",
                    "sha256": SHA256_D,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": ["https://edge.forgecdn.net/files/1/2/d.jar"],
                },
                {
                    "path": "mods/e.jar",
                    "sha256": SHA256_E,
                    "size": 100,
                    "downloads": ["https://github.com/org/repo/releases/download/v1/e.jar"],
                },
                {
                    "path": "mods/f.jar",
                    "sha256": SHA256_F,
                    "sha1": SHA1_A,
                    "size": 100,
                }
            ]),
            json!([]),
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade.classify_signed_files(&manifest).await.unwrap();
        assert!(classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![
                FileSource::Platform,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_marks_all_owner_and_unchecked_on_modrinth_500() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let manifest = sample_manifest(
            json!([
                {
                    "path": "mods/a.jar",
                    "sha256": SHA256_A,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar"],
                },
                {
                    "path": "mods/f.jar",
                    "sha256": SHA256_F,
                    "size": 100,
                }
            ]),
            json!([]),
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade.classify_signed_files(&manifest).await.unwrap();
        assert!(!classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![FileSource::Owner, FileSource::Owner]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_skips_network_when_no_modrinth_candidates() {
        let server = MockServer::start().await;
        let manifest = sample_manifest(
            json!([
                {
                    "path": "mods/custom.jar",
                    "sha256": SHA256_A,
                    "size": 100,
                }
            ]),
            json!([]),
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade.classify_signed_files(&manifest).await.unwrap();
        assert!(classified.platform_checked);
        assert_eq!(classified.sources, vec![FileSource::Owner]);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn check_signed_manifest_validates_servers_and_protected_paths() {
        let ok = sample_manifest(
            json!([
                { "path": "mods/a.jar", "sha256": SHA256_A, "size": 10 }
            ]),
            json!([{ "name": "主服", "address": "mc.example.org:25565" }]),
        );
        assert!(check_signed_manifest(&ok, "Weekend").is_ok());

        let bad_server = sample_manifest(
            json!([]),
            json!([{ "name": "坏服", "address": "mc.example.org:99999" }]),
        );
        let err = check_signed_manifest(&bad_server, "Weekend").unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
        ));

        let mut protected = sample_manifest(
            json!([{ "path": "mods/a.jar", "sha256": SHA256_A, "size": 10 }]),
            json!([]),
        );
        protected.files[0].path = SafeRelativePath::new("saves/World/level.dat").unwrap();
        let err = check_signed_manifest(&protected, "Weekend").unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
        ));

        protected.files[0].path = SafeRelativePath::new("WEEKEND.json").unwrap();
        let err = check_signed_manifest(&protected, "Weekend").unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
        ));
    }

    #[test]
    fn host_policy_for_combines_manifest_custom_platform_and_redirects() {
        let https_url = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let policy = host_policy_for(&https_url, &["files.example.org".into()], false);
        assert!(!policy.allow_lan());
        assert!(!policy.allow_http());
        assert!(policy.admits(&https_url).is_ok());
        assert!(
            policy
                .admits(&Url::parse("https://files.example.org/a").unwrap())
                .is_ok()
        );
        for host in SIGNED_PLATFORM_HOSTS
            .iter()
            .chain(SIGNED_REDIRECT_HOSTS.iter())
        {
            let url = Url::parse(&format!("https://{host}/file")).unwrap();
            assert!(policy.admits(&url).is_ok(), "{host} 应在策略内");
        }
        assert!(
            policy
                .admits(&Url::parse("http://pack.example.org/manifest.json").unwrap())
                .is_err()
        );

        let http_lan = Url::parse("http://192.168.1.20:8000/manifest.json").unwrap();
        let lan_policy = host_policy_for(&http_lan, &[], true);
        assert!(lan_policy.allow_lan());
        assert!(lan_policy.allow_http());
        assert!(lan_policy.admits(&http_lan).is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_falls_back_to_owner_on_fake_url_size_mismatch_or_missing_status()
    {
        let server = MockServer::start().await;
        let missing_status = json!({
            "id": "ver-missing-status",
            "project_id": "proj-missing",
            "name": "1.0.0",
            "version_number": "1.0.0",
            "version_type": "release",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": { "sha1": SHA1_B },
                "url": "https://cdn.modrinth.com/data/proj-missing/versions/ver-missing-status/b.jar",
                "filename": "b.jar",
                "primary": true,
                "size": 100
            }]
        });
        let body = json!({
            SHA1_A: modrinth_version_json(
                "ver-a",
                "listed",
                SHA1_A,
                "https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar",
            ),
            SHA1_B: missing_status,
            SHA1_C: modrinth_version_json(
                "ver-c",
                "unlisted",
                SHA1_C,
                "https://cdn.modrinth.com/data/proj3/versions/ver-c/c.jar",
            ),
        });
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let manifest = sample_manifest(
            json!([
                // 0: 假 URL（同为 cdn.modrinth.com 但非该 Modrinth 文件实际 URL），应退回 Owner。
                {
                    "path": "mods/fake-url.jar",
                    "sha256": SHA256_A,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/fake/404.jar"],
                },
                // 1: 大小不符（Modrinth 文件为 100，清单声称 200），应退回 Owner。
                {
                    "path": "mods/wrong-size.jar",
                    "sha256": SHA256_B,
                    "sha1": SHA1_A,
                    "size": 200,
                    "downloads": ["https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar"],
                },
                // 2: Modrinth 响应缺失 status（None），fail-closed 退回 Owner。
                {
                    "path": "mods/missing-status.jar",
                    "sha256": SHA256_C,
                    "sha1": SHA1_B,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj-missing/versions/ver-missing-status/b.jar"],
                },
                // 3: Modrinth 版本状态为 unlisted，退回 Owner。
                {
                    "path": "mods/unlisted.jar",
                    "sha256": SHA256_D,
                    "sha1": SHA1_C,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj3/versions/ver-c/c.jar"],
                },
                // 4: 多个下载地址混入伪造地址，并非全部匹配 Modrinth 文件 URL，退回 Owner。
                {
                    "path": "mods/mixed-urls.jar",
                    "sha256": SHA256_E,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": [
                        "https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar",
                        "https://cdn.modrinth.com/fake/fallback.jar"
                    ],
                },
                // 5: URL（带默认端口规范化后相等）、大小、sha1 与 listed 全部吻合，判为 Platform。
                {
                    "path": "mods/verified.jar",
                    "sha256": SHA256_F,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": ["https://CDN.MODRINTH.COM:443/data/proj1/versions/ver-a/a.jar"],
                }
            ]),
            json!([]),
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade.classify_signed_files(&manifest).await.unwrap();
        assert!(classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Platform,
            ]
        );
    }
}
