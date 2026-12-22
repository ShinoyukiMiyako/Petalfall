//! CurseForge 平台整合包的清单归一与期望状态构建。
//!
//! 流程：取整合包这一版的文件元数据并按用途核对状态 → 按范围读取远端压缩包目录与 `manifest.json`
//! （受限包本体已认领到本地暂存位时直接本地读）→ 批量查询引用文件与所属工程元数据 → 按用途判定引用文件
//! 状态并合并覆盖层（覆盖文件压过同落点的远程文件），同时对导入时会改写的设置文件算出改写后的校验值。

use std::collections::{BTreeSet, HashMap};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use petalfall_modpack::{OverrideEntry, PackManifest, RemoteFiles, SafeRelativePath};
use petalfall_modplatform::{CurseForgeFile, CurseForgeFileState, Platform};

use crate::blocked::{BlockedFile, single_blocked};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::game_lang::{Rewritten, is_rewrite_target, rewrite_pack_bytes};
use crate::modpack::{CurseForgeIndex, read_pack_blocking};
use crate::modpack_summary::RemotePackReader;
use crate::pack_sync::error::SyncError;
use crate::pack_sync::hash::{Checksum, ChecksumAlgo, checksum_bytes};
use crate::pack_sync::model::{
    Attribution, Attributions, Binding, DesiredFile, DesiredState, FileFetch, PackFile, PathKey,
    Rewrite, VersionRef,
};
use crate::pack_sync::planner::CurseForgeAttributionTargets;
use crate::pack_sync::policy::policy_for;
use crate::pack_sync::store::FileOrigin;
use crate::resources::{
    FallbackUrl, curseforge_fallback_url, is_safe_platform_file_name, join_landing,
};

/// 改写集合里的设置文件读进内存的上限，与 Modrinth 侧保持一致。
const REWRITE_READ_LIMIT: u64 = 1024 * 1024;
/// CurseForge 批量归属查询的单片上限。
const ATTRIBUTION_BATCH: usize = 200;
const ATTRIBUTION_WHAT: &str = "整合包文件的来源";

/// 构造 CurseForge 整合包期望状态的用途：更新目标对归档/不可用文件零容忍，补账允许已归档引用入账。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesiredPurpose {
    Target,
    Backfill,
}

/// 读取期望状态时顺带交回的包来源，供计划阶段复用做内容核对而避免重复下载整包。
pub(crate) enum DesiredPackSource {
    Remote(Box<RemotePackReader>),
    Local(PathBuf),
}

impl Petalfall {
    /// 读取 CurseForge 整合包指定文件版本的目录、清单与批量依赖元数据，归一化为期望状态。
    pub(crate) async fn curseforge_pack_desired(
        &self,
        project_id: u32,
        file_id: u32,
        purpose: DesiredPurpose,
    ) -> Result<DesiredState> {
        self.curseforge_pack_desired_with_source(project_id, file_id, purpose)
            .await
            .map(|(desired, _)| desired)
    }

    /// 同 [`Self::curseforge_pack_desired`]，同时返回已打开的远端读包器或已认领的本地包路径。
    pub(crate) async fn curseforge_pack_desired_with_source(
        &self,
        project_id: u32,
        file_id: u32,
        purpose: DesiredPurpose,
    ) -> Result<(DesiredState, DesiredPackSource)> {
        let client = self.curseforge_client()?;
        let pack_file = client.mod_file(project_id, file_id).await?.ok_or_else(|| {
            SyncError::VersionUnavailable {
                version_id: file_id.to_string(),
            }
        })?;
        if pack_file.mod_id != project_id {
            return Err(SyncError::VersionNotInProject {
                version_id: file_id.to_string(),
                project_id: project_id.to_string(),
            }
            .into());
        }
        check_file_state(project_id, file_id, pack_file.state(), purpose)?;
        if !is_safe_platform_file_name(&pack_file.file_name) {
            return Err(CoreError::UnsafeFileName {
                platform: Platform::CurseForge.display_name(),
                file_name: pack_file.file_name.clone(),
            });
        }

        let pack_url = match clean_url(pack_file.download_url.as_deref()) {
            Some(url) => Some((url, true)),
            None => curseforge_fallback_url(
                &client,
                project_id,
                file_id,
                &pack_file.file_name,
                self.config().download_restricted_curseforge_files,
            )
            .await?
            .map(|fallback| match fallback {
                FallbackUrl::Endpoint(url) => (url, true),
                // 推导 CDN 地址绝不挂 CurseForge 下载凭据。
                FallbackUrl::Derived(url) => (url, false),
            }),
        };

        let (pack_source, manifest, overrides, pack_size, resolved_url, send_cdn_credential) =
            match pack_url {
                Some((url, send_cdn_credential)) => {
                    let reader = self.open_remote_pack(&url, Platform::CurseForge).await?;
                    let overrides = reader.overrides()?;
                    let manifest = reader.manifest.clone();
                    let size = pack_file.file_length.unwrap_or(reader.total);
                    (
                        DesiredPackSource::Remote(Box::new(reader)),
                        manifest,
                        overrides,
                        size,
                        url,
                        send_cdn_credential,
                    )
                }
                None => {
                    let blocked_err = single_blocked(&client, project_id, |project| {
                        let mut blocked =
                            BlockedFile::new(project, &pack_file, pack_file.file_name.clone());
                        // 更新与计划流程只接受带 SHA-1 校验的认领副本，清零 32 位指纹避免前端误认领后重试死循环。
                        blocked.fingerprint = 0;
                        blocked
                    })
                    .await;
                    // 更新与计划流程只接受带 SHA-1 校验的认领副本，不退回 32 位指纹。
                    let Some(expected_sha1) = pack_file
                        .sha1()
                        .map(str::trim)
                        .filter(|hex| !hex.is_empty())
                    else {
                        return Err(blocked_err);
                    };
                    let (blocked, staged) = self.claimed_instead_of(blocked_err).await?;
                    let actual_sha1 = petalfall_base::fs::sha1_hex(&staged).await?;
                    if !actual_sha1.eq_ignore_ascii_case(expected_sha1) {
                        return Err(CoreError::FileDistributionBlocked {
                            files: vec![blocked],
                        });
                    }
                    let archive = read_pack_blocking(staged.clone()).await?;
                    let meta = tokio::fs::metadata(&staged).await.map_err(|source| {
                        petalfall_base::Error::Io {
                            path: staged.clone(),
                            source,
                        }
                    })?;
                    let size = pack_file.file_length.unwrap_or(meta.len());
                    (
                        DesiredPackSource::Local(staged),
                        archive.manifest,
                        archive.overrides,
                        size,
                        String::new(),
                        false,
                    )
                }
            };

        let RemoteFiles::CurseForge(refs) = &manifest.remote else {
            return Err(petalfall_modpack::Error::ManifestInvalid {
                document: "manifest.json",
                reason: "整合包清单不是 CurseForge 格式".to_owned(),
            }
            .into());
        };

        let index = CurseForgeIndex::fetch(&client, refs).await?;
        let mut merged: HashMap<PathKey, DesiredFile> =
            HashMap::with_capacity(refs.len() + overrides.len());
        for reference in refs {
            let Some(file) = index.files.get(&reference.file_id) else {
                return Err(pack_file_unavailable(
                    reference.project_id,
                    reference.file_id,
                    "missing",
                ));
            };
            if file.mod_id != reference.project_id {
                return Err(SyncError::VersionNotInProject {
                    version_id: reference.file_id.to_string(),
                    project_id: reference.project_id.to_string(),
                }
                .into());
            }
            check_file_state(
                reference.project_id,
                reference.file_id,
                file.state(),
                purpose,
            )?;
            let (_, sub) = index.locate(reference)?;
            let desired = remote_file(reference.project_id, reference.file_id, file, sub)?;
            merged.insert(desired.key.clone(), desired);
        }
        // 覆盖文件在导入时晚于远程文件解出，同一落点由覆盖文件压过远程文件。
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
            if let FileFetch::PackEntry(entry) = &file.fetch {
                let bytes = read_pack_entry_bytes(&pack_source, entry).await?;
                file.rewrite = Some(rewrite_of(file, &bytes, drop_language));
            }
        }

        let desired = build_desired_state(
            project_id,
            &pack_file,
            &manifest,
            resolved_url,
            send_cdn_credential,
            pack_size,
            files,
            refs.len(),
            overrides.len(),
        );
        Ok((desired, pack_source))
    }

    /// 批量补全 CurseForge 平台文件的工程标题与发布时刻，供计划阶段区分平台文件、配对改名更新与识别单 Mod 降级。
    ///
    /// 任一平台批量请求失败时报 [`SyncError::Unverified`]；期望侧文件若实属其他工程直接拒收；
    /// 账本里已被删除或归档的历史文件在平台响应中缺席时仍保留其工程号与文件号，只缺省标题与发布时刻。
    pub(crate) async fn curseforge_attribute(
        &self,
        targets: &CurseForgeAttributionTargets,
    ) -> Result<Attributions> {
        if targets.desired.is_empty() && targets.ledger.is_empty() {
            return Ok(Attributions::default());
        }
        let client = self.curseforge_client().map_err(|err| {
            tracing::warn!(error = %err, "获取 CurseForge 客户端以查询文件归属失败");
            CoreError::from(SyncError::Unverified {
                what: ATTRIBUTION_WHAT.to_owned(),
            })
        })?;
        let file_ids: Vec<u32> = targets
            .desired
            .iter()
            .chain(targets.ledger.iter())
            .map(|(_, _, file_id)| *file_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let project_ids: Vec<u32> = targets
            .desired
            .iter()
            .chain(targets.ledger.iter())
            .map(|(_, project_id, _)| *project_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut file_meta: HashMap<u32, (u32, Option<String>)> =
            HashMap::with_capacity(file_ids.len());
        for batch in file_ids.chunks(ATTRIBUTION_BATCH) {
            let files = client.get_files(batch).await.map_err(|err| {
                tracing::warn!(error = %err, "批量查询 CurseForge 文件归属元数据失败");
                CoreError::from(SyncError::Unverified {
                    what: ATTRIBUTION_WHAT.to_owned(),
                })
            })?;
            for file in files {
                let date = file.file_date.filter(|date| !date.is_empty());
                file_meta.insert(file.id, (file.mod_id, date));
            }
        }

        let mut mod_titles: HashMap<u32, String> = HashMap::with_capacity(project_ids.len());
        for batch in project_ids.chunks(ATTRIBUTION_BATCH) {
            let mods = client.get_mods(batch).await.map_err(|err| {
                tracing::warn!(error = %err, "批量查询 CurseForge 工程归属元数据失败");
                CoreError::from(SyncError::Unverified {
                    what: ATTRIBUTION_WHAT.to_owned(),
                })
            })?;
            for project in mods {
                if !project.name.is_empty() {
                    mod_titles.insert(project.id, project.name);
                }
            }
        }

        let mut attributions = Attributions::default();
        for (key, project_id, file_id) in &targets.desired {
            let Some((actual_mod_id, date)) = file_meta.get(file_id) else {
                return Err(SyncError::Unverified {
                    what: ATTRIBUTION_WHAT.to_owned(),
                }
                .into());
            };
            if actual_mod_id != project_id {
                return Err(SyncError::VersionNotInProject {
                    version_id: file_id.to_string(),
                    project_id: project_id.to_string(),
                }
                .into());
            }
            attributions.desired.insert(
                key.clone(),
                Attribution {
                    project_id: project_id.to_string(),
                    version_id: file_id.to_string(),
                    title: mod_titles.get(project_id).cloned(),
                    published_at: date.clone().unwrap_or_default(),
                },
            );
        }
        for (key, project_id, file_id) in &targets.ledger {
            if let Some((actual_mod_id, _)) = file_meta.get(file_id)
                && actual_mod_id != project_id
            {
                tracing::warn!(
                    project_id,
                    actual_mod_id,
                    file_id,
                    "账本记录的 CurseForge 文件与平台实际所属工程不符，忽略其归属信息"
                );
                continue;
            }
            let published_at = file_meta
                .get(file_id)
                .and_then(|(_, date)| date.clone())
                .unwrap_or_default();
            attributions.ledger.insert(
                key.clone(),
                Attribution {
                    project_id: project_id.to_string(),
                    version_id: file_id.to_string(),
                    title: mod_titles.get(project_id).cloned(),
                    published_at,
                },
            );
        }
        Ok(attributions)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_desired_state(
    project_id: u32,
    pack_file: &CurseForgeFile,
    manifest: &PackManifest,
    pack_url: String,
    send_cdn_credential: bool,
    pack_size: u64,
    files: Vec<DesiredFile>,
    remote_files: usize,
    override_files: usize,
) -> DesiredState {
    let version_number = manifest
        .version
        .clone()
        .filter(|version| !version.is_empty())
        .or_else(|| Some(pack_file.file_name.clone()));
    DesiredState {
        binding: Some(Binding {
            platform: Platform::CurseForge,
            project_id: project_id.to_string(),
        }),
        signed: None,
        version: VersionRef {
            version_id: pack_file.id.to_string(),
            version_number,
            name: Some(pack_file.display_name.clone()).filter(|name| !name.is_empty()),
            published_at: pack_file
                .file_date
                .clone()
                .filter(|published| !published.is_empty()),
        },
        pack: PackFile {
            url: pack_url,
            file_name: pack_file.file_name.clone(),
            sha1: pack_file.sha1().map(str::to_ascii_lowercase),
            sha512: None,
            size: pack_size,
            send_cdn_credential,
        },
        name: manifest.name.clone(),
        minecraft: manifest.minecraft.clone(),
        loader: manifest.loader.clone(),
        recommended_ram_mb: manifest.recommended_ram_mb,
        source_format: manifest.source_format,
        files,
        remote_files,
        override_files,
    }
}

fn check_file_state(
    project_id: u32,
    file_id: u32,
    state: CurseForgeFileState,
    purpose: DesiredPurpose,
) -> Result<()> {
    match (purpose, state) {
        (_, CurseForgeFileState::Usable) => Ok(()),
        (_, CurseForgeFileState::Malware) => {
            Err(pack_file_unavailable(project_id, file_id, "malware"))
        }
        (DesiredPurpose::Target, CurseForgeFileState::Withdrawn) => {
            Err(pack_file_unavailable(project_id, file_id, "withdrawn"))
        }
        (DesiredPurpose::Target, CurseForgeFileState::Unusable) => {
            Err(pack_file_unavailable(project_id, file_id, "unusable"))
        }
        (
            DesiredPurpose::Backfill,
            CurseForgeFileState::Withdrawn | CurseForgeFileState::Unusable,
        ) => Ok(()),
    }
}

fn pack_file_unavailable(project_id: u32, file_id: u32, state: &'static str) -> CoreError {
    CoreError::PackFileUnavailable {
        platform: Platform::CurseForge.display_name(),
        project_id: project_id.to_string(),
        file_id: file_id.to_string(),
        state,
    }
}

fn clean_url(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
}

fn remote_file(
    project_id: u32,
    file_id: u32,
    file: &CurseForgeFile,
    sub: &'static str,
) -> Result<DesiredFile> {
    let landing = join_landing(sub, &file.file_name);
    let path = SafeRelativePath::new(landing.as_str()).map_err(|source| {
        petalfall_modpack::Error::UnsafePath {
            path: landing.clone(),
            source,
        }
    })?;
    let pack = match file.sha1().map(str::trim).filter(|hex| !hex.is_empty()) {
        Some(sha1) => Checksum::sha1(sha1),
        // 平台缺失 SHA-1 时使用非 sha1 前缀占位，避免下游误将空串当成有效 SHA-1 参与校验或认领。
        None => serde_json::from_value(serde_json::Value::String(format!("cf-file:{file_id}")))
            .expect("Checksum 由字符串反序列化不会失败"),
    };
    Ok(DesiredFile {
        key: PathKey::of(path.as_str()),
        policy: policy_for(path.as_str()),
        path,
        origin: FileOrigin::Remote,
        pack,
        size: file.file_length.unwrap_or(0),
        sha512: None,
        fetch: FileFetch::CurseForge {
            project_id,
            file_id,
            file_name: file.file_name.clone(),
            sub,
            download_url: clean_url(file.download_url.as_deref()),
        },
        optional: false,
        rewrite: None,
    })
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

async fn read_pack_entry_bytes(
    source: &DesiredPackSource,
    entry: &OverrideEntry,
) -> Result<Vec<u8>> {
    match source {
        DesiredPackSource::Remote(reader) => {
            let raw = reader
                .entry(entry.index)
                .expect("覆盖文件的序号取自同一份中央目录");
            reader.read_entry_bytes(raw, REWRITE_READ_LIMIT).await
        }
        DesiredPackSource::Local(pack_path) => {
            let pack = pack_path.clone();
            let entry = entry.clone();
            tokio::task::spawn_blocking(move || read_local_entry_bytes(&pack, &entry)).await?
        }
    }
}

fn read_local_entry_bytes(pack: &Path, entry: &OverrideEntry) -> Result<Vec<u8>> {
    if entry.size > REWRITE_READ_LIMIT {
        return Err(CoreError::RemotePack {
            url: pack.display().to_string(),
            reason: format!("{} 解压后 {} 字节，超出上限", entry.entry_name, entry.size),
        });
    }
    let file = std::fs::File::open(pack).map_err(|source| petalfall_base::Error::Io {
        path: pack.to_path_buf(),
        source,
    })?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file)).map_err(|source| {
        petalfall_modpack::Error::Corrupt {
            path: pack.to_path_buf(),
            source: Box::new(source),
        }
    })?;
    let mut member =
        archive
            .by_index(entry.index)
            .map_err(|source| petalfall_modpack::Error::Corrupt {
                path: pack.to_path_buf(),
                source: Box::new(source),
            })?;
    let name = petalfall_modpack::entry_name(&member).map_err(|source| {
        petalfall_modpack::Error::Corrupt {
            path: pack.to_path_buf(),
            source: Box::new(source),
        }
    })?;
    if name != entry.entry_name {
        return Err(petalfall_modpack::Error::Corrupt {
            path: pack.to_path_buf(),
            source: Box::new(zip::result::ZipError::InvalidArchive(
                format!("第 {} 个条目已不是 {}", entry.index, entry.entry_name).into(),
            )),
        }
        .into());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(entry.size).unwrap_or(0));
    member
        .by_ref()
        .take(REWRITE_READ_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| petalfall_base::Error::Io {
            path: pack.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > REWRITE_READ_LIMIT {
        return Err(CoreError::RemotePack {
            url: pack.display().to_string(),
            reason: format!(
                "{} 解压后超出 {REWRITE_READ_LIMIT} 字节上限",
                entry.entry_name
            ),
        });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Arc;

    use petalfall_modpack::{PackLoader, PackLoaderKind, SourceFormat};
    use petalfall_modplatform::file_status;
    use serde_json::{Value, json};
    use sha1::{Digest, Sha1};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::instances::tests::petalfall_at;
    use crate::pack_sync::model::{LineChange, PackLine};
    use crate::pack_sync::policy::FilePolicy;
    use crate::pack_sync::store::{HashSource, Lenient, PackRecord};

    const PACK_PROJECT: u32 = 900_001;
    const PACK_FILE_ID: u32 = 5_001_000;
    const PACK_ROUTE: &str = "/files/5001/0/petal-pack-2.0.zip";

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

    fn cf_pack_zip(manifest: &Value, entries: &[(&str, &[u8])]) -> Vec<u8> {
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
        writer.write_all(&vec![3u8; 512 * 1024]).unwrap();
        writer.start_file("manifest.json", deflated).unwrap();
        writer.write_all(manifest.to_string().as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn cf_manifest(files: Value) -> Value {
        json!({
            "minecraft": {
                "version": "1.20.1",
                "modLoaders": [
                    { "id": "forge-47.2.0", "primary": true }
                ],
                "recommendedRam": 6144
            },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "Petal CF Pack",
            "version": "2.0.0",
            "author": "PetalAuthor",
            "files": files,
            "overrides": "overrides"
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn cf_file_json(
        id: u32,
        mod_id: u32,
        file_name: &str,
        sha1: Option<&str>,
        size: u64,
        download_url: Option<&str>,
        status: Option<u8>,
        is_available: Option<bool>,
    ) -> Value {
        let mut hashes = Vec::new();
        if let Some(sha1) = sha1 {
            hashes.push(json!({ "value": sha1, "algo": 1 }));
        }
        let mut obj = json!({
            "id": id,
            "modId": mod_id,
            "displayName": format!("Display {file_name}"),
            "fileName": file_name,
            "releaseType": 1,
            "hashes": hashes,
            "fileDate": "2026-03-10T12:00:00Z",
            "fileLength": size,
            "downloadCount": 1000,
            "downloadUrl": download_url,
            "gameVersions": ["1.20.1", "Forge"],
            "dependencies": [],
            "fileFingerprint": 123_456_789u64
        });
        if let Some(status) = status {
            obj["fileStatus"] = json!(status);
        }
        if let Some(avail) = is_available {
            obj["isAvailable"] = json!(avail);
        }
        obj
    }

    fn cf_mod_json(id: u32, slug: &str, class_id: u32) -> Value {
        json!({
            "id": id,
            "name": slug,
            "slug": slug,
            "summary": "summary",
            "classId": class_id,
            "links": {
                "websiteUrl": format!("https://www.curseforge.com/minecraft/mc-mods/{slug}")
            }
        })
    }

    fn sha1_hex(bytes: &[u8]) -> String {
        Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    async fn mount_pack_file(
        server: &MockServer,
        pack: Vec<u8>,
        download_url: Option<String>,
        status: Option<u8>,
        is_available: Option<bool>,
    ) -> (usize, String) {
        let len = pack.len();
        let sha1 = sha1_hex(&pack);
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file_json(
                    PACK_FILE_ID,
                    PACK_PROJECT,
                    "petal-pack-2.0.zip",
                    Some(&sha1),
                    len as u64,
                    download_url.as_deref(),
                    status,
                    is_available,
                )
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(PACK_ROUTE))
            .respond_with(RangeServer {
                body: Arc::new(pack),
            })
            .mount(server)
            .await;
        (len, sha1)
    }

    async fn mount_batch(server: &MockServer, files: Vec<Value>, mods: Vec<Value>) {
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": files })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": mods })))
            .mount(server)
            .await;
    }

    fn facade(tmp: &tempfile::TempDir, server: &MockServer) -> Petalfall {
        petalfall_at(tmp.path())
            .with_curseforge_base(server.uri())
            .with_curseforge_key("test-cf-key")
    }

    /// 正常构建期望状态：按工程大类定落点、忽略 required=false、覆盖文件压过同名下载文件、
    /// 计算改写设置文件，且只按范围读包不整包下载。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn builds_desired_state_with_overrides_winning_and_required_false_dropped() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([
            { "projectID": 100, "fileID": 1001, "required": true },
            { "projectID": 200, "fileID": 2001, "required": true },
            { "projectID": 300, "fileID": 3001, "required": false },
            { "projectID": 400, "fileID": 4001, "required": true }
        ]));
        let override_jar = b"PK\x03\x04bundled-replacement";
        let pack = cf_pack_zip(
            &manifest,
            &[
                ("overrides/mods/OverrideMe.jar", override_jar),
                ("overrides/config/example.toml", b"k = 1\n"),
                ("overrides/options.txt", b"lang:en_us\n"),
            ],
        );
        let url = format!("{}{PACK_ROUTE}", server.uri());
        let (total, pack_sha1) = mount_pack_file(
            &server,
            pack,
            Some(url.clone()),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;
        mount_batch(
            &server,
            vec![
                cf_file_json(
                    1001,
                    100,
                    "sodium.jar",
                    Some(&"AB".repeat(20)),
                    1024,
                    Some("https://edge.forgecdn.net/files/1/1/sodium.jar"),
                    Some(file_status::APPROVED),
                    Some(true),
                ),
                cf_file_json(
                    2001,
                    200,
                    "overrideme.jar",
                    Some(&"CD".repeat(20)),
                    2048,
                    None,
                    Some(file_status::RELEASED),
                    Some(true),
                ),
                cf_file_json(
                    4001,
                    400,
                    "faithful.zip",
                    Some(&"EF".repeat(20)),
                    4096,
                    Some(""),
                    Some(file_status::APPROVED),
                    Some(true),
                ),
            ],
            vec![
                cf_mod_json(100, "sodium", 6),
                cf_mod_json(200, "overrideme", 6),
                cf_mod_json(400, "faithful", 12),
            ],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        let desired = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap();

        assert_eq!(
            desired.binding,
            Some(Binding {
                platform: Platform::CurseForge,
                project_id: PACK_PROJECT.to_string(),
            })
        );
        assert_eq!(desired.version.version_id, PACK_FILE_ID.to_string());
        assert_eq!(desired.version.version_number.as_deref(), Some("2.0.0"));
        assert_eq!(
            desired.version.published_at.as_deref(),
            Some("2026-03-10T12:00:00Z")
        );
        assert_eq!(desired.name, "Petal CF Pack");
        assert_eq!(desired.minecraft, "1.20.1");
        assert_eq!(
            desired.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.2.0".into(),
            })
        );
        assert_eq!(desired.recommended_ram_mb, Some(6144));
        assert_eq!(desired.pack.url, url);
        assert_eq!(desired.pack.sha1.as_deref(), Some(pack_sha1.as_str()));
        assert_eq!(desired.pack.sha512, None);
        assert_eq!(desired.pack.size, total as u64);
        assert_eq!(desired.remote_files, 3, "required=false 的 3001 已剔除");
        assert_eq!(desired.override_files, 3);
        assert_eq!(desired.source_format, None, "普通 CurseForge 格式的包");

        let paths: Vec<&str> = desired.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "config/example.toml",
                "mods/OverrideMe.jar",
                "mods/sodium.jar",
                "options.txt",
                "resourcepacks/faithful.zip",
            ]
        );

        let sodium = desired
            .files
            .iter()
            .find(|f| f.key == PathKey::of("mods/sodium.jar"))
            .unwrap();
        assert_eq!(sodium.origin, FileOrigin::Remote);
        assert_eq!(sodium.policy, FilePolicy::Managed);
        assert_eq!(sodium.pack, Checksum::sha1(&"ab".repeat(20)));
        assert_eq!(sodium.size, 1024);
        assert_eq!(
            sodium.fetch,
            FileFetch::CurseForge {
                project_id: 100,
                file_id: 1001,
                file_name: "sodium.jar".into(),
                sub: "mods",
                download_url: Some("https://edge.forgecdn.net/files/1/1/sodium.jar".into()),
            }
        );

        let overridden = desired
            .files
            .iter()
            .find(|f| f.key == PathKey::of("mods/overrideme.jar"))
            .unwrap();
        assert_eq!(
            overridden.origin,
            FileOrigin::Override,
            "覆盖文件压过同名远程文件"
        );
        assert_eq!(
            overridden.pack,
            Checksum::crc32(crc32fast::hash(override_jar))
        );
        assert_eq!(overridden.size, override_jar.len() as u64);

        let rp = desired
            .files
            .iter()
            .find(|f| f.key == PathKey::of("resourcepacks/faithful.zip"))
            .unwrap();
        assert_eq!(rp.policy, FilePolicy::Soft);
        assert_eq!(
            rp.fetch,
            FileFetch::CurseForge {
                project_id: 400,
                file_id: 4001,
                file_name: "faithful.zip".into(),
                sub: "resourcepacks",
                download_url: None,
            }
        );

        let options = desired
            .files
            .iter()
            .find(|f| f.key == PathKey::of("options.txt"))
            .unwrap();
        assert_eq!(options.rewrite, Some(Rewrite::Removed));

        // 确认未整包下载：所有对包路由的请求都带 Range 头。
        let pack_reqs: Vec<Request> = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|req| req.url.path() == PACK_ROUTE)
            .collect();
        assert!(!pack_reqs.is_empty());
        assert!(
            pack_reqs
                .iter()
                .all(|req| req.headers.contains_key("range"))
        );
    }

    /// 根目录带 mcbbs.packmeta 的包（同时带着 CurseForge 清单）按范围读取时同样认作 MCBBS 格式，期望状态
    /// 带上它，就地更新据此改写实例记录里包的格式。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pack_with_mcbbs_packmeta_is_desired_as_mcbbs() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([]));
        let pack = cf_pack_zip(&manifest, &[("mcbbs.packmeta", b"{}")]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(
            &server,
            pack,
            Some(url),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let desired = facade(&tmp, &server)
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap();

        assert_eq!(desired.source_format, Some(SourceFormat::Mcbbs));
        assert_eq!(desired.version.version_number.as_deref(), Some("2.0.0"));
    }

    /// 被引用文件归档时：Target 报 withdrawn 失败，Backfill 容忍并照常入账。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn archived_dependency_fails_for_target_but_succeeds_for_backfill() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([
            { "projectID": 100, "fileID": 1001, "required": true }
        ]));
        let pack = cf_pack_zip(&manifest, &[]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(
            &server,
            pack,
            Some(url),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;
        mount_batch(
            &server,
            vec![cf_file_json(
                1001,
                100,
                "archived-mod.jar",
                Some(&"11".repeat(20)),
                512,
                None,
                Some(file_status::ARCHIVED),
                Some(false),
            )],
            vec![cf_mod_json(100, "archived-mod", 6)],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);

        let err = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::PackFileUnavailable {
                    platform: "CurseForge",
                    project_id,
                    file_id,
                    state: "withdrawn",
                } if project_id == "100" && file_id == "1001"
            ),
            "{err:?}"
        );

        let backfilled = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Backfill)
            .await
            .unwrap();
        assert_eq!(backfilled.files.len(), 1);
        assert_eq!(backfilled.files[0].path.as_str(), "mods/archived-mod.jar");
    }

    /// 被引用文件检出恶意时，Target 与 Backfill 两种用途均失败并报 malware。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn malware_dependency_fails_for_both_target_and_backfill() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([
            { "projectID": 100, "fileID": 1001, "required": true }
        ]));
        let pack = cf_pack_zip(&manifest, &[]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(
            &server,
            pack,
            Some(url),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;
        mount_batch(
            &server,
            vec![cf_file_json(
                1001,
                100,
                "bad.jar",
                Some(&"22".repeat(20)),
                512,
                Some("https://edge.forgecdn.net/files/1/1/bad.jar"),
                Some(file_status::MALWARE_DETECTED),
                Some(true),
            )],
            vec![cf_mod_json(100, "bad", 6)],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        for purpose in [DesiredPurpose::Target, DesiredPurpose::Backfill] {
            let err = petalfall
                .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, purpose)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    CoreError::PackFileUnavailable {
                        platform: "CurseForge",
                        project_id,
                        file_id,
                        state: "malware",
                    } if project_id == "100" && file_id == "1001"
                ),
                "{purpose:?}: {err:?}"
            );
        }
    }

    /// 批量文件响应中缺少引用文件时，Target 与 Backfill 均报 missing。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_dependency_reports_missing_for_both_purposes() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([
            { "projectID": 100, "fileID": 1001, "required": true }
        ]));
        let pack = cf_pack_zip(&manifest, &[]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(
            &server,
            pack,
            Some(url),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;
        mount_batch(&server, vec![], vec![cf_mod_json(100, "gone", 6)]).await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        for purpose in [DesiredPurpose::Target, DesiredPurpose::Backfill] {
            let err = petalfall
                .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, purpose)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    CoreError::PackFileUnavailable {
                        platform: "CurseForge",
                        project_id,
                        file_id,
                        state: "missing",
                    } if project_id == "100" && file_id == "1001"
                ),
                "{purpose:?}: {err:?}"
            );
        }
    }

    /// 整合包本体自身状态异常：恶意对两种用途都拒收；归档/不可用对 Target 拒收。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pack_file_itself_enforces_state_by_purpose() {
        for (status, avail, target_state, backfill_ok) in [
            (
                Some(file_status::MALWARE_DETECTED),
                Some(true),
                "malware",
                false,
            ),
            (Some(file_status::ARCHIVED), Some(false), "withdrawn", true),
            (Some(file_status::APPROVED), None, "unusable", true),
        ] {
            let server = MockServer::start().await;
            let manifest = cf_manifest(json!([]));
            let pack = cf_pack_zip(&manifest, &[]);
            let url = format!("{}{PACK_ROUTE}", server.uri());
            mount_pack_file(&server, pack, Some(url), status, avail).await;

            let tmp = tempfile::tempdir().unwrap();
            let petalfall = facade(&tmp, &server);

            let err = petalfall
                .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    CoreError::PackFileUnavailable { state, .. } if *state == target_state
                ),
                "status={status:?} avail={avail:?}: {err:?}"
            );

            let bf = petalfall
                .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Backfill)
                .await;
            if backfill_ok {
                assert!(bf.is_ok(), "status={status:?} avail={avail:?}: {bf:?}");
            } else {
                assert!(
                    matches!(
                        bf,
                        Err(CoreError::PackFileUnavailable {
                            state: "malware",
                            ..
                        })
                    ),
                    "status={status:?} avail={avail:?}: {bf:?}"
                );
            }
        }
    }

    /// 整合包本体受限时：未认领报 FileDistributionBlocked，已认领到暂存位时本地读包继续解析。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restricted_pack_uses_claimed_copy_or_reports_distribution_blocked() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([]));
        let pack = cf_pack_zip(&manifest, &[("overrides/config/a.toml", b"x = 1")]);
        mount_pack_file(
            &server,
            pack.clone(),
            None,
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}/download-url"
            )))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{PACK_PROJECT}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_mod_json(PACK_PROJECT, "petal-pack", 4471)
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);

        let err = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::FileDistributionBlocked { files }
                    if files.len() == 1 && files[0].file_id == PACK_FILE_ID
            ),
            "{err:?}"
        );

        // 将包放入认领暂存位后重试，应直接本地读取并返回期望状态。
        let slot = petalfall
            .blocked_claims_dir()
            .join(format!("curseforge-{PACK_FILE_ID}"))
            .join("petal-pack-2.0.zip");
        std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
        std::fs::write(&slot, &pack).unwrap();

        let (desired, source) = petalfall
            .curseforge_pack_desired_with_source(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap();
        assert!(matches!(source, DesiredPackSource::Local(p) if p == slot));
        assert_eq!(desired.pack.url, "");
        assert_eq!(desired.files.len(), 1);
        assert_eq!(desired.files[0].path.as_str(), "config/a.toml");
    }

    /// 期望状态的游戏版本或加载器与原账本不同时，交给对齐引擎按换线处理。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn line_mismatch_hands_off_to_loader_line_change() {
        let server = MockServer::start().await;
        let manifest = json!({
            "minecraft": {
                "version": "1.21.1",
                "modLoaders": [{ "id": "neoforge-21.1.72", "primary": true }]
            },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "Petal CF Pack",
            "version": "3.0.0",
            "files": [],
            "overrides": "overrides"
        });
        let pack = cf_pack_zip(&manifest, &[]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(
            &server,
            pack,
            Some(url),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        let desired = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap();

        let old_pack = PackRecord {
            platform: Some(Platform::CurseForge),
            project_id: Some(PACK_PROJECT.to_string()),
            version: None,
            sha512: None,
            size: None,
            hash_source: Lenient::Known(HashSource::Computed),
            minecraft: "1.20.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.2.0".into(),
            }),
            extra: Default::default(),
        };
        assert_eq!(
            crate::pack_sync::loader::line_change(&old_pack, &desired),
            LineChange::Line {
                from: PackLine {
                    minecraft: "1.20.1".into(),
                    loader: Some(PackLoaderKind::Forge),
                },
                to: PackLine {
                    minecraft: "1.21.1".into(),
                    loader: Some(PackLoaderKind::NeoForge),
                },
                loader_from: Some("47.2.0".into()),
                loader_to: Some("21.1.72".into()),
            }
        );
    }

    /// 整合包版本 404 报 VersionUnavailable，所属工程不匹配报 VersionNotInProject；
    /// 依赖状态为 Unusable 时 Target 失败、Backfill 放行。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pack_lookup_errors_and_unusable_dependency_behavior() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{PACK_PROJECT}/files/4040")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{PACK_PROJECT}/files/9999")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file_json(
                    9999,
                    PACK_PROJECT + 1,
                    "other.zip",
                    Some(&"aa".repeat(20)),
                    10,
                    Some("https://edge.forgecdn.net/files/9/999/other.zip"),
                    Some(file_status::APPROVED),
                    Some(true),
                )
            })))
            .mount(&server)
            .await;

        let manifest = cf_manifest(json!([
            { "projectID": 100, "fileID": 1001, "required": true }
        ]));
        let pack = cf_pack_zip(&manifest, &[]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(&server, pack, None, Some(file_status::APPROVED), Some(true)).await;
        // 通过 download-url 端点补到包本体地址。
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}/download-url"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": url })))
            .mount(&server)
            .await;
        mount_batch(
            &server,
            vec![cf_file_json(
                1001,
                100,
                "review.jar",
                Some(&"33".repeat(20)),
                256,
                None,
                Some(3), // 审核中：Unusable
                Some(false),
            )],
            vec![cf_mod_json(100, "review", 6)],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);

        let err_404 = petalfall
            .curseforge_pack_desired(PACK_PROJECT, 4040, DesiredPurpose::Target)
            .await
            .unwrap_err();
        assert!(matches!(
            err_404,
            CoreError::PackSync(SyncError::VersionUnavailable { ref version_id }) if version_id == "4040"
        ));

        let err_mismatch = petalfall
            .curseforge_pack_desired(PACK_PROJECT, 9999, DesiredPurpose::Target)
            .await
            .unwrap_err();
        assert!(matches!(
            err_mismatch,
            CoreError::PackSync(SyncError::VersionNotInProject { ref version_id, .. }) if version_id == "9999"
        ));

        let err_unusable = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap_err();
        assert!(matches!(
            err_unusable,
            CoreError::PackFileUnavailable {
                platform: "CurseForge",
                state: "unusable",
                ..
            }
        ));

        let backfill = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Backfill)
            .await
            .unwrap();
        assert_eq!(backfill.pack.url, url);
        assert!(backfill.pack.send_cdn_credential);
        assert_eq!(backfill.files.len(), 1);
        assert_eq!(backfill.files[0].path.as_str(), "mods/review.jar");
    }

    /// 清单引用文件的真实 `modId` 与声明的 `projectID` 不一致时，Target 与 Backfill 均拒收。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rejects_referenced_file_belonging_to_different_project() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([
            { "projectID": 100, "fileID": 1001, "required": true }
        ]));
        let pack = cf_pack_zip(&manifest, &[]);
        let url = format!("{}{PACK_ROUTE}", server.uri());
        mount_pack_file(
            &server,
            pack,
            Some(url),
            Some(file_status::APPROVED),
            Some(true),
        )
        .await;
        mount_batch(
            &server,
            vec![cf_file_json(
                1001,
                999,
                "spoofed.jar",
                Some(&"44".repeat(20)),
                256,
                Some("https://edge.forgecdn.net/files/1/1/spoofed.jar"),
                Some(file_status::RELEASED),
                Some(true),
            )],
            vec![cf_mod_json(100, "trusted", 6)],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        for purpose in [DesiredPurpose::Target, DesiredPurpose::Backfill] {
            let err = petalfall
                .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, purpose)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    CoreError::PackSync(SyncError::VersionNotInProject {
                        ref version_id,
                        ref project_id
                    }) if version_id == "1001" && project_id == "100"
                ),
                "用途 {purpose:?} 应拒收伪造 projectID：{err:?}"
            );
        }
    }

    /// 批量归属查询同样复核期望侧文件的 `modId == project_id`，防止伪造工程号绕过来源信号。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_attribute_rejects_desired_file_from_different_project() {
        let server = MockServer::start().await;
        mount_batch(
            &server,
            vec![cf_file_json(
                2001,
                888,
                "evil.jar",
                Some(&"55".repeat(20)),
                128,
                None,
                Some(file_status::RELEASED),
                Some(true),
            )],
            vec![cf_mod_json(100, "popular", 6)],
        )
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        let targets = CurseForgeAttributionTargets {
            desired: vec![(PathKey::of("mods/evil.jar"), 100, 2001)],
            ledger: Vec::new(),
        };
        let err = petalfall.curseforge_attribute(&targets).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::VersionNotInProject {
                ref version_id,
                ref project_id
            }) if version_id == "2001" && project_id == "100"
        ));
    }

    /// 受限整合包本体走推导 CDN 地址时 `send_cdn_credential` 必须为假，避免下载时附带 `x-api-key`。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn derived_cdn_pack_url_disables_cdn_credential() {
        let server = MockServer::start().await;
        let manifest = cf_manifest(json!([]));
        let pack = cf_pack_zip(&manifest, &[]);
        let derived_path = "/files/5001/0/pack.zip";
        let pack_sha1 = sha1_hex(&pack);
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": cf_file_json(
                    PACK_FILE_ID,
                    PACK_PROJECT,
                    "pack.zip",
                    Some(&pack_sha1),
                    pack.len() as u64,
                    None,
                    Some(file_status::APPROVED),
                    Some(true),
                )
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}/download-url"
            )))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let bytes = Arc::new(pack);
        let head_bytes = Arc::clone(&bytes);
        Mock::given(method("HEAD"))
            .and(path(derived_path))
            .respond_with(move |_req: &wiremock::Request| {
                ResponseTemplate::new(200)
                    .insert_header("content-length", head_bytes.len().to_string())
                    .insert_header("accept-ranges", "bytes")
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(derived_path))
            .respond_with(RangeServer { body: bytes })
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let cfg = crate::PetalfallConfig {
            download_restricted_curseforge_files: true,
            ..crate::PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(cfg, tmp.path().join("data"), tmp.path().join("game"))
            .with_curseforge_base(server.uri())
            .with_curseforge_cdn_base(server.uri())
            .with_curseforge_key("cf-test-key");

        let desired = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap();
        assert_eq!(desired.pack.url, format!("{}{derived_path}", server.uri()));
        assert!(
            !desired.pack.send_cdn_credential,
            "推导 CDN 地址不得允许挂载 CurseForge 下载凭据"
        );
    }

    /// 受限整合包本体缺 SHA-1 时返回的 `BlockedFile.fingerprint` 必须置 0，防止前端按 32 位指纹认领后重试死循环。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocked_pack_archive_zeroes_fingerprint_to_prevent_fingerprint_only_claim() {
        let server = MockServer::start().await;
        let mut file_json = cf_file_json(
            PACK_FILE_ID,
            PACK_PROJECT,
            "restricted.zip",
            None,
            1024,
            None,
            Some(file_status::APPROVED),
            Some(true),
        );
        file_json["fileFingerprint"] = json!(987_654_321u64);
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": file_json })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/mods/{PACK_PROJECT}/files/{PACK_FILE_ID}/download-url"
            )))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{PACK_PROJECT}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "data": cf_mod_json(PACK_PROJECT, "restricted-pack", 4471) }),
            ))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        let err = petalfall
            .curseforge_pack_desired(PACK_PROJECT, PACK_FILE_ID, DesiredPurpose::Target)
            .await
            .unwrap_err();
        match err {
            CoreError::FileDistributionBlocked { files } => {
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].file_id, PACK_FILE_ID);
                assert_eq!(files[0].sha1, None);
                assert_eq!(
                    files[0].fingerprint, 0,
                    "受限包本体清单项必须清零 32 位指纹"
                );
            }
            other => panic!("期望 FileDistributionBlocked，实际：{other:?}"),
        }
    }
}
