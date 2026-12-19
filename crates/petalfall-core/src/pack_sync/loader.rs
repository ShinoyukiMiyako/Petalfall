//! 加载器与版本线：判断目标换没换线、换没换加载器版本，并装好目标的原版与加载器、生成实例版本 JSON。

use std::collections::HashSet;

use petalfall_instance::NameViolation;
use petalfall_modpack::PackLoader;

use super::hash::mark_bytes;
use super::model::{DesiredState, LineChange, LoaderPrep, PackLine, StagingDir};
use super::store::PackRecord;
use crate::download_stage::{DownloadStage, StageHold};
use crate::error::{CoreError, Result};
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::modpack::{loader_choice, natural_versions_of, strip_minecraft_prefix};

/// 暂存区里实例版本 JSON 的文件名。
const STAGED_INSTANCE_JSON: &str = "instance.json";

/// 账本记着的当前版本与目标比：游戏版本或加载器种类变了是换线；都没变、只有加载器版本变了是同线升降加载器。
/// 加载器版本去掉 MC 前缀再比再报：同一个 Forge 有的包写 `1.20.1-47.2.0`、有的写 `47.2.0`，不算变了。
pub fn line_change(current: &PackRecord, desired: &DesiredState) -> LineChange {
    let from = PackLine {
        minecraft: current.minecraft.clone(),
        loader: current.loader.as_ref().map(|loader| loader.kind),
    };
    let to = desired.line();
    let loader_from = bare_loader_version(current.loader.as_ref(), &current.minecraft);
    let loader_to = bare_loader_version(desired.loader.as_ref(), &desired.minecraft);
    if from != to {
        return LineChange::Line {
            from,
            to,
            loader_from,
            loader_to,
        };
    }
    match (loader_from, loader_to) {
        (Some(from), Some(to)) if from != to => LineChange::LoaderVersion { from, to },
        _ => LineChange::Same,
    }
}

fn bare_loader_version(loader: Option<&PackLoader>, minecraft: &str) -> Option<String> {
    loader.map(|loader| strip_minecraft_prefix(&loader.version, minecraft).to_owned())
}

/// 目标版本要的原版与加载器的自然版本目录，与导入同一个口径。
pub fn natural_versions_for(desired: &DesiredState) -> Vec<String> {
    natural_versions_of(&desired.minecraft, desired.loader.as_ref())
}

impl Petalfall {
    /// 装目标的原版与加载器（与导入同一条路径、同一套依赖版本记录），按导入的规则生成实例版本 JSON 写进暂存区。
    ///
    /// 实例本身一个字节不动：版本 JSON 只写进暂存区，由应用日志换进实例。`self`、`stage` 与 `hold` 的口径同
    /// [`Petalfall::install_base`]：与整合包文件同时下时，调用方先把两路的 `hold` 都拿好再开跑。
    pub(crate) async fn prepare_pack_loader(
        &self,
        instance: &str,
        desired: &DesiredState,
        staging: &StagingDir,
        events: Option<&EventSink>,
        stage: &DownloadStage<'_>,
        hold: Option<StageHold<'_>>,
    ) -> Result<LoaderPrep> {
        // 实例目录已经在了：自然版本 id 与实例同名时，安装会直接把原版或加载器的 JSON 写进实例目录、盖掉它现在的
        // 版本 JSON。导入是装完再查（目录是自己刚建的，失败时整个删掉），这里必须装之前就拦。
        let expected = natural_versions_for(desired);
        if let Some(clash) = expected.iter().find(|id| id.eq_ignore_ascii_case(instance)) {
            tracing::warn!(instance, natural = %clash, "目标版本的自然版本目录与实例同名");
            return Err(duplicate_name(instance));
        }
        self.ensure_natural_versions_usable(&desired.minecraft, desired.loader.as_ref())
            .await?;

        // 先记后装、装完核对，口径同导入：装之前就不在的目录才算这次落下的，下载途中的目录不露出来，装到一半被杀
        // 时也没有人再来补记。目录不分大小写。
        let present: HashSet<String> = self
            .instance_names()
            .await?
            .iter()
            .map(|id| id.to_lowercase())
            .collect();
        let is_new = |id: &String| !present.contains(&id.to_lowercase());
        let landing: Vec<String> = expected.iter().filter(|id| is_new(id)).cloned().collect();
        self.record_base_versions(&landing).await?;
        let loader = desired.loader.as_ref();
        let installed = self
            .install_base(
                &desired.minecraft,
                loader.map(|loader| loader_choice(loader.kind)),
                loader.map(|loader| strip_minecraft_prefix(&loader.version, &desired.minecraft)),
                events,
                stage,
                hold,
            )
            .await;
        if let Err(err) = self.forget_unlanded_base_versions(&landing).await {
            tracing::warn!(error = %err, "未能收回没落下的依赖版本记录");
        }
        let installed = installed?;
        // 以安装结果为准：早期 Forge 的 legacy 安装器不一定按算出的 id 落目录。
        let landed: Vec<String> = std::iter::once(&installed.vanilla.id)
            .chain(installed.loader.as_ref().map(|loader| &loader.id))
            .filter(|id| is_new(id))
            .cloned()
            .collect();
        self.record_base_versions(&landed).await?;
        let natural = installed
            .loader
            .as_ref()
            .map_or(installed.vanilla.id.as_str(), |loader| loader.id.as_str());
        if natural.eq_ignore_ascii_case(instance)
            || installed.vanilla.id.eq_ignore_ascii_case(instance)
        {
            return Err(duplicate_name(instance));
        }

        let bytes = self
            .version_json_bytes(
                instance,
                &installed.vanilla.id,
                installed.loader.is_some().then_some(natural),
            )
            .await?;
        let missing_assets = installed.vanilla.missing_assets;
        let staged_instance_json = staging.root.join(STAGED_INSTANCE_JSON);
        petalfall_base::fs::atomic_write(&staged_instance_json, &bytes).await?;
        let natural_versions = std::iter::once(installed.vanilla.id.clone())
            .chain(installed.loader.map(|loader| loader.id))
            .collect();
        Ok(LoaderPrep {
            natural_versions,
            staged_instance_json,
            mark: mark_bytes(&bytes),
            missing_assets,
        })
    }
}

fn duplicate_name(instance: &str) -> CoreError {
    CoreError::InstanceNameInvalid {
        name: instance.to_owned(),
        rule: NameViolation::Duplicate,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use petalfall_instance::IsolationPolicy;
    use petalfall_modpack::PackLoaderKind;
    use petalfall_modplatform::Platform;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::event::InstallPhase;
    use crate::modpack::{ImportSelection, ModpackSource};
    use crate::pack_sync::model::{Binding, PackFile, VersionRef};
    use crate::pack_sync::store::{HashSource, Lenient};

    const KNOT: &str = "net.fabricmc.loader.impl.launch.knot.KnotClient";

    fn fabric(version: &str) -> Option<PackLoader> {
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: version.to_owned(),
        })
    }

    fn record(minecraft: &str, loader: Option<PackLoader>) -> PackRecord {
        PackRecord {
            platform: Some(Platform::Modrinth),
            project_id: Some("proj".into()),
            version: None,
            sha512: None,
            size: None,
            hash_source: Lenient::Known(HashSource::Computed),
            minecraft: minecraft.to_owned(),
            loader,
            extra: Default::default(),
        }
    }

    fn desired(minecraft: &str, loader: Option<PackLoader>) -> DesiredState {
        DesiredState {
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "proj".into(),
            }),
            signed: None,
            version: VersionRef {
                version_id: "v2".into(),
                version_number: Some("2.0.0".into()),
                name: None,
                published_at: None,
            },
            pack: PackFile {
                url: "https://cdn.modrinth.com/data/proj/versions/v2/pack.mrpack".into(),
                file_name: "pack.mrpack".into(),
                sha1: None,
                sha512: Some("ab".repeat(64)),
                size: 1,
                send_cdn_credential: false,
            },
            name: "测试包".into(),
            minecraft: minecraft.to_owned(),
            loader,
            recommended_ram_mb: None,
            source_format: None,
            files: Vec::new(),
            remote_files: 0,
            override_files: 0,
        }
    }

    #[test]
    fn same_game_version_and_loader_is_the_same_line() {
        assert_eq!(
            line_change(
                &record("1.20.1", fabric("0.15.0")),
                &desired("1.20.1", fabric("0.15.0"))
            ),
            LineChange::Same
        );
        assert_eq!(
            line_change(&record("1.20.1", None), &desired("1.20.1", None)),
            LineChange::Same
        );
    }

    /// 只差 MC 前缀的写法是同一个加载器版本，不算变了。
    #[test]
    fn a_minecraft_prefix_on_the_loader_version_is_not_a_change() {
        let forge = |version: &str| {
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: version.to_owned(),
            })
        };
        assert_eq!(
            line_change(
                &record("1.20.1", forge("1.20.1-47.2.0")),
                &desired("1.20.1", forge("47.2.0"))
            ),
            LineChange::Same
        );
        assert_eq!(
            line_change(
                &record("1.20.1", forge("1.20.1-47.2.0")),
                &desired("1.20.1", forge("1.20.1-47.3.0"))
            ),
            LineChange::LoaderVersion {
                from: "47.2.0".into(),
                to: "47.3.0".into()
            }
        );
    }

    #[test]
    fn only_the_loader_version_moving_stays_on_the_line() {
        assert_eq!(
            line_change(
                &record("1.20.1", fabric("0.15.0")),
                &desired("1.20.1", fabric("0.16.0"))
            ),
            LineChange::LoaderVersion {
                from: "0.15.0".into(),
                to: "0.16.0".into()
            }
        );
    }

    /// 游戏版本变了、加载器种类变了、加了或去掉加载器，都是换线；两端的加载器版本照填。
    #[test]
    fn a_new_game_version_or_loader_kind_is_a_line_change() {
        let neoforge = Some(PackLoader {
            kind: PackLoaderKind::NeoForge,
            version: "21.1.42".into(),
        });
        for (current, target, loader_from, loader_to) in [
            (
                record("1.20.1", fabric("0.15.0")),
                desired("1.21.1", fabric("0.15.0")),
                Some("0.15.0"),
                Some("0.15.0"),
            ),
            (
                record("1.21.1", fabric("0.16.0")),
                desired("1.21.1", neoforge.clone()),
                Some("0.16.0"),
                Some("21.1.42"),
            ),
            (
                record("1.21.1", None),
                desired("1.21.1", fabric("0.16.0")),
                None,
                Some("0.16.0"),
            ),
            (
                record("1.21.1", neoforge.clone()),
                desired("1.21.1", None),
                Some("21.1.42"),
                None,
            ),
        ] {
            let change = line_change(&current, &target);
            assert_eq!(
                change,
                LineChange::Line {
                    from: PackLine {
                        minecraft: current.minecraft.clone(),
                        loader: current.loader.as_ref().map(|loader| loader.kind),
                    },
                    to: target.line(),
                    loader_from: loader_from.map(str::to_owned),
                    loader_to: loader_to.map(str::to_owned),
                }
            );
        }
    }

    #[test]
    fn natural_versions_follow_the_target() {
        assert_eq!(
            natural_versions_for(&desired("1.20.1", fabric("0.16.0"))),
            ["1.20.1", "fabric-loader-0.16.0-1.20.1"]
        );
        assert_eq!(natural_versions_for(&desired("1.21", None)), ["1.21"]);
    }

    /// mock 提供两个「空壳」原版（test、test2：无下载、无库，安装只落版本 JSON）与它们上面的 Fabric 0.15.0、0.16.0。
    async fn mount_game(server: &MockServer) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test2","snapshot":"test2"}},
                    "versions":[
                      {{"id":"test","type":"release","url":"{base}/test.json","time":"t","releaseTime":"t"}},
                      {{"id":"test2","type":"release","url":"{base}/test2.json","time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        for id in ["test", "test2"] {
            Mock::given(method("GET"))
                .and(path(format!("/{id}.json")))
                .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                    r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main"}}"#
                )))
                .mount(server)
                .await;
            for loader in ["0.15.0", "0.16.0"] {
                Mock::given(method("GET"))
                    .and(path(format!("/v2/versions/loader/{id}/{loader}/profile/json")))
                    .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                        r#"{{"id":"fabric-loader-{loader}-{id}","inheritsFrom":"{id}","type":"release",
                            "mainClass":"{KNOT}","arguments":{{"game":[],"jvm":["-Dloader={loader}"]}},
                            "libraries":[]}}"#
                    )))
                    .mount(server)
                    .await;
            }
        }
    }

    fn petalfall(root: &Path, server: &MockServer) -> Petalfall {
        let mut petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("mc"),
        )
        .with_manifest_url(format!("{}/manifest.json", server.uri()))
        .with_fabric_base(server.uri())
        .with_modrinth_base(server.uri());
        petalfall.set_isolation_policy(IsolationPolicy::Disabled);
        petalfall
    }

    fn write_pack(dest: &Path, minecraft: &str, fabric: &str) {
        use std::io::Write;
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "测试包",
            "files": [], "dependencies": {"minecraft": minecraft, "fabric-loader": fabric}
        });
        let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer
            .write_all(&serde_json::to_vec(&index).unwrap())
            .unwrap();
        writer.finish().unwrap();
    }

    /// 把一个 Fabric 包从文件导入成名为 `name` 的实例。
    async fn import(petalfall: &Petalfall, root: &Path, name: &str, minecraft: &str, fabric: &str) {
        let pack = root.join(format!("{name}-{minecraft}-{fabric}.mrpack"));
        write_pack(&pack, minecraft, fabric);
        petalfall
            .install_modpack(
                &ModpackSource::File { path: pack },
                Some(name),
                &ImportSelection::default(),
                "task-import",
                None,
            )
            .await
            .unwrap();
    }

    fn instance_json(petalfall: &Petalfall, name: &str) -> Vec<u8> {
        std::fs::read(
            petalfall
                .game_dir()
                .join("versions")
                .join(name)
                .join(format!("{name}.json")),
        )
        .unwrap()
    }

    fn staging_for(petalfall: &Petalfall, name: &str, target: &DesiredState) -> StagingDir {
        StagingDir::for_target(&petalfall.game_dir().join("versions").join(name), target)
    }

    /// 单独一路装目标加载器，步骤不报。
    async fn prepare(
        petalfall: &Petalfall,
        name: &str,
        target: &DesiredState,
        staging: &StagingDir,
    ) -> Result<LoaderPrep> {
        let grouped = petalfall.group_downloads(None);
        let stage = grouped.stage(None);
        grouped
            .petalfall()
            .prepare_pack_loader(name, target, staging, None, &stage, None)
            .await
    }

    /// 同线升加载器：暂存区里的实例版本 JSON 与直接导入目标版本时写进实例的逐字节相同；实例自己的版本 JSON
    /// 不动；新落下的加载器目录记进依赖版本记录，不当实例列出；步骤照安装实际报的顺序报出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_loader_bump_stages_the_same_json_an_import_of_the_target_writes() {
        let server = MockServer::start().await;
        mount_game(&server).await;

        let fresh = tempfile::tempdir().unwrap();
        let reference = petalfall(fresh.path(), &server);
        import(&reference, fresh.path(), "周末包", "test", "0.16.0").await;
        let imported = instance_json(&reference, "周末包");

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), &server);
        import(&petalfall, tmp.path(), "周末包", "test", "0.15.0").await;
        let before = instance_json(&petalfall, "周末包");
        let target = desired("test", fabric("0.16.0"));
        let staging = staging_for(&petalfall, "周末包", &target);
        let reported = Mutex::new(Vec::new());
        let report = |phase: InstallPhase| reported.lock().unwrap().push(phase);
        let grouped = petalfall.group_downloads(None);
        let stage = grouped.stage(Some(&report));

        let prep = grouped
            .petalfall()
            .prepare_pack_loader("周末包", &target, &staging, None, &stage, None)
            .await
            .unwrap();

        let staged = std::fs::read(&prep.staged_instance_json).unwrap();
        assert_eq!(staged, imported);
        assert_eq!(
            prep.staged_instance_json,
            staging.root.join("instance.json")
        );
        assert_eq!(prep.mark, mark_bytes(&imported));
        assert_eq!(prep.natural_versions, ["test", "fabric-loader-0.16.0-test"]);
        let json: serde_json::Value = serde_json::from_slice(&staged).unwrap();
        assert_eq!(json["id"], "周末包");
        assert_eq!(json["inheritsFrom"], "test");
        assert_eq!(json["arguments"]["jvm"][0], "-Dloader=0.16.0");
        assert_eq!(instance_json(&petalfall, "周末包"), before);
        let listed: Vec<String> = petalfall
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|instance| instance.id)
            .collect();
        assert_eq!(listed, ["周末包"]);
        use InstallPhase::*;
        assert_eq!(*reported.lock().unwrap(), [Metadata, Downloads]);
    }

    /// 换线到另一个游戏版本：装上新的原版与它上面的加载器，实例版本 JSON 继承新的原版。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_line_change_stages_json_for_the_new_game_version() {
        let server = MockServer::start().await;
        mount_game(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), &server);
        import(&petalfall, tmp.path(), "周末包", "test", "0.15.0").await;
        let target = desired("test2", fabric("0.16.0"));
        let staging = staging_for(&petalfall, "周末包", &target);

        let prep = prepare(&petalfall, "周末包", &target, &staging)
            .await
            .unwrap();

        assert_eq!(
            prep.natural_versions,
            ["test2", "fabric-loader-0.16.0-test2"]
        );
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&prep.staged_instance_json).unwrap()).unwrap();
        assert_eq!(json["id"], "周末包");
        assert_eq!(json["inheritsFrom"], "test2");
        assert_eq!(json["mainClass"], KNOT);
        let versions = petalfall.game_dir().join("versions");
        for id in ["test2", "fabric-loader-0.16.0-test2"] {
            assert!(
                versions.join(id).join(format!("{id}.json")).is_file(),
                "{id}"
            );
        }
    }

    /// 目标加载器的版本目录里装着别的加载器：照装会换掉它的版本 JSON，与导入一样拒收，那份 JSON 不动、
    /// 暂存区里不写实例版本 JSON。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_target_loader_directory_holding_something_else_is_refused() {
        let server = MockServer::start().await;
        mount_game(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), &server);
        import(&petalfall, tmp.path(), "周末包", "test", "0.15.0").await;
        const OCCUPIED: &str = "fabric-loader-0.16.0-test";
        let theirs = format!(
            r#"{{"id":"{OCCUPIED}","inheritsFrom":"test","mainClass":"org.quiltmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{{"name":"org.quiltmc:quilt-loader:0.26.0"}}]}}"#
        );
        let dir = petalfall.game_dir().join("versions").join(OCCUPIED);
        std::fs::create_dir_all(&dir).unwrap();
        let theirs_path = dir.join(format!("{OCCUPIED}.json"));
        std::fs::write(&theirs_path, &theirs).unwrap();
        let target = desired("test", fabric("0.16.0"));
        let staging = staging_for(&petalfall, "周末包", &target);

        let err = prepare(&petalfall, "周末包", &target, &staging)
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::BaseVersionOccupied { id, claimed: true, .. } if id == OCCUPIED),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&theirs_path).unwrap(), theirs);
        assert!(!staging.root.join("instance.json").exists());
    }

    /// 实例名正好是目标的加载器版本目录名：照装会把加载器 JSON 写进实例目录、盖掉实例的版本 JSON。装之前就按
    /// 重名拒收，实例的版本 JSON 一个字节不变，加载器也没去取。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_instance_named_like_the_target_loader_is_refused_before_installing() {
        let server = MockServer::start().await;
        mount_game(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), &server);
        const NAME: &str = "Fabric-Loader-0.16.0-test";
        import(&petalfall, tmp.path(), NAME, "test", "0.15.0").await;
        let before = instance_json(&petalfall, NAME);
        let target = desired("test", fabric("0.16.0"));
        let staging = staging_for(&petalfall, NAME, &target);

        let err = prepare(&petalfall, NAME, &target, &staging)
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::InstanceNameInvalid { name, rule: NameViolation::Duplicate } if name == NAME),
            "{err:?}"
        );
        assert_eq!(instance_json(&petalfall, NAME), before);
        let fetched_target = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|request| request.url.path().contains("/0.16.0/"));
        assert!(!fetched_target);
        assert!(!staging.root.join("instance.json").exists());
    }
}
