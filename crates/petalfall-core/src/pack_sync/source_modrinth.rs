//! Modrinth 来源：版本下拉的列表、某个版本的期望状态（远端只读包尾目录与清单）、文件的平台归属。
//!
//! 版本列表与整合包的新版本检查同一口径：不走 5 分钟的版本列表缓存（那份没有平台状态），只推平台状态为
//! listed、有主文件的版本；版本线按平台标签预筛，作者没贴的那一维不拿来排除。
//!
//! 期望状态不下载整包：按范围读出中央目录与清单，覆盖文件的落点、大小与 CRC32 都在目录里。只有落樱导入时会
//! 改写的那几份设置文件要读出字节，算出改写之后的样子，与导入落盘的结果走同一个函数。
//!
//! 平台归属按 SHA-512 批量反查。请求没有完整成功、响应缺了要用的字段，整次报 [`SyncError::Unverified`]：
//! 归属决定了哪些文件要先问玩家，查不全时不能当成「都是平台文件」放行。

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use petalfall_modpack::{ModrinthFile as ManifestFile, OverrideEntry, PackLoaderKind, RemoteFiles};
use petalfall_modplatform::{HashAlgorithm, ModLoader, ModVersionInfo, ModrinthVersion, Platform};

use super::error::SyncError;
use super::hash::{Checksum, ChecksumAlgo, checksum_bytes};
use super::model::{
    Attribution, AttributionRequest, AttributionSide, Attributions, Binding, DesiredFile,
    DesiredState, FileFetch, PackFile, PackLine, PathKey, Rewrite, VersionChoice, VersionRef,
};
use super::policy::policy_for;
use super::store::{FileOrigin, ModifiedVersion, PackRecord};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::game_lang::{Rewritten, is_rewrite_target, rewrite_pack_bytes};
use crate::modpack_follow::ModpackVersionBrief;
use crate::modpack_summary::RemotePackReader;

/// 改写集合里的文件读进内存的上限。几份设置文件正常只有几 KB。
const REWRITE_READ_LIMIT: u64 = 1024 * 1024;
/// 下载改写集合里的远程文件时单个请求的时限，与远端读包的范围请求同一量级。
const REWRITE_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// 一次 `/version_files` 带的哈希数。接口文档没写上限，分批让请求体与响应都保持在常规大小。
const HASHES_BATCH: usize = 500;
/// 一次 `/projects?ids=` 带的工程数：id 都拼在查询串里，分批让地址保持在常规长度。
const PROJECTS_BATCH: usize = 100;

const ATTRIBUTION_WHAT: &str = "整合包文件的来源";
const PACK_HASH_WHAT: &str = "整合包的校验值";
const REWRITE_WHAT: &str = "整合包里的游戏设置文件";

impl Petalfall {
    /// 版本下拉的列表：工程的全量原始版本列表里，平台状态为 listed、有主文件的版本，按发布时刻新到旧。
    ///
    /// `current` 没记发布时刻时到原始列表里找当前版本（不论状态）补上；仍不知道时无从证明「更新」，
    /// 没有一条 `newer` 为真。当前版本不在 listed 里时没有一条 `current` 为真。
    pub async fn modrinth_pack_versions(
        &self,
        binding: &Binding,
        current: Option<&VersionRef>,
        line: &PackLine,
        modified: &[ModifiedVersion],
    ) -> Result<Vec<VersionChoice>> {
        let versions = self
            .modrinth_client()
            .versions(&binding.project_id, &[], &[])
            .await?;
        let current_id = current.map(|current| current.version_id.as_str());
        let current_published = current
            .and_then(|current| current.published_at.clone())
            .or_else(|| {
                let id = current_id?;
                versions
                    .iter()
                    .find(|version| version.id == id)
                    .map(|version| version.date_published.clone())
            })
            .filter(|published| !published.is_empty());
        let mut choices: Vec<VersionChoice> = versions
            .iter()
            .filter(|version| version.status.as_deref() == Some("listed"))
            .filter_map(ModrinthVersion::to_version_info)
            .map(|info| VersionChoice {
                same_line: on_line(line, &info),
                current: current_id == Some(info.version_id.as_str()),
                newer: current_published
                    .as_deref()
                    .is_some_and(|published| info.date_published.as_str() > published),
                modified_after_publish: modified
                    .iter()
                    .any(|seen| seen.version_id == info.version_id),
                brief: brief(info),
            })
            .collect();
        // 平台不保证列表的顺序；同一时刻的保持列表里的先后。
        choices.sort_by(|a, b| b.brief.date_published.cmp(&a.brief.date_published));
        Ok(choices)
    }

    /// 某个版本的期望状态与它的远端读包器（之后读文件头还要用）。
    ///
    /// 版本取不到报 [`SyncError::VersionUnavailable`]；版本不属于绑定的工程报 [`SyncError::VersionNotInProject`]
    /// （版本 id 的内容可以事后被换，不核对就可能把别的工程的包装进来）；主文件没有可用的 SHA-512 报
    /// [`SyncError::Unverified`]：暂存时要靠它确认下到的就是这里读的那个包。
    pub async fn modrinth_desired(
        &self,
        binding: &Binding,
        version_id: &str,
    ) -> Result<(DesiredState, RemotePackReader)> {
        let unavailable = || SyncError::VersionUnavailable {
            version_id: version_id.to_owned(),
        };
        let version = self
            .modrinth_client()
            .version(version_id)
            .await?
            .ok_or_else(unavailable)?;
        if version.project_id != binding.project_id {
            return Err(SyncError::VersionNotInProject {
                version_id: version_id.to_owned(),
                project_id: binding.project_id.clone(),
            }
            .into());
        }
        let file = version.primary_file().ok_or_else(unavailable)?;
        let sha512 = file
            .hashes
            .sha512
            .as_deref()
            .map(str::to_ascii_lowercase)
            .filter(|hex| hex.len() == 128 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| unverified(PACK_HASH_WHAT))?;
        let pack = PackFile {
            url: file.url.clone(),
            file_name: file.filename.clone(),
            sha1: file.hashes.sha1.as_deref().map(str::to_ascii_lowercase),
            sha512,
            size: file.size,
        };

        let reader = self.open_remote_pack(&pack.url, Platform::Modrinth).await?;
        let remote: &[ManifestFile] = match &reader.manifest.remote {
            RemoteFiles::Modrinth(files) => files,
            // open_remote_pack 按 Modrinth 清单解析，读不出 CurseForge 的文件引用。
            RemoteFiles::CurseForge(_) => {
                unreachable!("Modrinth 清单里只有 Modrinth 格式的远程文件")
            }
        };
        let overrides = reader.overrides()?;
        // 导入先下远程文件、再解覆盖文件，同一落点上留下的是覆盖文件；叠起来的覆盖层 overrides() 已只留最上层。
        let mut merged: HashMap<PathKey, DesiredFile> =
            HashMap::with_capacity(remote.len() + overrides.len());
        for file in remote {
            let desired = remote_file(file);
            merged.insert(desired.key.clone(), desired);
        }
        for entry in &overrides {
            let desired = override_file(entry);
            merged.insert(desired.key.clone(), desired);
        }
        let mut files: Vec<DesiredFile> = merged.into_values().collect();
        files.sort_by(|a, b| a.key.cmp(&b.key));

        let drop_language = self.config().follow_system_game_language;
        for file in files
            .iter_mut()
            .filter(|file| is_rewrite_target(file.path.as_str()))
        {
            let bytes = match &file.fetch {
                FileFetch::PackEntry(entry) => {
                    let raw = reader
                        .entry(entry.index)
                        .expect("覆盖文件的序号取自同一份中央目录");
                    reader.read_entry_bytes(raw, REWRITE_READ_LIMIT).await?
                }
                FileFetch::Remote { urls } => {
                    fetch_rewrite_target(&self.http(), urls, &file.pack, file.size).await?
                }
            };
            file.rewrite = Some(rewrite_of(file, &bytes, drop_language));
        }

        let manifest = &reader.manifest;
        let desired = DesiredState {
            binding: binding.clone(),
            version: VersionRef {
                version_id: version.id.clone(),
                version_number: Some(version.version_number.clone()),
                name: Some(version.name.clone()),
                published_at: Some(version.date_published.clone())
                    .filter(|published| !published.is_empty()),
            },
            pack,
            name: manifest.name.clone(),
            minecraft: manifest.minecraft.clone(),
            loader: manifest.loader.clone(),
            recommended_ram_mb: manifest.recommended_ram_mb,
            files,
            // 与导入写进 modpack.json 的同一口径：清单里的远程文件数、叠层之后的覆盖文件数。
            remote_files: remote.len(),
            override_files: overrides.len(),
        };
        Ok((desired, reader))
    }

    /// 按 SHA-512 批量反查文件属于平台上的哪个工程与版本，再批量取工程标题。
    ///
    /// 下载地址不在平台 CDN 上的文件（`on_platform_cdn` 为假）查得到也不算平台文件，它们的哈希不发出去。
    /// 查不到的哈希不在结果里。任一请求失败、响应缺了工程或发布时刻，报 [`SyncError::Unverified`]。
    pub async fn modrinth_attribute(
        &self,
        requests: &[AttributionRequest],
    ) -> Result<Attributions> {
        let hashes: Vec<String> = requests
            .iter()
            .filter(|request| request.on_platform_cdn)
            .map(|request| request.sha512.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if hashes.is_empty() {
            return Ok(Attributions::default());
        }
        let client = self.modrinth_client();
        let mut found: HashMap<String, ModrinthVersion> = HashMap::new();
        for batch in hashes.chunks(HASHES_BATCH) {
            let versions = client
                .versions_by_hashes_with(batch, HashAlgorithm::Sha512)
                .await
                .map_err(attribution_failed)?;
            found.extend(versions);
        }
        let matched: Vec<(&AttributionRequest, &ModrinthVersion)> = requests
            .iter()
            .filter(|request| request.on_platform_cdn)
            .filter_map(|request| Some((request, found.get(&request.sha512)?)))
            .collect();
        if let Some((_, version)) = matched
            .iter()
            .find(|(_, version)| version.project_id.is_empty() || version.date_published.is_empty())
        {
            tracing::warn!(version = %version.id, "按哈希反查回来的版本缺工程 id 或发布时刻");
            return Err(unverified(ATTRIBUTION_WHAT));
        }

        let project_ids: Vec<String> = matched
            .iter()
            .map(|(_, version)| version.project_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut titles: HashMap<String, String> = HashMap::with_capacity(project_ids.len());
        for batch in project_ids.chunks(PROJECTS_BATCH) {
            let projects = client.projects(batch).await.map_err(attribution_failed)?;
            titles.extend(
                projects
                    .into_iter()
                    .map(|project| (project.id, project.title)),
            );
        }

        let mut attributions = Attributions::default();
        for (request, version) in matched {
            let Some(title) = titles.get(&version.project_id) else {
                tracing::warn!(project = %version.project_id, "批量取工程的响应里缺这个工程");
                return Err(unverified(ATTRIBUTION_WHAT));
            };
            let attribution = Attribution {
                project_id: version.project_id.clone(),
                version_id: version.id.clone(),
                title: Some(title.clone()),
                published_at: version.date_published.clone(),
            };
            let side = match request.side {
                AttributionSide::Desired => &mut attributions.desired,
                AttributionSide::Ledger => &mut attributions.ledger,
            };
            side.insert(request.key.clone(), attribution);
        }
        Ok(attributions)
    }
}

/// 平台此刻给的主文件 sha512 与账本记的不同，返回要记下的一条。
///
/// 只比账本对齐到的那个版本；账本没记包的 sha512、平台没给主文件的 sha512 时无从比较。
pub fn modified_after_publish(
    record: &PackRecord,
    version: &ModrinthVersion,
    now: u64,
) -> Option<ModifiedVersion> {
    if record.version.as_ref()?.version_id != version.id {
        return None;
    }
    let recorded = record.sha512.as_deref()?;
    let seen = version.primary_file()?.hashes.sha512.as_deref()?;
    if seen.eq_ignore_ascii_case(recorded) {
        return None;
    }
    Some(ModifiedVersion {
        version_id: version.id.clone(),
        recorded_sha512: recorded.to_owned(),
        seen_sha512: seen.to_ascii_lowercase(),
        seen_at: now,
        extra: Default::default(),
    })
}

fn unverified(what: &str) -> CoreError {
    SyncError::Unverified {
        what: what.to_owned(),
    }
    .into()
}

/// 归属请求失败一律按查不全处理；原因只进日志，玩家看到的是「这次不更新」。
fn attribution_failed(err: petalfall_modplatform::Error) -> CoreError {
    tracing::warn!(error = ?err, "整合包文件的平台归属没有查全");
    unverified(ATTRIBUTION_WHAT)
}

/// 候选版本的平台标签在不在这条版本线上，与整合包的新版本检查同一口径：作者没贴的那一维不拿来排除；
/// 实例没有加载器时，贴了加载器的版本算别的线。
fn on_line(line: &PackLine, candidate: &ModVersionInfo) -> bool {
    let game =
        candidate.game_versions.is_empty() || candidate.game_versions.contains(&line.minecraft);
    let loader = match line.loader.map(mod_loader) {
        Some(loader) => candidate.loaders.is_empty() || candidate.loaders.contains(&loader),
        None => candidate.loaders.is_empty(),
    };
    game && loader
}

fn mod_loader(kind: PackLoaderKind) -> ModLoader {
    match kind {
        PackLoaderKind::Fabric => ModLoader::Fabric,
        PackLoaderKind::Quilt => ModLoader::Quilt,
        PackLoaderKind::Forge => ModLoader::Forge,
        PackLoaderKind::NeoForge => ModLoader::NeoForge,
    }
}

fn brief(info: ModVersionInfo) -> ModpackVersionBrief {
    ModpackVersionBrief {
        version_id: info.version_id,
        version_number: info.version_number,
        name: info.name,
        release_channel: info.release_channel,
        date_published: info.date_published,
        game_versions: info.game_versions,
        loaders: info.loaders,
    }
}

fn remote_file(file: &ManifestFile) -> DesiredFile {
    DesiredFile {
        key: PathKey::of(file.path.as_str()),
        path: file.path.clone(),
        origin: FileOrigin::Remote,
        policy: policy_for(file.path.as_str()),
        pack: Checksum::sha1(&file.sha1),
        size: file.size,
        sha512: file.sha512.clone(),
        fetch: FileFetch::Remote {
            urls: file.urls.clone(),
        },
        optional: file.optional,
        rewrite: None,
    }
}

fn override_file(entry: &OverrideEntry) -> DesiredFile {
    DesiredFile {
        key: PathKey::of(entry.path.as_str()),
        path: entry.path.clone(),
        origin: FileOrigin::Override,
        policy: policy_for(entry.path.as_str()),
        pack: Checksum::crc32(entry.crc32),
        size: entry.size,
        sha512: None,
        fetch: FileFetch::PackEntry(entry.clone()),
        optional: false,
        rewrite: None,
    }
}

/// 导入那两步会把这份字节改成什么；改过的按 `pack` 的算法算校验值，落地后与账本的 written 对得上。
fn rewrite_of(file: &DesiredFile, bytes: &[u8], drop_language: bool) -> Rewrite {
    let algo = match file.origin {
        FileOrigin::Remote => ChecksumAlgo::Sha1,
        FileOrigin::Override => ChecksumAlgo::Crc32,
    };
    match rewrite_pack_bytes(file.path.as_str(), bytes, drop_language) {
        Rewritten::Same => Rewrite::Same,
        Rewritten::Changed(content) => Rewrite::Changed {
            checksum: checksum_bytes(&content, algo),
            size: content.len() as u64,
        },
        Rewritten::Removed => Rewrite::Removed,
    }
}

/// 改写集合里的远程文件读进内存，按清单的大小与 sha1 核对；地址按顺序换，全都不成报
/// [`SyncError::Unverified`]。地址的主机在解析清单时已按白名单核过。
async fn fetch_rewrite_target(
    http: &reqwest::Client,
    urls: &[String],
    expect: &Checksum,
    size: u64,
) -> Result<Vec<u8>> {
    if size > REWRITE_READ_LIMIT {
        tracing::warn!(
            size,
            limit = REWRITE_READ_LIMIT,
            "整合包里的游戏设置文件超过读入上限"
        );
        return Err(unverified(REWRITE_WHAT));
    }
    for url in urls {
        match fetch_capped(http, url, size).await {
            Ok(bytes)
                if bytes.len() as u64 == size
                    && checksum_bytes(&bytes, ChecksumAlgo::Sha1) == *expect =>
            {
                return Ok(bytes);
            }
            Ok(bytes) => tracing::warn!(
                %url,
                received = bytes.len(),
                declared = size,
                "下载到的游戏设置文件与清单的大小或校验值不符，换下一个地址"
            ),
            Err(err) => {
                tracing::warn!(%url, error = ?err, "下载整合包里的游戏设置文件失败，换下一个地址")
            }
        }
    }
    Err(unverified(REWRITE_WHAT))
}

/// 读正文，收到的字节超过 `cap` 就停：多出来的那一截足以判定对不上，不必读完。
async fn fetch_capped(
    http: &reqwest::Client,
    url: &str,
    cap: u64,
) -> std::result::Result<Vec<u8>, reqwest::Error> {
    let mut response = http
        .get(url)
        .timeout(REWRITE_FETCH_TIMEOUT)
        .send()
        .await?
        .error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > cap {
            break;
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_lang::{drop_pack_default_language, remove_blank_options_file};
    use crate::instances::tests::petalfall_at;
    use crate::pack_sync::policy::FilePolicy;
    use crate::pack_sync::store::{HashSource, Lenient};
    use petalfall_modpack::PackLoader;
    use petalfall_modplatform::ReleaseChannel;
    use serde_json::{Value, json};
    use std::io::Write;
    use std::sync::Arc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    const PROJECT: &str = "1KVo5zza";
    const LIST_ROUTE: &str = "/project/1KVo5zza/version";

    fn binding() -> Binding {
        Binding {
            platform: Platform::Modrinth,
            project_id: PROJECT.to_owned(),
        }
    }

    fn fabric_line() -> PackLine {
        PackLine {
            minecraft: "1.20.1".to_owned(),
            loader: Some(PackLoaderKind::Fabric),
        }
    }

    /// 平台上的一个整合包版本：正式版、listed、1.20.1 Fabric、一个主文件。
    fn pack_version(id: &str, date: &str) -> Value {
        json!({
            "id": id,
            "project_id": PROJECT,
            "name": format!("Petal Pack {id}"),
            "version_number": format!("{id}+1.20.1"),
            "version_type": "release",
            "status": "listed",
            "date_published": date,
            "game_versions": ["1.20.1"],
            "loaders": ["fabric"],
            "files": [{
                "hashes": {"sha1": "0123456789abcdef0123456789abcdef01234567", "sha512": "a".repeat(128)},
                "url": format!("https://cdn.modrinth.com/data/{PROJECT}/versions/{id}/pack.mrpack"),
                "filename": format!("{id}.mrpack"),
                "primary": true,
                "size": 1024
            }]
        })
    }

    /// 在 [`pack_version`] 上改几个字段。
    fn with(mut version: Value, fields: Value) -> Value {
        for (key, value) in fields.as_object().unwrap() {
            version[key.as_str()] = value.clone();
        }
        version
    }

    fn version_ref(id: &str, published_at: Option<&str>) -> VersionRef {
        VersionRef {
            version_id: id.to_owned(),
            version_number: None,
            name: None,
            published_at: published_at.map(str::to_owned),
        }
    }

    fn modified(id: &str) -> ModifiedVersion {
        ModifiedVersion {
            version_id: id.to_owned(),
            recorded_sha512: "a".repeat(128),
            seen_sha512: "b".repeat(128),
            seen_at: 1,
            extra: Default::default(),
        }
    }

    fn ids(choices: &[VersionChoice]) -> Vec<&str> {
        choices
            .iter()
            .map(|choice| choice.brief.version_id.as_str())
            .collect()
    }

    /// 列表里只留 listed 且有主文件的版本，按发布时刻新到旧；版本线、当前、更新、发布后被改各按各的口径标。
    /// 整个列表只发一次不带过滤的请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn version_list_keeps_listed_versions_with_files_newest_first() {
        let server = MockServer::start().await;
        let mut statusless = pack_version("v5", "2026-05-01T00:00:00Z");
        statusless.as_object_mut().unwrap().remove("status");
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                pack_version("v1", "2026-01-01T00:00:00Z"),
                pack_version("v2", "2026-03-01T00:00:00Z"),
                with(
                    pack_version("v3", "2026-04-01T00:00:00Z"),
                    json!({"status": "archived"})
                ),
                with(
                    pack_version("v4", "2026-02-15T00:00:00Z"),
                    json!({"status": "unlisted"})
                ),
                statusless,
                with(
                    pack_version("v6", "2026-06-01T00:00:00Z"),
                    json!({"files": []})
                ),
                with(
                    pack_version("v7", "2026-02-01T00:00:00Z"),
                    json!({"game_versions": ["1.21.1"]})
                ),
                with(
                    pack_version("v0", "2025-12-01T00:00:00Z"),
                    json!({"version_type": "beta"})
                ),
            ])))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        // 当前版本没记发布时刻：从原始列表里补上。
        let choices = petalfall
            .modrinth_pack_versions(
                &binding(),
                Some(&version_ref("v1", None)),
                &fabric_line(),
                &[modified("v2")],
            )
            .await
            .unwrap();

        assert_eq!(ids(&choices), vec!["v2", "v7", "v1", "v0"]);
        let flags: Vec<(bool, bool, bool, bool)> = choices
            .iter()
            .map(|choice| {
                (
                    choice.same_line,
                    choice.current,
                    choice.newer,
                    choice.modified_after_publish,
                )
            })
            .collect();
        assert_eq!(
            flags,
            vec![
                (true, false, true, true),
                (false, false, true, false),
                (true, true, false, false),
                (true, false, false, false),
            ]
        );
        assert_eq!(
            choices[3].brief,
            ModpackVersionBrief {
                version_id: "v0".to_owned(),
                version_number: "v0+1.20.1".to_owned(),
                name: "Petal Pack v0".to_owned(),
                release_channel: ReleaseChannel::Beta,
                date_published: "2025-12-01T00:00:00Z".to_owned(),
                game_versions: vec!["1.20.1".to_owned()],
                loaders: vec![ModLoader::Fabric],
            }
        );
        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), 1);
        let keys: Vec<String> = sent[0]
            .url
            .query_pairs()
            .map(|(key, _)| key.into_owned())
            .collect();
        assert!(
            !keys
                .iter()
                .any(|key| key == "loaders" || key == "game_versions"),
            "{keys:?}"
        );

        // 当前版本被作者收起：不在下拉里，没有一条 current 为真；发布时刻照样从原始列表里取来比新旧。
        let choices = petalfall
            .modrinth_pack_versions(
                &binding(),
                Some(&version_ref("v4", None)),
                &fabric_line(),
                &[],
            )
            .await
            .unwrap();
        assert!(choices.iter().all(|choice| !choice.current));
        let newer: Vec<&str> = choices
            .iter()
            .filter(|choice| choice.newer)
            .map(|choice| choice.brief.version_id.as_str())
            .collect();
        assert_eq!(newer, vec!["v2"]);

        // 记着的发布时刻优先于列表；不知道当前版本时一条都不算更新。
        let choices = petalfall
            .modrinth_pack_versions(
                &binding(),
                Some(&version_ref("v1", Some("2026-02-20T00:00:00Z"))),
                &fabric_line(),
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            choices.iter().filter(|choice| choice.newer).count(),
            1,
            "只有 v2 晚于记着的时刻"
        );
        let choices = petalfall
            .modrinth_pack_versions(&binding(), None, &fabric_line(), &[])
            .await
            .unwrap();
        assert!(
            choices
                .iter()
                .all(|choice| !choice.newer && !choice.current)
        );
    }

    /// 按请求头里的 Range 回 206 与对应片段，不带 Range 时回 200 整包。
    struct RangeServer {
        body: Arc<Vec<u8>>,
    }

    impl Respond for RangeServer {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let total = self.body.len();
            let Some(spec) = request
                .headers
                .get("range")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("bytes="))
            else {
                return ResponseTemplate::new(200).set_body_bytes(self.body.as_slice());
            };
            let (start, end) = spec.split_once('-').unwrap();
            let start: usize = start.parse().unwrap();
            let end = end.parse::<usize>().unwrap().min(total - 1);
            ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes {start}-{end}/{total}").as_str(),
                )
                .set_body_bytes(&self.body[start..=end])
        }
    }

    /// 打一个 .mrpack：给定的条目、一大块不会被读到的填充、清单。
    fn mrpack(manifest: &Value, entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            writer.start_file(*name, deflated).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("filler.bin", stored).unwrap();
        writer.write_all(&vec![7u8; 1024 * 1024]).unwrap();
        writer.start_file("modrinth.index.json", deflated).unwrap();
        writer.write_all(manifest.to_string().as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn manifest(files: Value) -> Value {
        json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "2.0.0", "name": "Petal Pack",
            "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.16.10" },
            "files": files
        })
    }

    const PACK_ROUTE: &str = "/packs/v2.mrpack";

    /// 挂上版本 v2：`project` 是它所属的工程，`sha512` 是主文件的 SHA-512（`None` 为平台没给）。
    async fn serve_version(
        server: &MockServer,
        project: &str,
        pack: Vec<u8>,
        sha512: Option<&str>,
    ) -> usize {
        let total = pack.len();
        let mut hashes = json!({ "sha1": "ABCDEF0123456789ABCDEF0123456789ABCDEF01" });
        if let Some(sha512) = sha512 {
            hashes["sha512"] = json!(sha512);
        }
        Mock::given(method("GET"))
            .and(path("/version/v2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(with(
                pack_version("v2", "2026-03-01T00:00:00Z"),
                json!({
                    "project_id": project,
                    "files": [{ "url": format!("{}{PACK_ROUTE}", server.uri()), "filename": "petal-2.0.0.mrpack",
                                "primary": true, "size": total, "hashes": hashes }]
                }),
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(PACK_ROUTE))
            .respond_with(RangeServer {
                body: Arc::new(pack),
            })
            .mount(server)
            .await;
        total
    }

    async fn pack_requests(server: &MockServer) -> Vec<Request> {
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path() == PACK_ROUTE)
            .collect()
    }

    /// 期望状态：清单的远程文件与叠层后的覆盖文件按落点合并（覆盖文件压过同落点的远程文件，不分大小写），
    /// 按 key 排序，策略按目录；包只按范围读，不整包下载。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desired_state_merges_manifest_and_overrides_without_downloading_the_pack() {
        let manifest = manifest(json!([
            { "path": "mods/sodium.jar", "hashes": { "sha1": "AB".repeat(20), "sha512": "CD".repeat(64) },
              "downloads": ["https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium.jar"], "fileSize": 1000 },
            { "path": "mods/extra.jar", "hashes": { "sha1": "c".repeat(40) },
              "downloads": ["https://github.com/a/b/releases/download/1/extra.jar"], "fileSize": 2000,
              "env": { "client": "optional", "server": "required" } },
            { "path": "config/sodium.json", "hashes": { "sha1": "d".repeat(40), "sha512": "e".repeat(128) },
              "downloads": ["https://cdn.modrinth.com/data/x/sodium.json"], "fileSize": 10 }
        ]));
        let sodium_config: &[u8] = b"{\"quality\":\"fast\"}";
        let startup_lower: &[u8] = b"// overrides";
        let startup_upper: &[u8] = b"// client-overrides wins";
        let pack = mrpack(
            &manifest,
            &[
                ("overrides/config/Sodium.json", sodium_config),
                ("overrides/kubejs/startup.js", startup_lower),
                ("client-overrides/kubejs/startup.js", startup_upper),
                ("overrides/options.txt", b"lang:en_us\n"),
                (
                    "overrides/config/yosbr/options.txt",
                    b"fov:90\nlang:en_us\n",
                ),
            ],
        );
        let server = MockServer::start().await;
        let total = serve_version(&server, PROJECT, pack, Some(&"F0".repeat(64))).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let (desired, reader) = petalfall.modrinth_desired(&binding(), "v2").await.unwrap();

        assert_eq!(desired.binding, binding());
        assert_eq!(
            desired.version,
            VersionRef {
                version_id: "v2".to_owned(),
                version_number: Some("v2+1.20.1".to_owned()),
                name: Some("Petal Pack v2".to_owned()),
                published_at: Some("2026-03-01T00:00:00Z".to_owned()),
            }
        );
        assert_eq!(
            desired.pack,
            PackFile {
                url: format!("{}{PACK_ROUTE}", server.uri()),
                file_name: "petal-2.0.0.mrpack".to_owned(),
                sha1: Some("abcdef0123456789abcdef0123456789abcdef01".to_owned()),
                sha512: "f0".repeat(64),
                size: total as u64,
            }
        );
        assert_eq!(desired.name, "Petal Pack");
        assert_eq!(desired.minecraft, "1.20.1");
        assert_eq!(
            desired.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.16.10".to_owned(),
            })
        );
        assert_eq!((desired.remote_files, desired.override_files), (3, 4));

        let summary: Vec<(&str, &str, FileOrigin, FilePolicy, Checksum, u64)> = desired
            .files
            .iter()
            .map(|file| {
                (
                    file.key.as_str(),
                    file.path.as_str(),
                    file.origin,
                    file.policy,
                    file.pack.clone(),
                    file.size,
                )
            })
            .collect();
        let crc = |bytes: &[u8]| Checksum::crc32(crc32fast::hash(bytes));
        let (managed, soft, seed) = (FilePolicy::Managed, FilePolicy::Soft, FilePolicy::Seed);
        let (remote, over) = (FileOrigin::Remote, FileOrigin::Override);
        assert_eq!(
            summary,
            vec![
                (
                    "config/sodium.json",
                    "config/Sodium.json",
                    over,
                    soft,
                    crc(sodium_config),
                    18
                ),
                (
                    "config/yosbr/options.txt",
                    "config/yosbr/options.txt",
                    over,
                    soft,
                    crc(b"fov:90\nlang:en_us\n"),
                    18
                ),
                (
                    "kubejs/startup.js",
                    "kubejs/startup.js",
                    over,
                    managed,
                    crc(startup_upper),
                    24
                ),
                (
                    "mods/extra.jar",
                    "mods/extra.jar",
                    remote,
                    managed,
                    Checksum::sha1(&"c".repeat(40)),
                    2000
                ),
                (
                    "mods/sodium.jar",
                    "mods/sodium.jar",
                    remote,
                    managed,
                    Checksum::sha1(&"ab".repeat(20)),
                    1000
                ),
                (
                    "options.txt",
                    "options.txt",
                    over,
                    seed,
                    crc(b"lang:en_us\n"),
                    11
                ),
            ]
        );
        let by_key: HashMap<&str, &DesiredFile> = desired
            .files
            .iter()
            .map(|file| (file.key.as_str(), file))
            .collect();
        let sodium = by_key["mods/sodium.jar"];
        assert_eq!(sodium.sha512.as_deref(), Some("cd".repeat(64).as_str()));
        assert_eq!(
            sodium.fetch,
            FileFetch::Remote {
                urls: vec![
                    "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium.jar".to_owned()
                ]
            }
        );
        assert!(!sodium.optional && by_key["mods/extra.jar"].optional);
        assert_eq!(by_key["mods/extra.jar"].sha512, None);
        let FileFetch::PackEntry(entry) = &by_key["kubejs/startup.js"].fetch else {
            panic!("覆盖文件应从包里取");
        };
        assert_eq!(entry.entry_name, "client-overrides/kubejs/startup.js");
        assert_eq!(reader.entry(entry.index).unwrap().name, entry.entry_name);
        // 改写集合：只有那几份设置文件有值。
        assert_eq!(by_key["options.txt"].rewrite, Some(Rewrite::Removed));
        assert_eq!(
            by_key["config/yosbr/options.txt"].rewrite,
            Some(Rewrite::Changed {
                checksum: Checksum::crc32(crc32fast::hash(b"fov:90\n")),
                size: 7,
            })
        );
        assert!(
            desired
                .files
                .iter()
                .filter(|file| !is_rewrite_target(file.path.as_str()))
                .all(|file| file.rewrite.is_none())
        );

        let requests = pack_requests(&server).await;
        assert!(
            requests
                .iter()
                .all(|request| request.headers.contains_key("range")),
            "包只按范围读"
        );
    }

    /// 版本属于别的工程：拒绝，且不去读那个包。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desired_state_rejects_a_version_of_another_project() {
        let server = MockServer::start().await;
        let pack = mrpack(&manifest(json!([])), &[]);
        serve_version(&server, "OtherPrj", pack, Some(&"a".repeat(128))).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let result = petalfall.modrinth_desired(&binding(), "v2").await;

        assert!(
            matches!(
                &result,
                Err(CoreError::PackSync(SyncError::VersionNotInProject { version_id, project_id }))
                    if version_id == "v2" && project_id == PROJECT
            ),
            "{result:?}"
        );
        assert!(pack_requests(&server).await.is_empty());
    }

    /// 版本在平台上取不到报 VersionUnavailable；主文件没有 SHA-512（或写坏了）报 Unverified，也不去读包。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desired_state_needs_the_version_and_its_pack_hash() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/version/gone"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let gone = petalfall.modrinth_desired(&binding(), "gone").await;
        assert!(
            matches!(
                &gone,
                Err(CoreError::PackSync(SyncError::VersionUnavailable { version_id })) if version_id == "gone"
            ),
            "{gone:?}"
        );

        serve_version(&server, PROJECT, mrpack(&manifest(json!([])), &[]), None).await;
        let unhashed = petalfall.modrinth_desired(&binding(), "v2").await;
        assert!(
            matches!(
                &unhashed,
                Err(CoreError::PackSync(SyncError::Unverified { what })) if what == "整合包的校验值"
            ),
            "{unhashed:?}"
        );
        assert!(pack_requests(&server).await.is_empty());
    }

    /// 改写集合的结果与导入时实际落盘的一致：同一批字节按导入的两步写到盘上，再与期望状态里记的比，
    /// 语言开关开着与关着各一遍。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rewrite_set_matches_what_import_leaves_on_disk() {
        let targets: [(&str, &[u8]); 5] = [
            ("options.txt", b"lang:en_us\r\n"),
            ("config/yosbr/options.txt", b"fov:90\nlang:en_us\n"),
            ("config/defaultoptions/options.txt", b"lang:zh_cn\n"),
            ("config/defaultoptions/extra/options.txt", b"lang:en_us"),
            ("config/other.txt", b"lang:en_us\n"),
        ];
        let entries: Vec<(String, &[u8])> = targets
            .iter()
            .map(|(path, bytes)| (format!("overrides/{path}"), *bytes))
            .collect();
        let entries: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, bytes)| (name.as_str(), *bytes))
            .collect();
        let server = MockServer::start().await;
        serve_version(
            &server,
            PROJECT,
            mrpack(&manifest(json!([])), &entries),
            Some(&"a".repeat(128)),
        )
        .await;

        for follow_language in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let mut petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());
            petalfall.set_follow_system_game_language(follow_language);
            let (desired, _) = petalfall.modrinth_desired(&binding(), "v2").await.unwrap();

            // 照导入的次序：按开关去默认语言行，再删空的 options.txt。
            let working = tmp.path().join("imported");
            for (path, bytes) in &targets {
                let file = working.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
            if follow_language {
                drop_pack_default_language(&working).await.unwrap();
            }
            remove_blank_options_file(&working).await.unwrap();

            for (path, original) in &targets {
                let file = desired
                    .files
                    .iter()
                    .find(|file| file.path.as_str() == *path)
                    .unwrap();
                let expected = if !is_rewrite_target(path) {
                    None
                } else {
                    Some(match std::fs::read(working.join(path)) {
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Rewrite::Removed,
                        Err(err) => panic!("{err}"),
                        Ok(bytes) if bytes == *original => Rewrite::Same,
                        Ok(bytes) => Rewrite::Changed {
                            checksum: Checksum::crc32(crc32fast::hash(&bytes)),
                            size: bytes.len() as u64,
                        },
                    })
                };
                assert_eq!(file.rewrite, expected, "{path}，语言开关 {follow_language}");
            }
            // 开关开着时几种结果都出现了，用例确实走到了改写、删除与原样三支。
            if follow_language {
                let rewrites: Vec<&Rewrite> = desired
                    .files
                    .iter()
                    .filter_map(|file| file.rewrite.as_ref())
                    .collect();
                assert!(rewrites.contains(&&Rewrite::Removed));
                assert!(rewrites.contains(&&Rewrite::Same));
                assert!(
                    rewrites
                        .iter()
                        .any(|rewrite| matches!(rewrite, Rewrite::Changed { .. }))
                );
            }
        }
    }

    /// 改写集合里的远程文件：地址按顺序换，下到的字节对上清单的大小与 sha1 才用；全都不成或超过上限报 Unverified。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn remote_rewrite_target_is_fetched_and_checked() {
        let server = MockServer::start().await;
        let good: &[u8] = b"lang:en_us\nfov:70\n";
        Mock::given(method("GET"))
            .and(path("/broken"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/tampered"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(b"lang:en_us\nfov:99\n".as_slice()),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/good"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(good))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let http = petalfall_at(tmp.path()).http();
        let url = |route: &str| format!("{}{route}", server.uri());
        let expect = checksum_bytes(good, ChecksumAlgo::Sha1);

        let bytes = fetch_rewrite_target(
            &http,
            &[url("/broken"), url("/tampered"), url("/good")],
            &expect,
            good.len() as u64,
        )
        .await
        .unwrap();
        assert_eq!(bytes, good);

        let failed = fetch_rewrite_target(
            &http,
            &[url("/broken"), url("/tampered")],
            &expect,
            good.len() as u64,
        )
        .await;
        assert!(
            matches!(&failed, Err(CoreError::PackSync(SyncError::Unverified { what })) if what == "整合包里的游戏设置文件"),
            "{failed:?}"
        );

        let before = server.received_requests().await.unwrap().len();
        let oversized =
            fetch_rewrite_target(&http, &[url("/good")], &expect, REWRITE_READ_LIMIT + 1).await;
        assert!(matches!(
            oversized,
            Err(CoreError::PackSync(SyncError::Unverified { .. }))
        ));
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            before,
            "超限的不发请求"
        );
    }

    fn request(
        key: &str,
        side: AttributionSide,
        sha512: &str,
        on_platform_cdn: bool,
    ) -> AttributionRequest {
        AttributionRequest {
            key: PathKey::of(key),
            side,
            sha512: sha512.to_owned(),
            on_platform_cdn,
        }
    }

    /// 平台上的 Mod 版本。
    fn mod_version(id: &str, project: &str, date: &str) -> Value {
        with(
            pack_version(id, date),
            json!({ "project_id": project, "name": format!("{project} {id}") }),
        )
    }

    fn project(id: &str, title: &str) -> Value {
        json!({
            "id": id, "title": title, "description": "", "project_type": "mod", "downloads": 0
        })
    }

    /// 反查只发在平台 CDN 上的文件的哈希（去重、一次、算法 sha512），再一次取工程标题；
    /// GitHub 地址的文件即使平台查得到也算整合包自带；查不到的哈希不在结果里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn attribution_counts_only_files_on_the_platform_cdn() {
        let (a, b, g, u) = (
            "a".repeat(128),
            "b".repeat(128),
            "9".repeat(128),
            "c".repeat(128),
        );
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                a.clone(): mod_version("va", "ProjA", "2026-01-01T00:00:00Z"),
                b.clone(): mod_version("vb", "ProjB", "2026-02-01T00:00:00Z"),
                g.clone(): mod_version("vg", "ProjG", "2026-03-01T00:00:00Z"),
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                project("ProjA", "Sodium"),
                project("ProjB", "Lithium"),
            ])))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let attributions = petalfall
            .modrinth_attribute(&[
                request("mods/a.jar", AttributionSide::Desired, &a, true),
                request("mods/a-copy.jar", AttributionSide::Desired, &a, true),
                request("mods/b.jar", AttributionSide::Ledger, &b, true),
                request("mods/github.jar", AttributionSide::Desired, &g, false),
                request("mods/unknown.jar", AttributionSide::Desired, &u, true),
            ])
            .await
            .unwrap();

        let sodium = Attribution {
            project_id: "ProjA".to_owned(),
            version_id: "va".to_owned(),
            title: Some("Sodium".to_owned()),
            published_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        assert_eq!(
            attributions.desired,
            HashMap::from([
                (PathKey::of("mods/a.jar"), sodium.clone()),
                (PathKey::of("mods/a-copy.jar"), sodium),
            ])
        );
        assert_eq!(
            attributions.ledger,
            HashMap::from([(
                PathKey::of("mods/b.jar"),
                Attribution {
                    project_id: "ProjB".to_owned(),
                    version_id: "vb".to_owned(),
                    title: Some("Lithium".to_owned()),
                    published_at: "2026-02-01T00:00:00Z".to_owned(),
                }
            )])
        );

        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[0].body_json::<Value>().unwrap(),
            json!({ "hashes": [a, b, u], "algorithm": "sha512" })
        );
        let ids: Value = serde_json::from_str(
            &sent[1]
                .url
                .query_pairs()
                .find(|(key, _)| key == "ids")
                .unwrap()
                .1,
        )
        .unwrap();
        assert_eq!(
            ids,
            json!(["ProjA", "ProjB"]),
            "GitHub 那份查出的工程不去取"
        );
    }

    /// 没有在平台 CDN 上的文件时一个请求都不发。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn attribution_without_platform_files_sends_nothing() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let attributions = petalfall
            .modrinth_attribute(&[request(
                "mods/x.jar",
                AttributionSide::Desired,
                &"a".repeat(128),
                false,
            )])
            .await
            .unwrap();

        assert_eq!(attributions, Attributions::default());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 批量反查回 500、取工程回 500、工程响应里缺了查出来的工程：都报 Unverified，不当成查不到。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn attribution_that_is_not_complete_is_unverified() {
        let a = "a".repeat(128);
        let requests = [request("mods/a.jar", AttributionSide::Desired, &a, true)];
        let tmp = tempfile::tempdir().unwrap();
        let is_unverified = |result: &Result<Attributions>| matches!(result, Err(CoreError::PackSync(SyncError::Unverified { what })) if what == "整合包文件的来源");

        let lookup_fails = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&lookup_fails)
            .await;
        let result = petalfall_at(tmp.path())
            .with_modrinth_base(lookup_fails.uri())
            .modrinth_attribute(&requests)
            .await;
        assert!(is_unverified(&result), "{result:?}");

        for projects in [
            ResponseTemplate::new(500),
            ResponseTemplate::new(200).set_body_json(json!([])),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/version_files"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    a.clone(): mod_version("va", "ProjA", "2026-01-01T00:00:00Z"),
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/projects"))
                .respond_with(projects)
                .mount(&server)
                .await;
            let result = petalfall_at(tmp.path())
                .with_modrinth_base(server.uri())
                .modrinth_attribute(&requests)
                .await;
            assert!(is_unverified(&result), "{result:?}");
        }
    }

    fn pack_record(version_id: Option<&str>, sha512: Option<&str>) -> PackRecord {
        PackRecord {
            platform: Some(Platform::Modrinth),
            project_id: Some(PROJECT.to_owned()),
            version: version_id.map(|id| version_ref(id, None)),
            sha512: sha512.map(str::to_owned),
            size: Some(1024),
            hash_source: Lenient::Known(HashSource::Computed),
            minecraft: "1.20.1".to_owned(),
            loader: None,
            extra: Default::default(),
        }
    }

    fn platform_version(id: &str, sha512: Option<&str>) -> ModrinthVersion {
        let mut version = pack_version(id, "2026-01-01T00:00:00Z");
        match sha512 {
            Some(sha512) => version["files"][0]["hashes"]["sha512"] = json!(sha512),
            None => {
                version["files"][0]["hashes"]
                    .as_object_mut()
                    .unwrap()
                    .remove("sha512");
            }
        }
        serde_json::from_value(version).unwrap()
    }

    /// 包内容被换：同一个版本 id，平台此刻的主文件 SHA-512 与账本记的不同时记一条；只差大小写、
    /// 别的版本、任一边没有 SHA-512 都不记。
    #[test]
    fn replaced_pack_content_is_detected() {
        let recorded = "a".repeat(128);
        let seen = "B".repeat(128);
        let record = pack_record(Some("v1"), Some(&recorded));

        assert_eq!(
            modified_after_publish(&record, &platform_version("v1", Some(&seen)), 42),
            Some(ModifiedVersion {
                version_id: "v1".to_owned(),
                recorded_sha512: recorded.clone(),
                seen_sha512: "b".repeat(128),
                seen_at: 42,
                extra: Default::default(),
            })
        );
        assert_eq!(
            modified_after_publish(
                &record,
                &platform_version("v1", Some(&recorded.to_uppercase())),
                42
            ),
            None
        );
        assert_eq!(
            modified_after_publish(&record, &platform_version("v2", Some(&seen)), 42),
            None
        );
        assert_eq!(
            modified_after_publish(&record, &platform_version("v1", None), 42),
            None
        );
        assert_eq!(
            modified_after_publish(
                &pack_record(Some("v1"), None),
                &platform_version("v1", Some(&seen)),
                42
            ),
            None
        );
        assert_eq!(
            modified_after_publish(
                &pack_record(None, Some(&recorded)),
                &platform_version("v1", Some(&seen)),
                42
            ),
            None
        );
    }
}
