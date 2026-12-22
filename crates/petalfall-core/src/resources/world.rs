//! 从平台安装地图：把地图的压缩包下载到缓存目录下的临时目录，里面的存档经 [`Petalfall::import_worlds`] 放进实例的
//! `saves`，与玩家自己选压缩包导入是同一套查找、路径校验与重名规则。

use std::path::{Path, PathBuf};

use petalfall_modplatform::{Platform, ResourceType};

use super::{FileSource, ResourceInstallOutcome, ResourceTarget};
use crate::InstanceError;
use crate::blocked::PACK_CACHE_DIR;
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;

impl Petalfall {
    /// 安装一张地图，压缩包里的存档全部导入。调用方已核对过游戏目录的数据格式记号。
    ///
    /// 出参的 `file_name` 与 `path` 是导入后的存档文件夹；有几个存档时文件夹名用顿号连起来，`path` 是存档目录。
    ///
    /// 不会换掉已有的存档：再装一次同一张地图是另一份新存档，玩过的那份照旧留着。
    pub(super) async fn install_world(
        &self,
        target: ResourceTarget<'_>,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ResourceInstallOutcome> {
        if target.world.is_some() {
            return Err(CoreError::InvalidResourceTarget(
                "只有数据包需要指定存档".to_owned(),
            ));
        }
        let saves = self.saves_dir(target.version_id).await?;
        emit(
            events,
            CoreEvent::stage(format!(
                "准备从 {} 安装到 {}",
                platform.display_name(),
                target.version_id
            )),
        );
        // 建在整合包缓存目录下：进程中途被杀留下的，由清下载缓存残留的那一道清掉。名字带随机后缀，同一张地图同时
        // 装进两个实例时各用各的。
        let scratch = self
            .cache_root()
            .join(PACK_CACHE_DIR)
            .join(format!("world-{:08x}", fastrand::u32(..)));
        let imported = self
            .import_from_platform(
                target.version_id,
                platform,
                project_id,
                file_version_id,
                &scratch,
                events,
            )
            .await;
        if let Err(err) = tokio::fs::remove_dir_all(&scratch).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %scratch.display(), error = %err, "下载地图用的临时目录未能删除");
        }
        let folders = imported?;
        let path = match folders.as_slice() {
            [only] => saves.join(only),
            _ => saves,
        };
        let file_name = folders.join("、");
        emit(
            events,
            CoreEvent::stage(format!("存档 {file_name} 已导入到 {}", target.version_id)),
        );
        Ok(ResourceInstallOutcome {
            file_name,
            path,
            platform,
            resource_type: ResourceType::World,
            world: None,
            replaced: Vec::new(),
            active: None,
        })
    }

    /// 把压缩包取到 `scratch` 下，导入里面的全部存档，返回实际用的文件夹名。认领过的手动下载副本直接从暂存位读。
    async fn import_from_platform(
        &self,
        id: &str,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        scratch: &Path,
        events: Option<&EventSink>,
    ) -> Result<Vec<String>> {
        // 受限文件的落点只写文件名：压缩包本身不进实例目录。
        let source = self.file_source(platform, project_id, file_version_id, scratch, "");
        // 向平台取文件信息不看令牌，线路不通时要等到超时，取消不能跟着等。
        let source = match self.cancel_token() {
            Some(token) => token
                .run_until_cancelled(source)
                .await
                .ok_or(petalfall_download::Error::Cancelled)??,
            None => source.await?,
        };
        let archive = match source {
            FileSource::Claimed { staged, .. } => staged,
            FileSource::Download { ref file_name, .. } => {
                // 名字照平台给的留着：存档就在压缩包根上时，文件夹名取自它。
                let archive = scratch.join(file_name);
                self.fetch(source, archive.clone(), events).await?;
                archive
            }
        };
        let imported = async {
            let worlds: Vec<String> = self
                .find_importable_worlds(&archive)
                .await?
                .into_iter()
                .map(|world| world.path)
                .collect();
            self.import_worlds(id, &archive, &worlds, events).await
        };
        imported.await.map_err(name_only)
    }
}

/// 压缩包用不了时只说它的文件名：它在随后就删掉的临时目录里，完整路径对玩家没有用。
fn name_only(err: CoreError) -> CoreError {
    match err {
        CoreError::Instance(InstanceError::WorldUnusable { path, problem }) => {
            let path = path.file_name().map(PathBuf::from).unwrap_or(path);
            InstanceError::WorldUnusable { path, problem }.into()
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
    use crate::mods::Unlink;
    use crate::resources::Replacing;
    use crate::worlds::tests::{level_dat, zip_with};
    use petalfall_instance::WorldProblem;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// CurseForge 上工程 77 的一个文件，内容是装着 `entries` 的压缩包。
    async fn mount_map(
        server: &MockServer,
        file_id: u32,
        file_name: &str,
        entries: &[(&str, &[u8])],
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("map.zip");
        zip_with(&zip, entries);
        let bytes = std::fs::read(&zip).unwrap();
        let sha1 = petalfall_base::fs::sha1_hex(&zip).await.unwrap();
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/77/files/{file_id}")))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                    "id": file_id, "modId": 77, "displayName": "Map", "fileName": file_name,
                    "hashes": [{"value": sha1, "algo": 1}],
                    "downloadUrl": format!("{}/dl/{file_id}", server.uri()),
                    "fileLength": bytes.len(), "fileFingerprint": 1
                }})),
            )
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/dl/{file_id}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(server)
            .await;
    }

    async fn install(
        petalfall: &Petalfall,
        file_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ResourceInstallOutcome> {
        petalfall
            .install_resource(
                ResourceTarget {
                    version_id: "1.21.1",
                    resource_type: ResourceType::World,
                    world: None,
                },
                Platform::CurseForge,
                "77",
                file_id,
                Replacing {
                    disposer: Unlink,
                    ensure_game_closed: || async { Ok::<(), CoreError>(()) },
                },
                events,
            )
            .await
    }

    /// 目录下的一层，按名字排序；目录不存在时为空。
    fn listed(dir: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn setup(root: &Path, server: &MockServer) -> (Petalfall, PathBuf) {
        let petalfall = petalfall_at(root)
            .with_curseforge_base(server.uri())
            .with_curseforge_key("k");
        write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));
        let saves = petalfall.game_dir().join("saves");
        (petalfall, saves)
    }

    /// 从平台取文件信息、下载、解出到放进 saves 走一遍：重名加序号，原来的存档不动，下载用的临时目录删掉。包里有几个
    /// 存档时全部导入。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_map_is_downloaded_and_its_worlds_land_beside_existing_ones() {
        let server = MockServer::start().await;
        let level = level_dat("空岛生存");
        let single: [(&str, &[u8]); 3] = [
            ("Skyblock/level.dat", &level),
            ("Skyblock/region/r.0.0.mca", b"sky"),
            ("Skyblock/session.lock", b"lock"),
        ];
        mount_map(&server, 456, "Skyblock-1.2.zip", &single).await;
        // 存档就在压缩包根上时文件夹名取自平台给的文件名。
        mount_map(&server, 457, "Puzzle Box.zip", &[("level.dat", &level)]).await;
        let pair: [(&str, &[u8]); 2] = [("maps/A/level.dat", &level), ("maps/B/level.dat", &level)];
        mount_map(&server, 458, "Pair.zip", &pair).await;
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, saves) = setup(tmp.path(), &server);
        std::fs::create_dir_all(saves.join("Skyblock")).unwrap();
        std::fs::write(saves.join("Skyblock/level.dat"), b"mine").unwrap();
        let (sink, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let outcome = install(&petalfall, "456", Some(&sink)).await.unwrap();

        let landed = saves.join("Skyblock (1)");
        assert_eq!(
            outcome,
            ResourceInstallOutcome {
                file_name: "Skyblock (1)".into(),
                path: landed.clone(),
                platform: Platform::CurseForge,
                resource_type: ResourceType::World,
                world: None,
                replaced: Vec::new(),
                active: None,
            }
        );
        assert_eq!(listed(&landed), ["level.dat", "region"]);
        assert_eq!(std::fs::read(landed.join("level.dat")).unwrap(), level);
        assert_eq!(
            std::fs::read(landed.join("region/r.0.0.mca")).unwrap(),
            b"sky"
        );
        assert_eq!(
            std::fs::read(saves.join("Skyblock/level.dat")).unwrap(),
            b"mine"
        );
        let mut stages = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let CoreEvent::Stage(stage) = event {
                stages.push(stage);
            }
        }
        assert_eq!(
            stages,
            [
                "准备从 CurseForge 安装到 1.21.1",
                "开始下载 Skyblock-1.2.zip",
                "正在读取存档",
                "存档 Skyblock (1) 已导入到 1.21.1",
            ]
        );

        let rooted = install(&petalfall, "457", None).await.unwrap();
        assert_eq!(rooted.file_name, "Puzzle Box");
        let both = install(&petalfall, "458", None).await.unwrap();
        assert_eq!((both.file_name.as_str(), &both.path), ("A、B", &saves));
        assert_eq!(
            listed(&saves),
            ["A", "B", "Puzzle Box", "Skyblock", "Skyblock (1)"]
        );
        assert!(listed(&petalfall.cache_root().join(PACK_CACHE_DIR)).is_empty());
    }

    /// 压缩包里没有存档：说清是哪个文件里没有，saves 里什么都不放，下载的压缩包也不留。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_archive_without_worlds_is_reported_by_its_file_name() {
        let server = MockServer::start().await;
        mount_map(&server, 456, "Textures.zip", &[("pack.mcmeta", b"{}")]).await;
        let tmp = tempfile::tempdir().unwrap();
        let (petalfall, saves) = setup(tmp.path(), &server);

        let err = install(&petalfall, "456", None).await.unwrap_err();

        assert!(
            matches!(
                &err,
                CoreError::Instance(InstanceError::WorldUnusable { path, problem: WorldProblem::NoWorld })
                    if path == Path::new("Textures.zip")
            ),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "Textures.zip 中未找到存档（没有 level.dat）"
        );
        assert!(listed(&saves).is_empty());
        assert!(listed(&petalfall.cache_root().join(PACK_CACHE_DIR)).is_empty());
    }
}
