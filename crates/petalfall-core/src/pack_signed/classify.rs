//! 自托管签名整合包的文件来源判定、门面层补充核对与主机策略组装。
//!
//! 规则：
//! - 全部下载地址位于 `https://cdn.modrinth.com`、提供 `sha1`、向 Modrinth 批量反查到可见版本、
//!   且该版本中同 `sha1` 文件的地址主机同为 `cdn.modrinth.com` 的文件计为 [`FileSource::Platform`]。
//! - 标了 `curseforge` 出处、提供 `sha1`、全部下载地址位于 CurseForge CDN 的文件，向 CurseForge 按文件号核对
//!   工程号、状态、SHA-1、大小与地址都相符的，同样计为 [`FileSource::Platform`]。
//! - 其余（含 GitHub、GitLab 与服主自托管）一律计为 [`FileSource::Owner`]。
//! - 某一侧不可达、报错（CurseForge 一侧还有没配 key 与超时）时，只把那一侧的候选退回 [`FileSource::Owner`]，
//!   另一侧核对出的结果照用，并置 `platform_checked = false`，由确认页如实告知未能核对。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use petalfall_base::net_guard::HostPolicy;
use petalfall_download::Error as DownloadError;
use petalfall_install::GameLayout;
use petalfall_modpack::sync_manifest::{
    SIGNED_PLATFORM_HOSTS, SIGNED_REDIRECT_HOSTS, SyncCurseForgeRef, SyncFile, SyncManifest,
    SyncManifestError,
};
use petalfall_modplatform::{
    CurseForgeClient, CurseForgeFile, CurseForgeFileState, ModrinthVersion,
};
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
/// CurseForge 文件分发主机：平台给的地址落在 edge，拼出的地址也在 edge，edge 再跳到 mediafilez。
const CURSEFORGE_CDN_HOSTS: [&str; 2] = ["edge.forgecdn.net", "mediafilez.forgecdn.net"];
/// 一次 `POST /v1/mods/files` 携带的文件号上限，与导入 CurseForge 整合包时的批量一致。
const CURSEFORGE_FILES_BATCH: usize = 200;
/// 向 CurseForge 核对来源的总时限。启动前检查算计划只有 15 秒，来源只影响统计与账本里的来源记录，
/// 平台慢的时候宁可按服主提供记，也不能把更新拖成「未能核对」。
const CURSEFORGE_CHECK_BUDGET: Duration = Duration::from_secs(5);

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

/// 一侧平台的核对结果：核对为平台文件的下标，以及这一侧是否核对成功（没有候选也算成功）。
struct PlatformCheck {
    platform: Vec<usize>,
    checked: bool,
}

impl PlatformCheck {
    fn nothing_to_check() -> Self {
        Self {
            platform: Vec::new(),
            checked: true,
        }
    }

    fn unchecked() -> Self {
        Self {
            platform: Vec::new(),
            checked: false,
        }
    }
}

impl Petalfall {
    /// 判定清单中每个文件的来源（平台已核对或服主自供）。
    ///
    /// 某一侧平台连不上、报错（CurseForge 一侧还有没配 key 与超时）时，那一侧的候选记为 [`FileSource::Owner`]
    /// 并置 `platform_checked = false`，另一侧的结果不受影响。
    pub(crate) async fn classify_signed_files(
        &self,
        manifest: &SyncManifest,
    ) -> Result<Classification> {
        self.classify_signed_files_with(manifest, || self.curseforge_client())
            .await
    }

    /// [`Petalfall::classify_signed_files`] 的本体。`curseforge` 构造 CurseForge 客户端，只在有候选时调用；
    /// 有没有 key 取决于构建与进程环境，测试要稳定地造出「没有 key」只能从这里注入。
    async fn classify_signed_files_with(
        &self,
        manifest: &SyncManifest,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
    ) -> Result<Classification> {
        let (modrinth, curseforge) = tokio::join!(
            self.check_modrinth_sources(manifest),
            self.check_curseforge_sources(manifest, curseforge),
        );
        let (modrinth, curseforge) = (modrinth?, curseforge?);

        let mut sources = vec![FileSource::Owner; manifest.files.len()];
        for index in modrinth.platform.into_iter().chain(curseforge.platform) {
            sources[index] = FileSource::Platform;
        }
        Ok(Classification {
            sources,
            platform_checked: modrinth.checked && curseforge.checked,
        })
    }

    async fn check_modrinth_sources(&self, manifest: &SyncManifest) -> Result<PlatformCheck> {
        let candidates: Vec<(usize, String)> = manifest
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| {
                !file.downloads.is_empty() && file.downloads.iter().all(is_modrinth_cdn)
            })
            .filter_map(|(index, file)| {
                file.sha1
                    .as_deref()
                    .map(|sha1| (index, sha1.to_ascii_lowercase()))
            })
            .collect();
        if candidates.is_empty() {
            return Ok(PlatformCheck::nothing_to_check());
        }

        let hashes: Vec<String> = candidates
            .iter()
            .map(|(_, sha1)| sha1.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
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
                        "向 Modrinth 核对签名整合包文件来源失败，这部分文件记为服主提供"
                    );
                    return Ok(PlatformCheck::unchecked());
                }
            }
        }

        let platform = candidates
            .into_iter()
            .filter(|(index, sha1)| {
                found.get(sha1).is_some_and(|version| {
                    is_verified_modrinth_version(version, sha1, &manifest.files[*index])
                })
            })
            .map(|(index, _)| index)
            .collect();
        Ok(PlatformCheck {
            platform,
            checked: true,
        })
    }

    async fn check_curseforge_sources(
        &self,
        manifest: &SyncManifest,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
    ) -> Result<PlatformCheck> {
        let candidates: Vec<(usize, SyncCurseForgeRef)> = manifest
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                let marker = file.curseforge?;
                let on_cdn = file.sha1.is_some()
                    && !file.downloads.is_empty()
                    && file.downloads.iter().all(is_curseforge_cdn);
                on_cdn.then_some((index, marker))
            })
            .collect();
        if candidates.is_empty() {
            return Ok(PlatformCheck::nothing_to_check());
        }

        let client = match curseforge() {
            Ok(client) => client,
            Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing)) => {
                tracing::info!(
                    "未配置 CurseForge API key，签名整合包里标了 CurseForge 出处的文件记为服主提供"
                );
                return Ok(PlatformCheck::unchecked());
            }
            Err(other) => return Err(other),
        };

        let file_ids: Vec<u32> = candidates
            .iter()
            .map(|(_, marker)| marker.file)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let fetch = async {
            let mut found: HashMap<u32, CurseForgeFile> = HashMap::new();
            for batch in file_ids.chunks(CURSEFORGE_FILES_BATCH) {
                found.extend(
                    client
                        .get_files(batch)
                        .await?
                        .into_iter()
                        .map(|file| (file.id, file)),
                );
            }
            Ok::<_, petalfall_modplatform::Error>(found)
        };
        let budgeted = tokio::time::timeout(CURSEFORGE_CHECK_BUDGET, fetch);
        let outcome = match self.cancel_token() {
            Some(token) => match token.run_until_cancelled(budgeted).await {
                Some(outcome) => outcome,
                None => return Err(CoreError::Download(DownloadError::Cancelled)),
            },
            None => budgeted.await,
        };
        let found = match outcome {
            Ok(Ok(found)) => found,
            Ok(Err(err)) => {
                tracing::warn!(
                    error = ?err,
                    "向 CurseForge 核对签名整合包文件来源失败，这部分文件记为服主提供"
                );
                return Ok(PlatformCheck::unchecked());
            }
            Err(_) => {
                tracing::warn!(
                    budget_secs = CURSEFORGE_CHECK_BUDGET.as_secs(),
                    "向 CurseForge 核对签名整合包文件来源超时，这部分文件记为服主提供"
                );
                return Ok(PlatformCheck::unchecked());
            }
        };

        let platform = candidates
            .into_iter()
            .filter(|(index, marker)| {
                found.get(&marker.file).is_some_and(|file| {
                    is_verified_curseforge_file(file, *marker, &manifest.files[*index])
                })
            })
            .map(|(index, _)| index)
            .collect();
        Ok(PlatformCheck {
            platform,
            checked: true,
        })
    }

    /// 所选内容里有受限的 CurseForge 文件、而「自动下载受限的 CurseForge 文件」关着时，返回这类文件的个数。
    pub(crate) fn restricted_curseforge_blocked(
        &self,
        manifest: &SyncManifest,
        selected_groups: &BTreeSet<&str>,
    ) -> Option<u64> {
        if self.config().download_restricted_curseforge_files {
            return None;
        }
        let count = restricted_curseforge_count(manifest, selected_groups);
        (count > 0).then_some(count)
    }
}

/// 文件是否带「作者不允许第三方分发」的 CurseForge 标记。
pub(crate) fn is_restricted_curseforge(file: &SyncFile) -> bool {
    file.curseforge.is_some_and(|marker| marker.restricted)
}

/// 所选内容里依赖「自动下载受限的 CurseForge 文件」的文件数：不属于任何可选组的，加上属于选中可选组的。
pub(crate) fn restricted_curseforge_count(
    manifest: &SyncManifest,
    selected_groups: &BTreeSet<&str>,
) -> u64 {
    manifest
        .files
        .iter()
        .filter(|file| is_restricted_curseforge(file))
        .filter(|file| {
            file.group
                .as_deref()
                .is_none_or(|group| selected_groups.contains(group))
        })
        .count() as u64
}

/// 只有清单本身走 http 时才允许请求 http 地址：HTTPS 清单绝不降级为明文下载。
pub(crate) fn manifest_allows_http(manifest_url: &Url) -> bool {
    manifest_url.scheme().eq_ignore_ascii_case("http")
}

/// 订阅端实际会去请求的下载地址：顺序同 [`SyncFile::candidate_urls`]，HTTPS 清单下去掉 http 地址。
/// 主机确认、确认页的主机列表与下载列表都按它算，确认过的主机才与实际请求的主机一致。
pub(crate) fn usable_download_urls(
    file: &SyncFile,
    files_base: Option<&Url>,
    manifest_url: &Url,
) -> Vec<Url> {
    let allow_http = manifest_allows_http(manifest_url);
    file.candidate_urls(files_base)
        .into_iter()
        .filter(|url| allow_http || url.scheme().eq_ignore_ascii_case("https"))
        .collect()
}

/// 所选内容（不属于任何可选组的文件，加上选中可选组里的文件）中第一个一条可用下载地址都没有的文件路径。
/// 解析清单时已保证每个文件至少有一个候选地址，所以这里只会命中 HTTPS 清单里只给了 http 地址的文件。
pub(crate) fn first_http_only_file<'a>(
    manifest: &'a SyncManifest,
    manifest_url: &Url,
    selected_groups: &BTreeSet<&str>,
) -> Option<&'a str> {
    manifest
        .files
        .iter()
        .filter(|file| {
            file.group
                .as_deref()
                .is_none_or(|group| selected_groups.contains(group))
        })
        .find(|file| {
            usable_download_urls(file, manifest.files_base.as_ref(), manifest_url).is_empty()
        })
        .map(|file| file.path.as_str())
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
    let allow_http = manifest_allows_http(manifest_url);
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

fn is_curseforge_cdn(url: &Url) -> bool {
    url.scheme().eq_ignore_ascii_case("https")
        && url.host_str().is_some_and(|host| {
            CURSEFORGE_CDN_HOSTS
                .iter()
                .any(|known| host.eq_ignore_ascii_case(known))
        })
}

fn is_verified_curseforge_file(
    file: &CurseForgeFile,
    marker: SyncCurseForgeRef,
    manifest_file: &SyncFile,
) -> bool {
    if file.id != marker.file || file.mod_id != marker.project {
        return false;
    }
    if file.state() != CurseForgeFileState::Usable {
        return false;
    }
    let sha1_matches = match (file.sha1(), manifest_file.sha1.as_deref()) {
        (Some(platform), Some(listed)) => platform.eq_ignore_ascii_case(listed),
        _ => false,
    };
    if !sha1_matches || file.file_length != Some(manifest_file.size) {
        return false;
    }
    // 平台给的地址与按文件号拼的规范地址都认：发布时作者关着第三方分发、清单写了规范地址，之后作者打开了，
    // 平台开始给地址，清单里的文件仍是同一个。
    let platform_url = file
        .download_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .and_then(|url| Url::parse(url).ok());
    // 规范地址换到另一台 CDN 主机上是同一个文件。发布端在文件对象不带地址时照取地址接口给的写进清单，那个地址不保证
    // 落在规范地址所在的主机上；这里查到的文件对象同样不带地址，只能拿规范地址来比。
    let canonical_urls: Vec<Url> =
        CurseForgeClient::canonical_download_url(file.id, &file.file_name)
            .and_then(|url| Url::parse(&url).ok())
            .map(|canonical| {
                CURSEFORGE_CDN_HOSTS
                    .iter()
                    .filter_map(|host| {
                        let mut url = canonical.clone();
                        url.set_host(Some(host)).ok()?;
                        Some(url)
                    })
                    .collect()
            })
            .unwrap_or_default();
    !manifest_file.downloads.is_empty()
        && manifest_file.downloads.iter().all(|download| {
            platform_url.as_ref() == Some(download) || canonical_urls.contains(download)
        })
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

    const CF_SHA1_OK: &str = "a000000000000000000000000000000000000001";
    const CF_SHA1_RESTRICTED: &str = "a000000000000000000000000000000000000002";
    const CF_SHA1_OTHER: &str = "a00000000000000000000000000000000000000f";

    /// 指向 mock 的 CurseForge 客户端；只试一次，500 的用例不必等退避。
    fn cf_client(server: &MockServer) -> CurseForgeClient {
        CurseForgeClient::new(reqwest::Client::new(), "test-key")
            .with_base_url(server.uri())
            .with_retry(petalfall_base::retry::RetryPolicy {
                max_attempts: 1,
                ..Default::default()
            })
    }

    fn cf_file_json(
        id: u32,
        mod_id: u32,
        file_name: &str,
        sha1: &str,
        length: u64,
        download_url: Option<&str>,
        file_status: u8,
    ) -> serde_json::Value {
        json!({
            "id": id,
            "modId": mod_id,
            "displayName": file_name,
            "fileName": file_name,
            "hashes": [{ "value": sha1, "algo": 1 }],
            "fileLength": length,
            "downloadUrl": download_url,
            "fileStatus": file_status,
            "isAvailable": true,
        })
    }

    fn cf_manifest_file(
        path: &str,
        sha1: &str,
        size: u64,
        download: &str,
        project: u32,
        file: u32,
        restricted: bool,
    ) -> serde_json::Value {
        json!({
            "path": path,
            "sha256": SHA256_A,
            "sha1": sha1,
            "size": size,
            "downloads": [download],
            "curseforge": { "project": project, "file": file, "restricted": restricted },
        })
    }

    async fn cf_requests(server: &MockServer) -> usize {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().starts_with("/v1/"))
            .count()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_verifies_curseforge_marked_files() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [
                cf_file_json(6282838, 417702, "ok.jar", CF_SHA1_OK, 100,
                    Some("https://edge.forgecdn.net/files/6282/838/ok.jar"), 4),
                cf_file_json(5000001, 2, "restricted mod.jar", CF_SHA1_RESTRICTED, 100, None, 10),
                cf_file_json(5000002, 999, "wrong-project.jar", CF_SHA1_OK, 100, None, 4),
                cf_file_json(5000003, 3, "wrong-sha1.jar", CF_SHA1_OTHER, 100, None, 4),
                cf_file_json(5000004, 4, "wrong-size.jar", CF_SHA1_OK, 200, None, 4),
                cf_file_json(5000005, 5, "real.jar", CF_SHA1_OK, 100,
                    Some("https://edge.forgecdn.net/files/5000/5/real.jar"), 4),
                cf_file_json(5000006, 6, "withdrawn.jar", CF_SHA1_OK, 100, None, 7),
                cf_file_json(5000008, 8, "other-host.jar", CF_SHA1_OK, 100, None, 4),
            ] })))
            .mount(&server)
            .await;

        let manifest = sample_manifest(
            json!([
                // 0: 平台给了地址，各项相符。
                cf_manifest_file(
                    "mods/ok.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/6282/838/ok.jar",
                    417702,
                    6282838,
                    false
                ),
                // 1: 受限文件：平台不给地址，清单写按文件号拼的规范地址。
                cf_manifest_file(
                    "mods/restricted.jar",
                    CF_SHA1_RESTRICTED,
                    100,
                    "https://edge.forgecdn.net/files/5000/1/restricted%20mod.jar",
                    2,
                    5000001,
                    true
                ),
                // 2: 工程号对不上。
                cf_manifest_file(
                    "mods/wrong-project.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/5000/2/wrong-project.jar",
                    2,
                    5000002,
                    false
                ),
                // 3: SHA-1 对不上。
                cf_manifest_file(
                    "mods/wrong-sha1.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/5000/3/wrong-sha1.jar",
                    3,
                    5000003,
                    false
                ),
                // 4: 大小对不上。
                cf_manifest_file(
                    "mods/wrong-size.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/5000/4/wrong-size.jar",
                    4,
                    5000004,
                    false
                ),
                // 5: 地址既不是平台给的，也不是规范地址。
                cf_manifest_file(
                    "mods/wrong-url.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/5000/5/other.jar",
                    5,
                    5000005,
                    false
                ),
                // 6: 平台上已撤下。
                cf_manifest_file(
                    "mods/withdrawn.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/5000/6/withdrawn.jar",
                    6,
                    5000006,
                    false
                ),
                // 7: 平台没返回这个文件号。
                cf_manifest_file(
                    "mods/missing.jar",
                    CF_SHA1_OK,
                    100,
                    "https://edge.forgecdn.net/files/5000/7/missing.jar",
                    7,
                    5000007,
                    false
                ),
                // 8: 平台不给地址，清单里是规范地址在另一台 CDN 主机上的形态。
                cf_manifest_file(
                    "mods/other-host.jar",
                    CF_SHA1_OK,
                    100,
                    "https://mediafilez.forgecdn.net/files/5000/8/other-host.jar",
                    8,
                    5000008,
                    false
                ),
            ]),
            json!([]),
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade
            .classify_signed_files_with(&manifest, || Ok(cf_client(&server)))
            .await
            .unwrap();
        assert!(classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![
                FileSource::Platform,
                FileSource::Platform,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Owner,
                FileSource::Platform,
            ]
        );
        assert_eq!(cf_requests(&server).await, 1);
    }

    fn mixed_platform_manifest() -> SyncManifest {
        sample_manifest(
            json!([
                {
                    "path": "mods/a.jar",
                    "sha256": SHA256_A,
                    "sha1": SHA1_A,
                    "size": 100,
                    "downloads": ["https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar"],
                },
                cf_manifest_file("mods/ok.jar", CF_SHA1_OK, 100,
                    "https://edge.forgecdn.net/files/6282/838/ok.jar", 417702, 6282838, false),
            ]),
            json!([]),
        )
    }

    async fn mount_modrinth_a(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                SHA1_A: modrinth_version_json(
                    "ver-a",
                    "listed",
                    SHA1_A,
                    "https://cdn.modrinth.com/data/proj1/versions/ver-a/a.jar",
                ),
            })))
            .mount(server)
            .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_keeps_modrinth_results_when_curseforge_fails() {
        let server = MockServer::start().await;
        mount_modrinth_a(&server).await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade
            .classify_signed_files_with(&mixed_platform_manifest(), || Ok(cf_client(&server)))
            .await
            .unwrap();
        assert!(!classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![FileSource::Platform, FileSource::Owner]
        );
        assert_eq!(cf_requests(&server).await, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_keeps_modrinth_results_without_curseforge_key() {
        let server = MockServer::start().await;
        mount_modrinth_a(&server).await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade
            .classify_signed_files_with(&mixed_platform_manifest(), || {
                Err(CoreError::ModPlatform(
                    petalfall_modplatform::Error::CurseForgeKeyMissing,
                ))
            })
            .await
            .unwrap();
        assert!(!classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![FileSource::Platform, FileSource::Owner]
        );
        assert_eq!(cf_requests(&server).await, 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_keeps_curseforge_results_when_modrinth_fails() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [
                cf_file_json(6282838, 417702, "ok.jar", CF_SHA1_OK, 100,
                    Some("https://edge.forgecdn.net/files/6282/838/ok.jar"), 4),
            ] })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade
            .classify_signed_files_with(&mixed_platform_manifest(), || Ok(cf_client(&server)))
            .await
            .unwrap();
        assert!(!classified.platform_checked);
        assert_eq!(
            classified.sources,
            vec![FileSource::Owner, FileSource::Platform]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn classify_signed_files_skips_curseforge_without_candidates() {
        let server = MockServer::start().await;
        let manifest = sample_manifest(
            json!([
                // 标了出处但地址不在 CurseForge CDN 上。
                {
                    "path": "mods/mirrored.jar",
                    "sha256": SHA256_A,
                    "sha1": CF_SHA1_OK,
                    "size": 100,
                    "downloads": ["https://pack.example.org/mirrored.jar"],
                    "curseforge": { "project": 1, "file": 5000001 },
                },
                // 标了出处但没有 SHA-1。
                {
                    "path": "mods/no-sha1.jar",
                    "sha256": SHA256_B,
                    "size": 100,
                    "downloads": ["https://edge.forgecdn.net/files/5000/2/no-sha1.jar"],
                    "curseforge": { "project": 2, "file": 5000002 },
                },
                // 在 CurseForge CDN 上但没有标出处。
                {
                    "path": "mods/unmarked.jar",
                    "sha256": SHA256_C,
                    "sha1": CF_SHA1_OK,
                    "size": 100,
                    "downloads": ["https://edge.forgecdn.net/files/5000/3/unmarked.jar"],
                },
            ]),
            json!([]),
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path(), &server.uri());
        let classified = facade
            .classify_signed_files_with(&manifest, || -> Result<CurseForgeClient> {
                panic!("没有候选时不该构造 CurseForge 客户端")
            })
            .await
            .unwrap();
        assert!(classified.platform_checked);
        assert_eq!(classified.sources, vec![FileSource::Owner; 3]);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn restricted_curseforge_count_counts_ungrouped_and_selected_groups_only() {
        let url = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let payload = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus-pack", "name": "Lotus Pack" },
            "release": { "epoch": 1, "serial": 1 },
            "game": { "minecraft": "1.21.1" },
            "groups": [
                { "id": "shaders", "name": "光影" },
                { "id": "audio", "name": "音效" }
            ],
            "files": [
                cf_manifest_file("mods/core.jar", CF_SHA1_OK, 100,
                    "https://edge.forgecdn.net/files/5000/1/core.jar", 1, 5000001, true),
                cf_manifest_file("mods/plain.jar", CF_SHA1_OK, 100,
                    "https://edge.forgecdn.net/files/5000/2/plain.jar", 2, 5000002, false),
                {
                    "path": "shaderpacks/a.zip",
                    "sha256": SHA256_B,
                    "size": 100,
                    "group": "shaders",
                    "downloads": ["https://edge.forgecdn.net/files/5000/3/a.zip"],
                    "curseforge": { "project": 3, "file": 5000003, "restricted": true },
                },
                {
                    "path": "resourcepacks/b.zip",
                    "sha256": SHA256_C,
                    "size": 100,
                    "group": "audio",
                    "downloads": ["https://edge.forgecdn.net/files/5000/4/b.zip"],
                    "curseforge": { "project": 4, "file": 5000004, "restricted": true },
                },
            ],
        });
        let manifest = parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &url).unwrap();

        assert_eq!(
            restricted_curseforge_count(&manifest, &BTreeSet::from(["shaders"])),
            2
        );
        assert_eq!(restricted_curseforge_count(&manifest, &BTreeSet::new()), 1);
        assert_eq!(
            restricted_curseforge_count(&manifest, &BTreeSet::from(["shaders", "audio"])),
            3
        );
    }

    #[test]
    fn http_download_urls_are_unusable_only_under_https_manifest() {
        fn manifest_with(
            manifest_url: &Url,
            files_base: Option<&str>,
            files: serde_json::Value,
        ) -> SyncManifest {
            let mut payload = json!({
                "format": "petalfall-sync",
                "requires": ["sync@1"],
                "pack": { "id": "lotus-pack", "name": "Lotus Pack" },
                "release": { "epoch": 1, "serial": 1 },
                "game": { "minecraft": "1.21.1" },
                "hosts": ["cdn.example.org"],
                "groups": [{ "id": "extras", "name": "附加内容" }],
                "files": files,
            });
            if let Some(base) = files_base {
                payload["files_base"] = json!(base);
            }
            parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), manifest_url).unwrap()
        }

        let https = Url::parse("https://pack.example.org/manifest.json").unwrap();
        let http = Url::parse("http://pack.example.org/manifest.json").unwrap();
        let none: BTreeSet<&str> = BTreeSet::new();
        let extras = BTreeSet::from(["extras"]);

        // 无组文件只有 http 地址：HTTPS 清单下没有可用地址。
        let http_only = json!([{ "path": "mods/x.jar", "sha256": SHA256_A, "size": 1,
            "downloads": ["http://cdn.example.org/x.jar"] }]);
        let manifest = manifest_with(&https, None, http_only.clone());
        assert_eq!(
            first_http_only_file(&manifest, &https, &none),
            Some("mods/x.jar")
        );
        assert!(usable_download_urls(&manifest.files[0], None, &https).is_empty());

        // 同一份清单换成 http 清单地址：http 地址照常可用。
        let manifest = manifest_with(&http, None, http_only);
        assert_eq!(first_http_only_file(&manifest, &http, &none), None);
        assert_eq!(
            usable_download_urls(&manifest.files[0], None, &http),
            vec![Url::parse("http://cdn.example.org/x.jar").unwrap()]
        );

        // 同时给了 https 地址：只剩那条 https，文件照常可用。
        let manifest = manifest_with(
            &https,
            None,
            json!([{ "path": "mods/x.jar", "sha256": SHA256_A, "size": 1,
                "downloads": ["http://cdn.example.org/x.jar", "https://cdn.example.org/x.jar"] }]),
        );
        assert_eq!(first_http_only_file(&manifest, &https, &none), None);
        assert_eq!(
            usable_download_urls(&manifest.files[0], None, &https),
            vec![Url::parse("https://cdn.example.org/x.jar").unwrap()]
        );

        // 只有 http 地址的文件在没选的组里不算；选中这个组就算。
        let manifest = manifest_with(
            &https,
            None,
            json!([
                { "path": "mods/core.jar", "sha256": SHA256_B, "size": 1,
                  "downloads": ["https://cdn.example.org/core.jar"] },
                { "path": "mods/extra.jar", "sha256": SHA256_A, "size": 1, "group": "extras",
                  "downloads": ["http://cdn.example.org/extra.jar"] }
            ]),
        );
        assert_eq!(first_http_only_file(&manifest, &https, &none), None);
        assert_eq!(
            first_http_only_file(&manifest, &https, &extras),
            Some("mods/extra.jar")
        );

        // 没有 downloads、只靠 http 的 files_base：同样没有可用地址。
        let manifest = manifest_with(
            &https,
            Some("http://cdn.example.org/files/"),
            json!([{ "path": "mods/y.jar", "sha256": SHA256_C, "size": 1 }]),
        );
        assert_eq!(
            first_http_only_file(&manifest, &https, &none),
            Some("mods/y.jar")
        );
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
