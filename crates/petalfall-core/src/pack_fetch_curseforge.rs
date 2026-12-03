//! CurseForge 整合包更新任务下载阶段的远端取件、兜底地址探测与受限文件认领规划。
//!
//! 与导入共用地址解析顺序（文件自带地址、download-url 端点、设置打开时拼 CDN 地址探测），但更新任务对受限
//! 文件的认领边界更严：只接受平台给出 SHA-1 且与暂存副本实算 SHA-1 一致的认领文件，不退回 32 位指纹；认领
//! 副本的目标路径由调用方指向暂存区，不直写实例目录。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use petalfall_download::DownloadTask;
use petalfall_modplatform::curseforge::file_page_url;
use petalfall_modplatform::{CurseForgeClient, CurseForgeMod, Platform};

use crate::blocked::{BlockedFile, ClaimedCopy};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::resources::{curseforge_fallback_url, is_safe_platform_file_name, join_landing};

/// 批量取工程信息的单批上限，与整合包导入保持一致。
const CURSEFORGE_MODS_BATCH: usize = 200;

/// 更新任务暂存阶段单个 CurseForge 远程文件的取件描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CfFetchItem {
    pub(crate) project_id: u32,
    pub(crate) file_id: u32,
    pub(crate) file_name: String,
    pub(crate) sub: &'static str,
    pub(crate) dest: PathBuf,
    pub(crate) sha1: Option<String>,
    pub(crate) size: Option<u64>,
    pub(crate) download_url: Option<String>,
}

/// 规划结果：可直接下载的任务与已校验通过的认领副本。
#[derive(Debug)]
pub(crate) struct CfFetchPlan {
    pub(crate) downloads: Vec<DownloadTask>,
    pub(crate) claimed: Vec<ClaimedCopy>,
}

impl Petalfall {
    /// 为更新任务规划 CurseForge 远程文件下载与认领副本；`covered` 为被覆盖文件压住的落点（小写）。
    ///
    /// 规则：
    /// - 落点被覆盖文件压住的条目直接跳过，不下载、不发兜底探测、不查认领、不进受限清单；
    /// - 文件自带下载地址或 download-url 端点返回的地址挂上 CurseForge CDN 凭据；
    /// - 设置 `download_restricted_curseforge_files` 打开时，端点也不给地址的拼 CDN 地址探测，拼出的地址不挂凭据；
    /// - 都拿不到地址的受限文件仅在平台提供 SHA-1 时查认领副本（实算 SHA-1 复核，绝不退回 32 位指纹），
    ///   缺 SHA-1 或未找到匹配副本的整批报 [`CoreError::FileDistributionBlocked`]。
    pub(crate) async fn curseforge_fetch_plan(
        &self,
        client: &CurseForgeClient,
        items: &[CfFetchItem],
        covered: &HashSet<String>,
    ) -> Result<CfFetchPlan> {
        if items.is_empty() {
            return Ok(CfFetchPlan {
                downloads: Vec::new(),
                claimed: Vec::new(),
            });
        }
        for item in items {
            if !is_safe_platform_file_name(&item.file_name) {
                return Err(CoreError::UnsafeFileName {
                    platform: Platform::CurseForge.display_name(),
                    file_name: item.file_name.clone(),
                });
            }
        }

        let credential = self.curseforge_credential(client)?;
        let derive_restricted = self.config().download_restricted_curseforge_files;
        let mut downloads = Vec::new();
        let mut claimed = Vec::new();
        let mut unclaimed: Vec<&CfFetchItem> = Vec::new();

        for item in items {
            let landing = join_landing(item.sub, &item.file_name);
            if covered.contains(&landing.to_lowercase()) {
                continue;
            }
            if let Some(url) = trimmed_non_empty(item.download_url.as_deref()) {
                downloads
                    .push(build_task(url.to_owned(), item).with_credential(credential.clone()));
                continue;
            }
            if let Some(fallback) = curseforge_fallback_url(
                client,
                item.project_id,
                item.file_id,
                &item.file_name,
                derive_restricted,
            )
            .await?
            {
                downloads.push(fallback.into_task(|url| build_task(url, item), &credential));
                continue;
            }
            if let Some(staged) = self.claimed_copy_sha1_only(item, &landing).await? {
                claimed.push(ClaimedCopy {
                    staged,
                    dest: item.dest.clone(),
                });
            } else {
                unclaimed.push(item);
            }
        }

        if !unclaimed.is_empty() {
            let blocked = build_blocked_list(client, &unclaimed).await?;
            return Err(CoreError::FileDistributionBlocked { files: blocked });
        }
        Ok(CfFetchPlan { downloads, claimed })
    }

    /// 仅凭 SHA-1 查认领副本：平台没给 SHA-1 直接拒绝，不退回 32 位指纹；拿到暂存槽位后再实算一次 SHA-1，
    /// 避免进程内缓存里混入此前导入阶段只按 32 位指纹验过的副本。
    async fn claimed_copy_sha1_only(
        &self,
        item: &CfFetchItem,
        landing: &str,
    ) -> Result<Option<PathBuf>> {
        let Some(expected_sha1) = trimmed_non_empty(item.sha1.as_deref()) else {
            return Ok(None);
        };
        let probe = BlockedFile {
            project_id: item.project_id,
            file_id: item.file_id,
            file_name: item.file_name.clone(),
            web_url: String::new(),
            destination: landing.to_owned(),
            sha1: Some(expected_sha1.to_ascii_lowercase()),
            fingerprint: 0,
            size: item.size,
        };
        let Some(staged) = self.claimed_copy(&probe).await? else {
            return Ok(None);
        };
        let actual_sha1 = petalfall_base::fs::sha1_hex(&staged).await?;
        if actual_sha1.eq_ignore_ascii_case(expected_sha1) {
            Ok(Some(staged))
        } else {
            tracing::warn!(
                slot = %staged.display(),
                file_id = item.file_id,
                expected = expected_sha1,
                actual = %actual_sha1,
                "认领暂存副本的 SHA-1 与平台声明不符，更新任务拒绝使用"
            );
            Ok(None)
        }
    }
}

fn trimmed_non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

fn build_task(url: String, item: &CfFetchItem) -> DownloadTask {
    let mut task = DownloadTask::new(url, &item.dest);
    if let Some(size) = item.size {
        task = task.with_size(size);
    }
    if let Some(sha1) = trimmed_non_empty(item.sha1.as_deref()) {
        task = task.with_sha1(sha1.to_ascii_lowercase());
    }
    task
}

/// 批量查受限文件所属工程，补齐文件网页链接后整批组装受限清单。
/// 更新任务不退回 32 位指纹，清单里的 `fingerprint` 统一置 0。
async fn build_blocked_list(
    client: &CurseForgeClient,
    unclaimed: &[&CfFetchItem],
) -> Result<Vec<BlockedFile>> {
    let mut mod_ids: Vec<u32> = unclaimed
        .iter()
        .map(|item| item.project_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    mod_ids.sort_unstable();

    let mut projects: HashMap<u32, CurseForgeMod> = HashMap::with_capacity(mod_ids.len());
    for chunk in mod_ids.chunks(CURSEFORGE_MODS_BATCH) {
        for project in client.get_mods(chunk).await? {
            projects.insert(project.id, project);
        }
    }

    let mut blocked = Vec::with_capacity(unclaimed.len());
    for item in unclaimed {
        let project =
            projects
                .get(&item.project_id)
                .ok_or_else(|| CoreError::ModVersionNotFound {
                    platform: Platform::CurseForge.display_name(),
                    project_id: item.project_id.to_string(),
                    version_id: item.file_id.to_string(),
                })?;
        blocked.push(BlockedFile {
            project_id: item.project_id,
            file_id: item.file_id,
            file_name: item.file_name.clone(),
            web_url: file_page_url(project, item.file_id),
            destination: join_landing(item.sub, &item.file_name),
            sha1: trimmed_non_empty(item.sha1.as_deref()).map(str::to_ascii_lowercase),
            fingerprint: 0,
            size: item.size,
        });
    }
    Ok(blocked)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use petalfall_modplatform::curseforge_fingerprint;
    use sha1::{Digest, Sha1};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;

    fn sha1_hex(bytes: &[u8]) -> String {
        Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn test_facade(root: &Path, base: &str, cdn: &str, derive_restricted: bool) -> Petalfall {
        let config = PetalfallConfig {
            download_restricted_curseforge_files: derive_restricted,
            ..PetalfallConfig::default()
        };
        Petalfall::for_test(config, root.join("data"), root.join("mc"))
            .with_curseforge_base(base)
            .with_curseforge_cdn_base(cdn)
            .with_curseforge_key("test-cf-key")
    }

    fn item(
        dest_root: &Path,
        project_id: u32,
        file_id: u32,
        file_name: &str,
        bytes: &[u8],
        download_url: Option<String>,
    ) -> CfFetchItem {
        CfFetchItem {
            project_id,
            file_id,
            file_name: file_name.to_owned(),
            sub: "mods",
            dest: dest_root.join(format!("{file_id}.bin")),
            sha1: Some(sha1_hex(bytes)),
            size: Some(bytes.len() as u64),
            download_url,
        }
    }

    async fn mount_mods(server: &MockServer, mods: &[(u32, &str, &str)]) {
        let data: Vec<_> = mods
            .iter()
            .map(|(id, slug, website)| {
                serde_json::json!({
                    "id": id,
                    "name": slug,
                    "slug": slug,
                    "summary": "test mod",
                    "classId": 6,
                    "links": { "websiteUrl": website }
                })
            })
            .collect();
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": data
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn direct_url_attaches_credential_and_contract() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 direct-mod";
        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), false);
        let client = petalfall.curseforge_client().unwrap();
        let entry = item(
            tmp.path(),
            101,
            2001,
            "direct.jar",
            bytes,
            Some("https://edge.forgecdn.net/files/2/1/direct.jar".into()),
        );

        let plan = petalfall
            .curseforge_fetch_plan(&client, std::slice::from_ref(&entry), &HashSet::new())
            .await
            .unwrap();
        assert!(plan.claimed.is_empty());
        assert_eq!(plan.downloads.len(), 1);
        let task = &plan.downloads[0];
        assert_eq!(task.url, "https://edge.forgecdn.net/files/2/1/direct.jar");
        assert_eq!(task.dest, entry.dest);
        assert_eq!(task.sha1.as_deref(), Some(sha1_hex(bytes).as_str()));
        assert_eq!(task.size, Some(bytes.len() as u64));
        assert!(task.credential.is_some(), "自带下载地址必须挂 CDN 凭据");
        assert!(
            api.received_requests().await.unwrap().is_empty(),
            "自带地址时不应再发平台请求"
        );
    }

    #[tokio::test]
    async fn endpoint_fallback_attaches_credential_while_derived_cdn_does_not() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let ep_bytes = b"PK\x03\x04 endpoint-mod";
        let drv_bytes = b"PK\x03\x04 derived-mod";

        // 文件 3001：download-url 端点返回地址。
        Mock::given(method("GET"))
            .and(path("/v1/mods/101/files/3001/download-url"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": "https://edge.forgecdn.net/files/3/1/endpoint.jar"
            })))
            .expect(1)
            .mount(&api)
            .await;

        // 文件 1234567：端点 403，开关开着拼 CDN 地址并跟随跳转探测通过。
        Mock::given(method("GET"))
            .and(path("/v1/mods/102/files/1234567/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        let final_url = format!("{}/final/1234/567/derived.jar", cdn.uri());
        Mock::given(method("HEAD"))
            .and(path("/files/1234/567/derived.jar"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", final_url.as_str()))
            .expect(1)
            .mount(&cdn)
            .await;
        Mock::given(method("HEAD"))
            .and(path("/final/1234/567/derived.jar"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&cdn)
            .await;

        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), true);
        let client = petalfall.curseforge_client().unwrap();
        let items = vec![
            item(tmp.path(), 101, 3001, "endpoint.jar", ep_bytes, None),
            item(tmp.path(), 102, 1234567, "derived.jar", drv_bytes, None),
        ];

        let plan = petalfall
            .curseforge_fetch_plan(&client, &items, &HashSet::new())
            .await
            .unwrap();
        assert!(plan.claimed.is_empty());
        assert_eq!(plan.downloads.len(), 2);

        assert_eq!(
            plan.downloads[0].url,
            "https://edge.forgecdn.net/files/3/1/endpoint.jar"
        );
        assert!(
            plan.downloads[0].credential.is_some(),
            "download-url 端点返回的地址应挂凭据"
        );

        assert_eq!(plan.downloads[1].url, final_url);
        assert!(
            plan.downloads[1].credential.is_none(),
            "拼出的 CDN 地址不得挂凭据"
        );
        assert_eq!(
            plan.downloads[1].sha1.as_deref(),
            Some(sha1_hex(drv_bytes).as_str())
        );
    }

    #[tokio::test]
    async fn restricted_file_with_sha1_uses_claimed_copy_targeting_staging_dest() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 claimed-mod-contents";
        Mock::given(method("GET"))
            .and(path("/v1/mods/201/files/4001/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;

        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), false);
        let downloads_dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(downloads_dir.join("restricted.jar"), bytes).unwrap();

        // 先通过常规认领流程把副本放进认领暂存位。
        let blocked = BlockedFile {
            project_id: 201,
            file_id: 4001,
            file_name: "restricted.jar".into(),
            web_url: "https://www.curseforge.com/minecraft/mc-mods/demo/files/4001".into(),
            destination: "mods/restricted.jar".into(),
            sha1: Some(sha1_hex(bytes)),
            fingerprint: 0,
            size: Some(bytes.len() as u64),
        };
        let report = petalfall
            .claim_blocked_files(&downloads_dir, &[blocked])
            .await
            .unwrap();
        assert_eq!(report.claimed.len(), 1);

        let staging_dest = tmp.path().join("staging").join("files").join("4001.bin");
        let entry = CfFetchItem {
            project_id: 201,
            file_id: 4001,
            file_name: "restricted.jar".into(),
            sub: "mods",
            dest: staging_dest.clone(),
            sha1: Some(sha1_hex(bytes)),
            size: Some(bytes.len() as u64),
            download_url: None,
        };
        let client = petalfall.curseforge_client().unwrap();
        let plan = petalfall
            .curseforge_fetch_plan(&client, &[entry], &HashSet::new())
            .await
            .unwrap();
        assert!(plan.downloads.is_empty());
        assert_eq!(plan.claimed.len(), 1);
        assert_eq!(plan.claimed[0].dest, staging_dest);
        assert_eq!(
            plan.claimed[0].staged,
            petalfall
                .blocked_claims_dir()
                .join("curseforge-4001")
                .join("restricted.jar")
        );
    }

    /// 核心安全边界：只有 32 位指纹、没有 SHA-1 的受限文件，即使暂存位里已经按指纹认领过副本，
    /// 更新任务也必须拒绝认领并报受限错误，且错误清单里 fingerprint 置 0。
    #[tokio::test]
    async fn fingerprint_only_restricted_file_refuses_claimed_copy() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 fingerprint-only-jar";
        Mock::given(method("GET"))
            .and(path("/v1/mods/301/files/5001/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        mount_mods(
            &api,
            &[(
                301,
                "fp-mod",
                "https://www.curseforge.com/minecraft/mc-mods/fp-mod",
            )],
        )
        .await;

        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), false);
        let downloads_dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(downloads_dir.join("fp-only.jar"), bytes).unwrap();

        // 模拟导入路径曾经只凭 32 位指纹认领进了暂存位（并写入进程校验缓存）。
        let import_blocked = BlockedFile {
            project_id: 301,
            file_id: 5001,
            file_name: "fp-only.jar".into(),
            web_url: "https://www.curseforge.com/minecraft/mc-mods/fp-mod/files/5001".into(),
            destination: "mods/fp-only.jar".into(),
            sha1: None,
            fingerprint: u64::from(curseforge_fingerprint(bytes)),
            size: Some(bytes.len() as u64),
        };
        let report = petalfall
            .claim_blocked_files(&downloads_dir, &[import_blocked])
            .await
            .unwrap();
        assert_eq!(report.claimed.len(), 1, "导入认领允许 32 位指纹");

        // 更新任务收到的条目没有 SHA-1：必须拒绝认领副本，报 FileDistributionBlocked。
        let entry = CfFetchItem {
            project_id: 301,
            file_id: 5001,
            file_name: "fp-only.jar".into(),
            sub: "mods",
            dest: tmp.path().join("staging").join("5001.bin"),
            sha1: None,
            size: Some(bytes.len() as u64),
            download_url: None,
        };
        let client = petalfall.curseforge_client().unwrap();
        let err = petalfall
            .curseforge_fetch_plan(&client, &[entry], &HashSet::new())
            .await
            .unwrap_err();
        match err {
            CoreError::FileDistributionBlocked { files } => {
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].project_id, 301);
                assert_eq!(files[0].file_id, 5001);
                assert_eq!(files[0].file_name, "fp-only.jar");
                assert_eq!(files[0].destination, "mods/fp-only.jar");
                assert_eq!(
                    files[0].web_url,
                    "https://www.curseforge.com/minecraft/mc-mods/fp-mod/files/5001"
                );
                assert_eq!(files[0].sha1, None);
                assert_eq!(files[0].fingerprint, 0);
            }
            other => panic!("缺少 SHA-1 的受限文件应报受限错误，实际：{other:?}"),
        }
    }

    /// 即使进程内缓存曾凭 32 位指纹把同槽位记为「已校验」，更新任务给出不同 SHA-1 时仍会实算复核并拒绝。
    #[tokio::test]
    async fn sha1_recheck_rejects_slot_previously_verified_by_fingerprint_with_other_bytes() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let wrong_bytes = b"PK\x03\x04 wrong-bytes-for-fp";
        let expected_bytes = b"PK\x03\x04 genuine-expected-jar";
        Mock::given(method("GET"))
            .and(path("/v1/mods/302/files/5002/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        mount_mods(
            &api,
            &[(
                302,
                "recheck",
                "https://www.curseforge.com/minecraft/mc-mods/recheck",
            )],
        )
        .await;

        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), false);
        let downloads_dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(downloads_dir.join("recheck.jar"), wrong_bytes).unwrap();

        let fp_blocked = BlockedFile {
            project_id: 302,
            file_id: 5002,
            file_name: "recheck.jar".into(),
            web_url: "https://www.curseforge.com/minecraft/mc-mods/recheck/files/5002".into(),
            destination: "mods/recheck.jar".into(),
            sha1: None,
            fingerprint: u64::from(curseforge_fingerprint(wrong_bytes)),
            size: Some(wrong_bytes.len() as u64),
        };
        assert_eq!(
            petalfall
                .claim_blocked_files(&downloads_dir, &[fp_blocked])
                .await
                .unwrap()
                .claimed
                .len(),
            1
        );

        // 先触发一次 claimed_copy(fingerprint) 让 VERIFIED_SLOTS 缓存该槽位时间戳。
        let fp_probe = BlockedFile {
            project_id: 302,
            file_id: 5002,
            file_name: "recheck.jar".into(),
            web_url: String::new(),
            destination: "mods/recheck.jar".into(),
            sha1: None,
            fingerprint: u64::from(curseforge_fingerprint(wrong_bytes)),
            size: Some(wrong_bytes.len() as u64),
        };
        assert!(petalfall.claimed_copy(&fp_probe).await.unwrap().is_some());

        let entry = item(tmp.path(), 302, 5002, "recheck.jar", expected_bytes, None);
        let client = petalfall.curseforge_client().unwrap();
        let err = petalfall
            .curseforge_fetch_plan(&client, &[entry], &HashSet::new())
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::FileDistributionBlocked { ref files } if files.len() == 1 && files[0].file_id == 5002),
            "SHA-1 不符的暂存副本应被拒绝，实际：{err:?}"
        );
    }

    #[tokio::test]
    async fn covered_restricted_file_skips_probing_and_claiming() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 covered-mod";

        // 任何平台端点或 CDN 探测都不应被调用。
        Mock::given(method("GET"))
            .and(path("/v1/mods/401/files/6001/download-url"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&api)
            .await;
        Mock::given(method("HEAD"))
            .and(path("/files/6/1/Covered.JAR"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&cdn)
            .await;

        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), true);
        let client = petalfall.curseforge_client().unwrap();
        let entry = item(tmp.path(), 401, 6001, "Covered.JAR", bytes, None);
        let covered = HashSet::from(["mods/covered.jar".to_owned()]);

        let plan = petalfall
            .curseforge_fetch_plan(&client, &[entry], &covered)
            .await
            .unwrap();
        assert!(plan.downloads.is_empty());
        assert!(plan.claimed.is_empty());
    }

    #[tokio::test]
    async fn multiple_unclaimed_restricted_files_are_reported_together() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes_a = b"PK\x03\x04 mod-a";
        let bytes_b = b"PK\x03\x04 mod-b";

        Mock::given(method("GET"))
            .and(path("/v1/mods/501/files/7001/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/502/files/7002/download-url"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&api)
            .await;
        mount_mods(
            &api,
            &[
                (
                    501,
                    "mod-a",
                    "https://www.curseforge.com/minecraft/mc-mods/mod-a",
                ),
                (
                    502,
                    "mod-b",
                    "https://www.curseforge.com/minecraft/mc-mods/mod-b",
                ),
            ],
        )
        .await;

        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), false);
        let client = petalfall.curseforge_client().unwrap();
        let items = vec![
            item(tmp.path(), 501, 7001, "a.jar", bytes_a, None),
            item(tmp.path(), 502, 7002, "b.jar", bytes_b, None),
        ];

        let err = petalfall
            .curseforge_fetch_plan(&client, &items, &HashSet::new())
            .await
            .unwrap_err();
        match err {
            CoreError::FileDistributionBlocked { files } => {
                assert_eq!(files.len(), 2);
                assert_eq!(files[0].file_id, 7001);
                assert_eq!(
                    files[0].web_url,
                    "https://www.curseforge.com/minecraft/mc-mods/mod-a/files/7001"
                );
                assert_eq!(files[0].sha1.as_deref(), Some(sha1_hex(bytes_a).as_str()));
                assert_eq!(files[0].fingerprint, 0);
                assert_eq!(files[1].file_id, 7002);
                assert_eq!(
                    files[1].web_url,
                    "https://www.curseforge.com/minecraft/mc-mods/mod-b/files/7002"
                );
                assert_eq!(files[1].sha1.as_deref(), Some(sha1_hex(bytes_b).as_str()));
                assert_eq!(files[1].fingerprint, 0);
            }
            other => panic!("应整批报受限错误，实际：{other:?}"),
        }
    }

    #[tokio::test]
    async fn unsafe_file_name_is_rejected_before_network() {
        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = test_facade(tmp.path(), &api.uri(), &cdn.uri(), false);
        let client = petalfall.curseforge_client().unwrap();

        for bad in ["../escape.jar", "EVILMO~1.JAR"] {
            let entry = item(tmp.path(), 601, 8001, bad, b"x", None);
            let err = petalfall
                .curseforge_fetch_plan(&client, &[entry], &HashSet::new())
                .await
                .unwrap_err();
            assert!(
                matches!(err, CoreError::UnsafeFileName { ref file_name, .. } if file_name == bad),
                "{bad}: 实际 {err:?}"
            );
        }
        assert!(api.received_requests().await.unwrap().is_empty());
    }
}
