//! 从本地文件导入的整合包，按文件内容认出它是平台上的哪个版本。
//!
//! 导入时问一次。那一次没问成的（断网、平台出错），以及这项功能之前从 `.mrpack` 导入、账本里记着包 sha512 的实例，
//! 打开整合包卡时再问。认出来之后，`modpack.json` 与归属账本里的来源写得与从平台装来的一样，更新检查与就地更新照常可用。
//!
//! 问哪个平台看清单的格式：`.mrpack` 按 SHA-512 问 Modrinth，CurseForge 的包按指纹问 CurseForge。指纹只有 32 位，
//! 命中后再比平台给的 SHA-1，没给时比大小。导入之后没有包文件可算指纹，所以 CurseForge 的包只在导入时认。

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use petalfall_base::retry::RetryPolicy;
use petalfall_modpack::{PackFormat, SourceFormat};
use petalfall_modplatform::{HashAlgorithm, Platform, hash_mod_file};

use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack::{
    InstanceModpack, ModpackSource, read_instance_modpack, write_instance_modpack,
};
use crate::pack_sync::model::VersionRef;
use crate::pack_sync::store::{SyncState, load_state, save_state};

/// 等平台答复的时限。认不出来源只是少了更新提示，不值得让导入一直等。
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// 只问一次、不退避重试：断网时默认的几轮退避要把导入多拖好几秒，`.mrpack` 没问成的打开整合包卡时还会再问。
fn lookup_retry() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 1,
        ..RetryPolicy::default()
    }
}

/// 平台上的一个整合包版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformPack {
    pub platform: Platform,
    pub project_id: String,
    pub version_id: String,
}

/// 整合包从哪来，写进 `modpack.json` 与归属账本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackOrigin {
    /// 从平台装来的，或者本地文件认出来的。
    Platform(PlatformPack),
    /// 认不出来源的本地文件。`unmatched`：平台答复过没有这个文件，以后不再问；没问成的为假。
    File { unmatched: bool },
}

impl PackOrigin {
    pub fn platform(&self) -> Option<&PlatformPack> {
        match self {
            Self::Platform(pack) => Some(pack),
            Self::File { .. } => None,
        }
    }
}

/// 平台对一个包文件的答复。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Found(PlatformPack),
    NotFound,
    /// 没问成：断网、平台出错或超时，原因已记日志。
    Unanswered,
}

/// 补认时问平台的结果。问的时候不占实例，写下之前由调用方占住。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginLookup {
    /// 不用问：来源已知，平台答复过没有，或者手里没有能问的东西（不是 `.mrpack`，没有账本，账本没记包的 sha512）。
    NotNeeded,
    /// 没问成，什么都不写，下次再问。
    Unreachable,
    /// 平台答复了，交给 [`Petalfall::record_modpack_origin`] 写下。
    Answered(OriginAnswer),
}

/// 要写下的答复，连同问的是哪个包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginAnswer {
    sha512: String,
    found: Option<PlatformPack>,
}

impl Petalfall {
    /// 导入时定下整合包的来源：从平台装来的照 `source`，本地文件向平台问一次。没问成不算错误，只有文件读不了时报错。
    /// HMCL 与 MultiMC 的包不是哪个平台收的格式，不问，照认不出来源的本地文件记。
    pub(crate) async fn pack_origin(
        &self,
        source: &ModpackSource,
        format: PackFormat,
        source_format: Option<SourceFormat>,
    ) -> Result<PackOrigin> {
        let path = match source {
            ModpackSource::Platform {
                platform,
                project_id,
                version_id,
            } => {
                return Ok(PackOrigin::Platform(PlatformPack {
                    platform: *platform,
                    project_id: project_id.clone(),
                    version_id: version_id.clone(),
                }));
            }
            ModpackSource::File { path } => path,
        };
        if matches!(
            source_format,
            Some(SourceFormat::Hmcl | SourceFormat::MultiMc)
        ) {
            return Ok(PackOrigin::File { unmatched: false });
        }
        let answer = match format {
            PackFormat::Modrinth => {
                let sha512 = petalfall_base::fs::sha512_hex(path).await?;
                self.ask_modrinth(&sha512).await
            }
            PackFormat::CurseForge => self.ask_curseforge(path).await?,
        };
        Ok(match answer {
            Answer::Found(pack) => {
                tracing::info!(path = %path.display(), ?pack, "本地整合包已认出平台来源");
                PackOrigin::Platform(pack)
            }
            Answer::NotFound => PackOrigin::File { unmatched: true },
            Answer::Unanswered => PackOrigin::File { unmatched: false },
        })
    }

    /// 已经导入的实例 `id` 要不要补认来源，要的话问一次平台。只读实例，不写。
    pub async fn look_up_modpack_origin(&self, id: &str) -> Result<OriginLookup> {
        let dir = self.existing_instance_dir(id).await?;
        let Some(unidentified) = read_unidentified(&dir).await? else {
            return Ok(OriginLookup::NotNeeded);
        };
        let sha512 = unidentified.sha512;
        Ok(match self.ask_modrinth(&sha512).await {
            Answer::Found(pack) => OriginLookup::Answered(OriginAnswer {
                sha512,
                found: Some(pack),
            }),
            Answer::NotFound => OriginLookup::Answered(OriginAnswer {
                sha512,
                found: None,
            }),
            Answer::Unanswered => OriginLookup::Unreachable,
        })
    }

    /// 写下 [`Petalfall::look_up_modpack_origin`] 的答复，返回这次有没有写下平台来源。认出来的改写账本与
    /// `modpack.json`，平台上没有的只在账本里记一笔。调用方先占住实例。
    ///
    /// 问平台期间没占实例，写之前重读一遍：名下已经换成别的包、或来源已经有了时什么都不写，返回假。
    pub async fn record_modpack_origin(&self, id: &str, answer: &OriginAnswer) -> Result<bool> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(id).await?;
        let Some(Unidentified {
            mut modpack,
            mut state,
            sha512,
        }) = read_unidentified(&dir).await?
        else {
            return Ok(false);
        };
        if sha512 != answer.sha512 {
            return Ok(false);
        }
        let Some(pack) = &answer.found else {
            state.pack.mark_unmatched();
            save_state(&dir, &state).await?;
            return Ok(false);
        };
        state.pack.platform = Some(pack.platform);
        state.pack.project_id = Some(pack.project_id.clone());
        state.pack.version = Some(VersionRef {
            version_id: pack.version_id.clone(),
            version_number: modpack.version.clone(),
            name: None,
            published_at: None,
        });
        for file in &mut state.files {
            file.from_version = Some(pack.version_id.clone());
        }
        modpack.platform = Some(pack.platform);
        modpack.project_id = Some(pack.project_id.clone());
        modpack.version_id = Some(pack.version_id.clone());
        // 有没有来源只认 modpack.json，所以它最后写：中途断掉时实例仍算本地文件，下次打开整合包卡从头再认。
        save_state(&dir, &state).await?;
        write_instance_modpack(&dir, &modpack).await?;
        tracing::info!(id, ?pack, "已补认整合包的平台来源");
        Ok(true)
    }

    /// 版本的附带文件（服务端包、签名）不算：检查更新时拿主文件的 sha512 与账本比，绑到别的文件上会一直报「发布后被改过」。
    async fn ask_modrinth(&self, sha512: &str) -> Answer {
        let client = self.modrinth_client().with_retry(lookup_retry());
        let hashes = [sha512.to_owned()];
        let request = client.versions_by_hashes_with(&hashes, HashAlgorithm::Sha512);
        let Some(versions) = answered(request).await else {
            return Answer::Unanswered;
        };
        let pack = versions.get(sha512).filter(|version| {
            !version.project_id.is_empty()
                && version
                    .primary_file()
                    .and_then(|file| file.hashes.sha512.as_deref())
                    .is_some_and(|seen| seen.eq_ignore_ascii_case(sha512))
        });
        match pack {
            Some(version) => Answer::Found(PlatformPack {
                platform: Platform::Modrinth,
                project_id: version.project_id.clone(),
                version_id: version.id.clone(),
            }),
            None => Answer::NotFound,
        }
    }

    async fn ask_curseforge(&self, path: &Path) -> Result<Answer> {
        let client = match self.curseforge_client() {
            Ok(client) => client.with_retry(lookup_retry()),
            // 清单里没有远程文件的包不用 key 也能导入，不能因为认来源让它失败。
            Err(err) => {
                tracing::warn!(error = %err, "用不了 CurseForge 接口，不认整合包的来源");
                return Ok(Answer::Unanswered);
            }
        };
        let hashes = hash_mod_file(path).await.map_err(|err| match err {
            petalfall_modplatform::Error::Base(base) => CoreError::Base(base),
            other => CoreError::ModPlatform(other),
        })?;
        let size = tokio::fs::metadata(path)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: path.to_owned(),
                source,
            })?
            .len();
        let fingerprints = [hashes.curseforge_fingerprint];
        let Some(matches) = answered(client.fingerprint_matches(&fingerprints)).await else {
            return Ok(Answer::Unanswered);
        };
        let file = matches
            .into_iter()
            .map(|found| found.file)
            .find(|file| match file.sha1() {
                Some(sha1) => sha1.eq_ignore_ascii_case(&hashes.sha1),
                None => file.file_length == Some(size),
            });
        Ok(match file {
            Some(file) => Answer::Found(PlatformPack {
                platform: Platform::CurseForge,
                project_id: file.mod_id.to_string(),
                version_id: file.id.to_string(),
            }),
            None => Answer::NotFound,
        })
    }
}

async fn answered<T>(request: impl Future<Output = petalfall_modplatform::Result<T>>) -> Option<T> {
    match tokio::time::timeout(LOOKUP_TIMEOUT, request).await {
        Ok(Ok(answer)) => Some(answer),
        Ok(Err(err)) => {
            tracing::warn!(error = %petalfall_base::error_with_causes(&err), "没能向平台查整合包的来源");
            None
        }
        Err(_) => {
            tracing::warn!("向平台查整合包的来源超时");
            None
        }
    }
}

/// 还能补认来源的实例：从 `.mrpack` 导入（借 Modrinth 形状的 HMCL、MultiMC 包不算）、没有平台来源、账本记着包的
/// sha512，平台也没答复过没有。
struct Unidentified {
    modpack: InstanceModpack,
    state: SyncState,
    sha512: String,
}

async fn read_unidentified(dir: &Path) -> Result<Option<Unidentified>> {
    let Some(modpack) = read_instance_modpack(dir).await? else {
        return Ok(None);
    };
    if modpack.platform.is_some()
        || modpack.format != PackFormat::Modrinth
        || modpack.source_format.is_some()
    {
        return Ok(None);
    }
    let Some(state) = load_state(dir).await? else {
        return Ok(None);
    };
    if state.pack.is_unmatched() {
        return Ok(None);
    }
    let Some(sha512) = state.pack.sha512.clone() else {
        return Ok(None);
    };
    Ok(Some(Unidentified {
        modpack,
        state,
        sha512,
    }))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::modpack::tests::{mount_vanilla, petalfall};
    use crate::modpack::{ImportSelection, ModpackInstallOutcome};

    const INSTANCE: &str = "樱花包";

    fn write_zip(dest: &Path, manifest_name: &str, manifest: &serde_json::Value) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(manifest_name, options).unwrap();
        writer
            .write_all(&serde_json::to_vec(manifest).unwrap())
            .unwrap();
        writer
            .start_file("overrides/config/a.txt", options)
            .unwrap();
        writer.write_all(b"config-a").unwrap();
        writer.finish().unwrap();
    }

    fn write_mrpack(dest: &Path) {
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "樱花",
            "files": [], "dependencies": { "minecraft": "test" }
        });
        write_zip(dest, "modrinth.index.json", &index);
    }

    /// Modrinth 按 SHA-512 反查到的版本：`sha512` 是这个版本主文件的哈希。
    fn version_files_body(sha512: &str) -> serde_json::Value {
        serde_json::json!({
            sha512: {
                "id": "VerMR001", "project_id": "PackMR01", "name": "樱花 1.0.0",
                "version_number": "1.0.0", "version_type": "release",
                "date_published": "2026-12-01T00:00:00Z",
                "files": [{
                    "hashes": { "sha512": sha512, "sha1": "0".repeat(40) },
                    "url": "https://cdn.modrinth.com/data/PackMR01/versions/VerMR001/sakura.mrpack",
                    "filename": "sakura.mrpack", "primary": true, "size": 1
                }]
            }
        })
    }

    async fn import(petalfall: &Petalfall, pack: &Path) -> ModpackInstallOutcome {
        petalfall
            .install_modpack(
                &ModpackSource::File {
                    path: pack.to_path_buf(),
                },
                Some(INSTANCE),
                &ImportSelection::default(),
                "task-import",
                None,
            )
            .await
            .unwrap()
    }

    /// 平台认得的 `.mrpack`：问的是包文件的 SHA-512，导入后整合包信息与账本都记着工程与版本，账里的文件也记着来自这一版。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_local_mrpack_modrinth_knows_is_imported_bound_to_its_version() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("下载的包.mrpack");
        write_mrpack(&pack);
        let sha512 = petalfall_base::fs::sha512_hex(&pack).await.unwrap();
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .and(body_partial_json(
                serde_json::json!({ "hashes": [sha512], "algorithm": "sha512" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(version_files_body(&sha512)))
            .expect(1)
            .mount(&server)
            .await;
        let petalfall = petalfall(tmp.path(), &server);

        let outcome = import(&petalfall, &pack).await;

        assert_eq!(outcome.modpack.platform, Some(Platform::Modrinth));
        assert_eq!(outcome.modpack.project_id.as_deref(), Some("PackMR01"));
        assert_eq!(outcome.modpack.version_id.as_deref(), Some("VerMR001"));
        assert_eq!(
            read_instance_modpack(&outcome.version_dir).await.unwrap(),
            Some(outcome.modpack.clone())
        );
        let state = load_state(&outcome.version_dir).await.unwrap().unwrap();
        assert_eq!(state.pack.platform, Some(Platform::Modrinth));
        assert_eq!(state.pack.project_id.as_deref(), Some("PackMR01"));
        let version = state.pack.version.unwrap();
        assert_eq!(version.version_id, "VerMR001");
        assert_eq!(version.version_number.as_deref(), Some("1.0.0"));
        assert_eq!(state.pack.sha512.as_deref(), Some(sha512.as_str()));
        assert!(!state.files.is_empty());
        assert!(
            state
                .files
                .iter()
                .all(|file| file.from_version.as_deref() == Some("VerMR001"))
        );
    }

    /// 平台答复没有这个文件：照本地文件导入，账本记下答过没有，打开整合包卡时不再问（平台只被问过导入那一次）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_local_mrpack_modrinth_does_not_know_is_not_asked_again() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("自己打的包.mrpack");
        write_mrpack(&pack);
        let petalfall = petalfall(tmp.path(), &server);

        let outcome = import(&petalfall, &pack).await;

        assert_eq!(outcome.modpack.platform, None);
        assert_eq!(outcome.modpack.project_id, None);
        assert_eq!(outcome.modpack.version_id, None);
        let state = load_state(&outcome.version_dir).await.unwrap().unwrap();
        assert!(state.pack.is_unmatched());
        assert_eq!(
            petalfall.look_up_modpack_origin(INSTANCE).await.unwrap(),
            OriginLookup::NotNeeded
        );
    }

    /// 导入时平台出错：导入照常完成、不记「没有」；打开整合包卡时再问，认出来后整合包信息与账本改写成与平台装来的一样，
    /// 之后不再问。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_import_that_could_not_ask_is_identified_when_the_card_opens() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("下载的包.mrpack");
        write_mrpack(&pack);
        let sha512 = petalfall_base::fs::sha512_hex(&pack).await.unwrap();
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(version_files_body(&sha512)))
            .expect(1)
            .mount(&server)
            .await;
        let petalfall = petalfall(tmp.path(), &server);

        let outcome = import(&petalfall, &pack).await;
        assert_eq!(outcome.modpack.platform, None);
        let before = load_state(&outcome.version_dir).await.unwrap().unwrap();
        assert!(!before.pack.is_unmatched());

        let OriginLookup::Answered(answer) =
            petalfall.look_up_modpack_origin(INSTANCE).await.unwrap()
        else {
            panic!("账本记着包的 sha512、平台也没答过没有，应当去问");
        };
        assert!(
            petalfall
                .record_modpack_origin(INSTANCE, &answer)
                .await
                .unwrap()
        );

        let modpack = read_instance_modpack(&outcome.version_dir)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(modpack.platform, Some(Platform::Modrinth));
        assert_eq!(modpack.project_id.as_deref(), Some("PackMR01"));
        assert_eq!(modpack.version_id.as_deref(), Some("VerMR001"));
        assert_eq!(modpack.name, outcome.modpack.name);
        let state = load_state(&outcome.version_dir).await.unwrap().unwrap();
        assert_eq!(state.pack.platform, Some(Platform::Modrinth));
        assert_eq!(state.pack.project_id.as_deref(), Some("PackMR01"));
        let version = state.pack.version.clone().unwrap();
        assert_eq!(version.version_id, "VerMR001");
        assert_eq!(version.version_number.as_deref(), Some("1.0.0"));
        assert_eq!(state.files.len(), before.files.len());
        assert!(
            state
                .files
                .iter()
                .all(|file| file.from_version.as_deref() == Some("VerMR001"))
        );
        assert_eq!(
            petalfall.look_up_modpack_origin(INSTANCE).await.unwrap(),
            OriginLookup::NotNeeded
        );
    }

    /// HMCL 旧格式的包不是哪个平台收的格式：导入时不问 Modrinth，整合包信息照实记下它的格式，打开整合包卡时也不问。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_local_hmcl_pack_is_recorded_as_hmcl_and_never_looked_up() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("旧整合包.zip");
        write_zip(
            &pack,
            "modpack.json",
            &serde_json::json!({ "name": "樱花", "gameVersion": "test" }),
        );
        let petalfall = petalfall(tmp.path(), &server);

        let outcome = import(&petalfall, &pack).await;

        assert_eq!(outcome.modpack.format, PackFormat::Modrinth);
        assert_eq!(outcome.modpack.source_format, Some(SourceFormat::Hmcl));
        assert_eq!(outcome.modpack.platform, None);
        assert_eq!(
            read_instance_modpack(&outcome.version_dir).await.unwrap(),
            Some(outcome.modpack.clone())
        );
        let state = load_state(&outcome.version_dir).await.unwrap().unwrap();
        assert!(state.pack.sha512.is_some());
        assert_eq!(
            petalfall.look_up_modpack_origin(INSTANCE).await.unwrap(),
            OriginLookup::NotNeeded
        );
    }

    /// CurseForge 的包按指纹问 CurseForge，平台给的 SHA-1 对得上才算：记下工程号与文件号。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_local_curseforge_zip_is_identified_by_its_fingerprint() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("下载的包.zip");
        let manifest = serde_json::json!({
            "minecraft": { "version": "test", "modLoaders": [] },
            "manifestType": "minecraftModpack", "manifestVersion": 1,
            "name": "樱花", "version": "1.0", "files": [], "overrides": "overrides"
        });
        write_zip(&pack, "manifest.json", &manifest);
        let hashes = hash_mod_file(&pack).await.unwrap();
        Mock::given(method("POST"))
            .and(path("/v1/fingerprints"))
            .and(body_partial_json(serde_json::json!({
                "fingerprints": [hashes.curseforge_fingerprint]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "isCacheBuilt": true,
                    "exactMatches": [{
                        "id": 123456,
                        "file": {
                            "id": 7654321, "modId": 123456,
                            "displayName": "樱花 1.0", "fileName": "sakura-1.0.zip",
                            "hashes": [{ "value": hashes.sha1, "algo": 1 }],
                            "fileFingerprint": hashes.curseforge_fingerprint
                        }
                    }],
                    "exactFingerprints": [hashes.curseforge_fingerprint]
                }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let petalfall = petalfall(tmp.path(), &server).with_curseforge_key("pack-key");

        let outcome = import(&petalfall, &pack).await;

        assert_eq!(outcome.modpack.format, PackFormat::CurseForge);
        assert_eq!(outcome.modpack.platform, Some(Platform::CurseForge));
        assert_eq!(outcome.modpack.project_id.as_deref(), Some("123456"));
        assert_eq!(outcome.modpack.version_id.as_deref(), Some("7654321"));
        let state = load_state(&outcome.version_dir).await.unwrap().unwrap();
        assert_eq!(state.pack.project_id.as_deref(), Some("123456"));
        assert_eq!(
            state.pack.version.map(|version| version.version_id),
            Some("7654321".to_owned())
        );
    }
}
