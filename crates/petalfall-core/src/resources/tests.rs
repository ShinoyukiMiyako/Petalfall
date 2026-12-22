use super::*;
use crate::config::PetalfallConfig;
use crate::data_format::testing::with_fixture;
use crate::instances::tests::{NEWER_STAMP, NEWER_WRITER, disk_state, own_format, write_stamp};
use crate::mods::Unlink;
use petalfall_instance::IsolationPolicy;
use petalfall_release::data_format::{StampFile, StampRead, parse_stamp};
use sha1::{Digest, Sha1};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(crate) async fn put_version(mc: &Path, id: &str) {
    let dir = mc.join("versions").join(id);
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(
        dir.join(format!("{id}.json")),
        format!(r#"{{"id":"{id}","type":"release","mainClass":"m"}}"#),
    )
    .await
    .unwrap();
}

fn sha1_hex(bytes: &[u8]) -> String {
    Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn mount_modrinth_version(server: &MockServer, id: &str, file: &str, bytes: &[u8]) {
    Mock::given(method("GET"))
        .and(path(format!("/version/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": id, "project_id": "proj", "name": id, "version_number": "1.0",
            "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
            "files": [{"hashes": {"sha1": sha1_hex(bytes)}, "url": format!("{}/{file}", server.uri()),
                       "filename": file, "primary": true, "size": bytes.len()}]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/{file}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
        .mount(server)
        .await;
}

fn petalfall(mc: &Path, policy: IsolationPolicy, base: &str) -> Petalfall {
    let mut petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        mc.to_path_buf(),
        mc.to_path_buf(),
    );
    petalfall.set_isolation_policy(policy);
    petalfall
        .with_modrinth_base(base)
        .with_curseforge_base(base)
}

impl Petalfall {
    /// 没有旧文件要换的安装：换下来的文件直接删，游戏当作没开着。
    async fn install_resource_alone(
        &self,
        target: ResourceTarget<'_>,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ResourceInstallOutcome> {
        let replacing = Replacing {
            disposer: Unlink,
            ensure_game_closed: || async { Ok::<(), CoreError>(()) },
        };
        self.install_resource(
            target,
            platform,
            project_id,
            file_version_id,
            replacing,
            events,
        )
        .await
    }
}

/// 资源包落到隔离工作目录的 resourcepacks/，光影落到 shaderpacks/，内容与平台一致。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_pack_and_shader_land_in_their_own_directories() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "rp1", "Faithful.zip", b"resource-pack").await;
    mount_modrinth_version(&server, "sh1", "Complementary.zip", b"shader-pack").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri());

    let rp = petalfall
        .install_resource_alone(
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::ResourcePack,
                world: None,
            },
            Platform::Modrinth,
            "faithful",
            "rp1",
            None,
        )
        .await
        .unwrap();
    let expected = mc.join("versions/1.21.1/resourcepacks/Faithful.zip");
    assert_eq!(rp.path, expected);
    assert_eq!(rp.resource_type, ResourceType::ResourcePack);
    assert_eq!(rp.world, None);
    assert_eq!(tokio::fs::read(&expected).await.unwrap(), b"resource-pack");

    let shader = petalfall
        .install_resource_alone(
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::Shader,
                world: None,
            },
            Platform::Modrinth,
            "complementary",
            "sh1",
            None,
        )
        .await
        .unwrap();
    let expected = mc.join("versions/1.21.1/shaderpacks/Complementary.zip");
    assert_eq!(shader.path, expected);
    assert_eq!(tokio::fs::read(&expected).await.unwrap(), b"shader-pack");
}

// ---- 换掉旧版本 ----

/// 把旧文件挪进给定的目录，代替系统回收站。
struct MoveTo(PathBuf);

impl Disposer for MoveTo {
    fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
        std::fs::rename(path, self.0.join(path.file_name().unwrap())).unwrap();
        Ok(())
    }
}

/// 回收站收不下。
struct Refuse;

impl Disposer for Refuse {
    fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
        Err(petalfall_instance::Error::Recycle {
            path: path.to_path_buf(),
            reason: "收不下".into(),
        })
    }
}

/// 平台上的工程 `proj` 与实例 1.21.1，默认开着隔离。
struct Updating {
    server: MockServer,
    tmp: tempfile::TempDir,
    petalfall: Petalfall,
}

impl Updating {
    /// 版本依次为 (版本 id, 文件名, 内容)，新的在前，都给 1.21.1 用。
    async fn new(versions: &[(&str, &str, &[u8])]) -> Self {
        let versions: Vec<_> = versions
            .iter()
            .map(|(id, file, bytes)| (*id, *file, *bytes, "1.21.1"))
            .collect();
        Self::for_games(&versions).await
    }

    /// 同 [`Updating::new`]，每个版本另给它支持的 MC 版本；空串为平台没标。
    async fn for_games(versions: &[(&str, &str, &[u8], &str)]) -> Self {
        // 不标种类：资源包、光影、数据包的用例共用这一份版本列表。
        let versions: Vec<_> = versions
            .iter()
            .map(|(id, file, bytes, game)| (*id, *file, *bytes, *game, ""))
            .collect();
        Self::tagged(&versions).await
    }

    /// 同 [`Updating::for_games`]，每个版本再给 Modrinth 写在 `loaders` 里的种类标记（`minecraft` 是资源包、`datapack`
    /// 是数据包）；空串为不标。
    async fn tagged(versions: &[(&str, &str, &[u8], &str, &str)]) -> Self {
        let server = MockServer::start().await;
        let mut listed = Vec::new();
        for (age, (id, file, bytes, game, tag)) in versions.iter().enumerate() {
            let games: &[&str] = if game.is_empty() { &[] } else { &[*game] };
            let tags: &[&str] = if tag.is_empty() { &[] } else { &[*tag] };
            let version = serde_json::json!({
                "id": id, "project_id": "proj", "name": id, "version_number": id,
                "version_type": "release", "date_published": format!("{}-01-01T00:00:00Z", 2026 - age),
                "game_versions": games, "loaders": tags, "dependencies": [],
                "files": [{"hashes": {"sha1": sha1_hex(bytes)}, "url": format!("{}/{id}/{file}", server.uri()),
                           "filename": file, "primary": true, "size": bytes.len()}]
            });
            Mock::given(method("GET"))
                .and(path(format!("/version/{id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(&version))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/{id}/{file}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
                .mount(&server)
                .await;
            listed.push(version);
        }
        Mock::given(method("GET"))
            .and(path("/project/proj/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(listed))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().join("mc");
        put_version(&mc, "1.21.1").await;
        std::fs::create_dir(tmp.path().join("trash")).unwrap();
        let petalfall = petalfall(&mc, IsolationPolicy::All, &server.uri());
        Self {
            server,
            tmp,
            petalfall,
        }
    }

    /// 写进实例工作目录的一个文件。
    fn put(&self, relative: &str, bytes: &[u8]) {
        let path = self.at(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.tmp.path().join("mc/versions/1.21.1").join(relative)
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.at(relative)).unwrap()
    }

    /// 工作目录下一个文件夹里的文件名与内容，按文件名排序。
    fn files(&self, relative: &str) -> Vec<(String, String)> {
        listing(&self.at(relative))
    }

    fn trash(&self) -> Vec<(String, String)> {
        listing(&self.tmp.path().join("trash"))
    }

    /// 平台按哈希认得出 `known` 里的文件内容各是哪个版本：Modrinth 认得出，CurseForge 一个都不认得；工程名「材质」。
    async fn identifies(&self, known: &[(&[u8], &str)]) {
        let listed: Vec<serde_json::Value> =
            reqwest::get(format!("{}/project/proj/version", self.server.uri()))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
        let by_hash: serde_json::Map<String, serde_json::Value> = known
            .iter()
            .map(|(bytes, id)| {
                let version = listed.iter().find(|version| version["id"] == *id).unwrap();
                (sha1_hex(bytes), version.clone())
            })
            .collect();
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(by_hash))
            .mount(&self.server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/fingerprints"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data": {"exactMatches": []}})),
            )
            .mount(&self.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": "proj", "title": "材质", "description": "", "project_type": "resourcepack", "downloads": 1
            }])))
            .mount(&self.server)
            .await;
    }

    /// 关掉隔离，再放一个同样不隔离的实例：两个实例共用 .minecraft 下的资源包目录与 options.txt。
    async fn shared_with(&mut self, other: &str) {
        put_version(&self.tmp.path().join("mc"), other).await;
        self.petalfall
            .set_isolation_policy(IsolationPolicy::Disabled);
    }

    async fn install_pack_into(
        &self,
        instance: &str,
        version: &str,
    ) -> Result<ResourceInstallOutcome> {
        self.petalfall
            .install_resource(
                ResourceTarget {
                    version_id: instance,
                    resource_type: ResourceType::ResourcePack,
                    world: None,
                },
                Platform::Modrinth,
                "proj",
                version,
                Replacing {
                    disposer: MoveTo(self.tmp.path().join("trash")),
                    ensure_game_closed: || async { Ok::<(), CoreError>(()) },
                },
                None,
            )
            .await
    }

    async fn install(
        &self,
        resource_type: ResourceType,
        world: Option<&str>,
        version: &str,
    ) -> ResourceInstallOutcome {
        self.try_install(
            resource_type,
            world,
            version,
            MoveTo(self.tmp.path().join("trash")),
            || Ok(()),
        )
        .await
        .unwrap()
    }

    async fn try_install(
        &self,
        resource_type: ResourceType,
        world: Option<&str>,
        version: &str,
        disposer: impl Disposer + 'static,
        ensure_game_closed: impl Fn() -> Result<()>,
    ) -> Result<ResourceInstallOutcome> {
        self.petalfall
            .install_resource(
                ResourceTarget {
                    version_id: "1.21.1",
                    resource_type,
                    world,
                },
                Platform::Modrinth,
                "proj",
                version,
                Replacing {
                    disposer,
                    ensure_game_closed: || std::future::ready(ensure_game_closed()),
                },
                None,
            )
            .await
    }
}

fn listing(dir: &Path) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                std::fs::read_to_string(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
        .collect()
}

/// 更新启用着的资源包：旧文件进回收站，options.txt 里那一项换成新文件名、位置不变；别的包不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_an_enabled_resource_pack_takes_effect() {
    let env = Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    env.put("resourcepacks/Pack-1.zip", b"one");
    env.put("resourcepacks/Other.zip", b"other");
    env.put(
        "options.txt",
        b"lang:zh_cn\r\nresourcePacks:[\"vanilla\",\"file/Pack-1.zip\",\"file/Other.zip\"]\r\nfov:0.0\r\n",
    );

    let outcome = env.install(ResourceType::ResourcePack, None, "v2").await;

    assert_eq!(outcome.file_name, "Pack-2.zip");
    assert_eq!(outcome.path, env.at("resourcepacks/Pack-2.zip"));
    assert_eq!(outcome.replaced, vec!["Pack-1.zip".to_owned()]);
    assert_eq!(outcome.active, Some(true));
    assert_eq!(
        env.files("resourcepacks"),
        pairs(&[("Other.zip", "other"), ("Pack-2.zip", "two")])
    );
    assert_eq!(env.trash(), pairs(&[("Pack-1.zip", "one")]));
    assert_eq!(
        env.read("options.txt"),
        "lang:zh_cn\r\nresourcePacks:[\"vanilla\",\"file/Pack-2.zip\",\"file/Other.zip\"]\r\nfov:0.0\r\n"
    );
}

/// 没启用的资源包照样换掉旧文件，但不替玩家启用。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_an_idle_resource_pack_does_not_enable_it() {
    let env = Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    let options = "resourcePacks:[\"vanilla\"]\n";
    env.put("resourcepacks/Pack-1.zip", b"one");
    env.put("options.txt", options.as_bytes());

    let outcome = env.install(ResourceType::ResourcePack, None, "v2").await;

    assert_eq!(outcome.replaced, vec!["Pack-1.zip".to_owned()]);
    assert_eq!(outcome.active, Some(false));
    assert_eq!(env.files("resourcepacks"), pairs(&[("Pack-2.zip", "two")]));
    assert_eq!(env.read("options.txt"), options);
}

/// 新旧版本同名：旧文件进回收站而不是被直接盖掉，设置不用改。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_named_update_recycles_the_old_file() {
    let env = Updating::new(&[("v2", "Pack.zip", b"two"), ("v1", "Pack.zip", b"old")]).await;
    let options = "resourcePacks:[\"file/Pack.zip\"]\n";
    env.put("resourcepacks/Pack.zip", b"old");
    env.put("options.txt", options.as_bytes());

    let outcome = env.install(ResourceType::ResourcePack, None, "v2").await;

    assert_eq!(outcome.replaced, vec!["Pack.zip".to_owned()]);
    assert_eq!(outcome.active, Some(true));
    assert_eq!(env.files("resourcepacks"), pairs(&[("Pack.zip", "two")]));
    assert_eq!(env.trash(), pairs(&[("Pack.zip", "old")]));
    assert_eq!(env.read("options.txt"), options);
}

/// 内容与平台上的版本对不上的文件认不准，留着；只放新文件，设置不动。游戏开着也不碍事。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unrecognized_file_is_left_alone() {
    let env = Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    let options = "resourcePacks:[\"file/Pack-1.zip\"]\n";
    env.put("resourcepacks/Pack-1.zip", b"edited by the player");
    env.put("options.txt", options.as_bytes());

    let outcome = env
        .try_install(ResourceType::ResourcePack, None, "v2", Refuse, || {
            panic!("没有旧文件要换，不该问游戏开没开着")
        })
        .await
        .unwrap();

    assert!(outcome.replaced.is_empty());
    assert_eq!(outcome.active, Some(false));
    assert_eq!(
        env.files("resourcepacks"),
        pairs(&[
            ("Pack-1.zip", "edited by the player"),
            ("Pack-2.zip", "two")
        ])
    );
    assert_eq!(env.read("options.txt"), options);
}

/// 光影：当前光影换成新文件，原先放着没用的另一个旧版本留着。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_the_current_shader_moves_the_setting() {
    let env = Updating::new(&[
        ("v3", "Shader-3.zip", b"three"),
        ("v2", "Shader-2.zip", b"two"),
        ("v1", "Shader-1.zip", b"one"),
    ])
    .await;
    env.put("shaderpacks/Shader-1.zip", b"one");
    env.put("shaderpacks/Shader-2.zip", b"two");
    env.put(
        "config/iris.properties",
        b"enableShaders=true\nshaderPack=Shader-1.zip\n",
    );

    let outcome = env.install(ResourceType::Shader, None, "v3").await;

    assert_eq!(outcome.replaced, vec!["Shader-1.zip".to_owned()]);
    assert_eq!(outcome.active, Some(true));
    assert_eq!(
        env.files("shaderpacks"),
        pairs(&[("Shader-2.zip", "two"), ("Shader-3.zip", "three")])
    );
    assert_eq!(
        env.read("config/iris.properties"),
        "enableShaders=true\nshaderPack=Shader-3.zip\n"
    );
}

/// 首次安装的光影只是放进文件夹，没有设成当前光影。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_shader_is_not_made_current() {
    let env = Updating::new(&[("v1", "Shader-1.zip", b"one")]).await;
    let settings = "enableShaders=true\nshaderPack=Other.zip\n";
    env.put("config/iris.properties", settings.as_bytes());

    let outcome = env.install(ResourceType::Shader, None, "v1").await;

    assert!(outcome.replaced.is_empty());
    assert_eq!(outcome.active, Some(false));
    assert_eq!(env.read("config/iris.properties"), settings);
}

/// 数据包放着就生效：指定存档里认得出的旧版本全部换掉，别的存档不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_a_data_pack_clears_every_old_version_in_that_world() {
    let env = Updating::new(&[
        ("v3", "dp-3.zip", b"three"),
        ("v2", "dp-2.zip", b"two"),
        ("v1", "dp-1.zip", b"one"),
    ])
    .await;
    for world in ["甲", "乙"] {
        env.put(&format!("saves/{world}/datapacks/dp-1.zip"), b"one");
        env.put(&format!("saves/{world}/datapacks/dp-2.zip"), b"two");
    }

    let outcome = env.install(ResourceType::DataPack, Some("甲"), "v3").await;

    assert_eq!(
        outcome.replaced,
        vec!["dp-2.zip".to_owned(), "dp-1.zip".to_owned()]
    );
    assert_eq!(outcome.active, None);
    assert_eq!(
        env.files("saves/甲/datapacks"),
        pairs(&[("dp-3.zip", "three")])
    );
    assert_eq!(
        env.files("saves/乙/datapacks"),
        pairs(&[("dp-1.zip", "one"), ("dp-2.zip", "two")])
    );
}

/// 只记着数据包启用状态的 gzip 压缩的 level.dat；包 id 只用 ASCII。
pub(crate) fn level_dat(enabled: &[&str], disabled: &[&str]) -> Vec<u8> {
    use std::io::Write as _;
    fn named(out: &mut Vec<u8>, tag: u8, name: &str) {
        out.push(tag);
        out.extend((name.len() as u16).to_be_bytes());
        out.extend(name.as_bytes());
    }
    fn strings(out: &mut Vec<u8>, name: &str, items: &[&str]) {
        named(out, 9, name);
        out.push(if items.is_empty() { 0 } else { 8 });
        out.extend((items.len() as i32).to_be_bytes());
        for item in items {
            out.extend((item.len() as u16).to_be_bytes());
            out.extend(item.as_bytes());
        }
    }
    let mut raw = Vec::new();
    named(&mut raw, 10, "");
    named(&mut raw, 10, "Data");
    named(&mut raw, 10, "DataPacks");
    strings(&mut raw, "Enabled", enabled);
    strings(&mut raw, "Disabled", disabled);
    raw.extend([0, 0, 0]);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&raw).unwrap();
    gzip.finish().unwrap()
}

/// 换版本时 level.dat 里改指新文件：落在原来那一项的位置上，有一份旧版本启用着就照旧启用；首次装进来的不记。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_a_data_pack_takes_over_its_place_in_the_world() {
    let env = Updating::new(&[
        ("v3", "dp-3.zip", b"three"),
        ("v2", "dp-2.zip", b"two"),
        ("v1", "dp-1.zip", b"one"),
    ])
    .await;
    env.put(
        "saves/甲/level.dat",
        &level_dat(
            &["vanilla", "file/dp-1.zip", "file/b.zip"],
            &["file/dp-2.zip"],
        ),
    );
    env.put("saves/甲/datapacks/dp-1.zip", b"one");
    env.put("saves/甲/datapacks/dp-2.zip", b"two");
    let fresh = level_dat(&["vanilla"], &[]);
    env.put("saves/乙/level.dat", &fresh);

    env.install(ResourceType::DataPack, Some("甲"), "v3").await;
    env.install(ResourceType::DataPack, Some("乙"), "v3").await;

    let selection = petalfall_instance::read_data_pack_selection(&env.at("saves/甲"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (selection.enabled, selection.disabled),
        (
            vec![
                "vanilla".to_owned(),
                "file/dp-3.zip".to_owned(),
                "file/b.zip".to_owned()
            ],
            Vec::new()
        )
    );
    assert_eq!(std::fs::read(env.at("saves/乙/level.dat")).unwrap(), fresh);
}

/// 检查更新按哈希认出存档里的包，报出与安装面板同一个新版本；改过名的、认不出的、文件夹形式的不报。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_pack_updates_are_found_by_hash() {
    let env = Updating::new(&[
        ("v3", "dp-3.zip", b"three"),
        ("v2", "dp-2.zip", b"two"),
        ("v1", "dp-1.zip", b"one"),
    ])
    .await;
    env.put("saves/甲/datapacks/dp-1.zip", b"one");
    env.put("saves/甲/datapacks/改过名.zip", b"two");
    env.put("saves/甲/datapacks/自己做的.zip", b"local");
    env.put("saves/甲/datapacks/folder/pack.mcmeta", b"{}");
    let listed: serde_json::Value =
        reqwest::get(format!("{}/project/proj/version", env.server.uri()))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    let by_id = |id: &str| {
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|version| version["id"] == id)
            .unwrap()
            .clone()
    };
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            sha1_hex(b"one"): by_id("v1"),
            sha1_hex(b"two"): by_id("v2"),
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"data": {"exactMatches": []}})),
        )
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{
            "id": "proj", "title": "地形", "description": "", "project_type": "mod", "downloads": 1
        }])))
        .mount(&env.server)
        .await;

    let updates = env
        .petalfall
        .check_data_pack_updates("1.21.1", "甲")
        .await
        .unwrap();
    let seen: Vec<_> = updates
        .iter()
        .map(|u| {
            (
                u.file_name.as_str(),
                u.title.as_deref(),
                u.current.version_id.as_str(),
                u.latest.version_id.as_str(),
            )
        })
        .collect();
    assert_eq!(seen, [("dp-1.zip", Some("地形"), "v1", "v3")]);
}

/// 数据包与资源包、光影同一口径：比装着的新、却没标游戏版本（拿不准能不能用）的版本不报；标明支持实例游戏版本的照报。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_pack_updates_need_a_listed_game_version() {
    for (game, reported) in [("", false), ("1.21.1", true)] {
        let env = Updating::for_games(&[
            ("v2", "dp-2.zip", b"two", game),
            ("v1", "dp-1.zip", b"one", "1.20.1"),
        ])
        .await;
        env.put("saves/甲/datapacks/dp-1.zip", b"one");
        env.identifies(&[(b"one", "v1")]).await;

        let updates = env
            .petalfall
            .check_data_pack_updates("1.21.1", "甲")
            .await
            .unwrap();
        let seen: Vec<_> = updates
            .iter()
            .map(|u| (u.file_name.as_str(), u.latest.version_id.as_str()))
            .collect();
        let expected: &[(&str, &str)] = if reported { &[("dp-1.zip", "v2")] } else { &[] };
        assert_eq!(seen, expected, "v2 标的游戏版本：{game:?}");
    }
}

/// 资源包与光影按哈希认出来源；新版本只取标明支持实例游戏版本的，装着的已是其中最新的不报。改过名的、认不出的、
/// 文件夹形式的不列。各份带上检查时在不在用：资源包看启用列表，光影看当前光影。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pack_origins_are_found_by_hash_and_updates_fit_the_game_version() {
    let env = Updating::for_games(&[
        ("v4", "p-4.zip", b"four", "1.21.4"),
        ("v3", "p-3.zip", b"three", "1.21.1"),
        ("v2", "p-2.zip", b"two", "1.21.1"),
        ("v1", "p-1.zip", b"one", "1.21.1"),
    ])
    .await;
    env.put("resourcepacks/p-1.zip", b"one");
    env.put("resourcepacks/改过名.zip", b"two");
    env.put("resourcepacks/自己做的.zip", b"local");
    env.put("resourcepacks/folder/pack.mcmeta", b"{}");
    // 光影文件夹里新版本已经在了：旧的那份不报更新；资源包文件夹里没有，照报
    env.put("shaderpacks/p-1.zip", b"one");
    env.put("shaderpacks/p-3.zip", b"three");
    env.put(
        "options.txt",
        b"resourcePacks:[\"vanilla\",\"file/p-1.zip\"]\n",
    );
    env.put("config/iris.properties", b"shaderPack=p-3.zip\n");
    let listed: serde_json::Value =
        reqwest::get(format!("{}/project/proj/version", env.server.uri()))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    let by_id = |id: &str| {
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|version| version["id"] == id)
            .unwrap()
            .clone()
    };
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            sha1_hex(b"one"): by_id("v1"),
            sha1_hex(b"two"): by_id("v2"),
            sha1_hex(b"three"): by_id("v3"),
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"data": {"exactMatches": []}})),
        )
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{
            "id": "proj", "title": "材质", "description": "", "project_type": "resourcepack", "downloads": 1
        }])))
        .mount(&env.server)
        .await;

    let updates = env.petalfall.check_pack_updates("1.21.1").await.unwrap();
    let checked: Vec<_> = updates
        .checked
        .iter()
        .map(|(kind, name)| (*kind, name.as_str()))
        .collect();
    assert_eq!(
        checked,
        [
            (PackKind::ResourcePack, "p-1.zip"),
            (PackKind::ResourcePack, "改过名.zip"),
            (PackKind::ResourcePack, "自己做的.zip"),
            (PackKind::Shader, "p-1.zip"),
            (PackKind::Shader, "p-3.zip"),
        ],
        "认不出来源的也算查过，文件夹形式的不算"
    );
    let seen: Vec<_> = updates
        .origins
        .iter()
        .map(|o| {
            (
                o.kind,
                o.file_name.as_str(),
                o.title.as_deref(),
                o.current.version_id.as_str(),
                o.latest.as_ref().map(|v| v.version_id.as_str()),
                o.enabled,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                PackKind::ResourcePack,
                "p-1.zip",
                Some("材质"),
                "v1",
                Some("v3"),
                true
            ),
            (PackKind::Shader, "p-1.zip", Some("材质"), "v1", None, false),
            (PackKind::Shader, "p-3.zip", Some("材质"), "v3", None, true),
        ]
    );
}

/// 同一工程并排放着几份时，新版本只报在更新会换下的那一份上：设置里启用着的；一份都没启用时最新的那份；共用目录的别的
/// 实例还要用的不算。随后照报出的新版本更新，换下的正是报了的那一份。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn side_by_side_packs_report_the_update_on_the_file_it_replaces() {
    for (shared, enabled, expected) in [
        (None, Some("p-1.zip"), "p-1.zip"),
        (None, None, "p-2.zip"),
        (Some("1.20.1"), Some("p-1.zip"), "p-2.zip"),
    ] {
        let mut env = Updating::for_games(&[
            ("v3", "p-3.zip", b"three", "1.21.1"),
            ("v2", "p-2.zip", b"two", "1.21.1"),
            ("v1", "p-1.zip", b"one", "1.20.1"),
        ])
        .await;
        let root = match shared {
            Some(other) => {
                env.shared_with(other).await;
                "../../"
            }
            None => "",
        };
        env.put(&format!("{root}resourcepacks/p-1.zip"), b"one");
        env.put(&format!("{root}resourcepacks/p-2.zip"), b"two");
        if let Some(name) = enabled {
            let options = format!("resourcePacks:[\"file/{name}\"]\n");
            env.put(&format!("{root}options.txt"), options.as_bytes());
        }
        env.identifies(&[(b"one", "v1"), (b"two", "v2")]).await;

        let origins = env
            .petalfall
            .check_pack_updates("1.21.1")
            .await
            .unwrap()
            .origins;
        let seen: Vec<_> = origins
            .iter()
            .map(|o| {
                (
                    o.file_name.as_str(),
                    o.latest.as_ref().map(|v| v.version_id.as_str()),
                )
            })
            .collect();
        let reported = |name: &str| (name == expected).then_some("v3");
        assert_eq!(
            seen,
            [
                ("p-1.zip", reported("p-1.zip")),
                ("p-2.zip", reported("p-2.zip"))
            ],
            "共用目录的实例：{shared:?}，启用着：{enabled:?}"
        );

        let outcome = env.install_pack_into("1.21.1", "v3").await.unwrap();
        assert_eq!(outcome.replaced, vec![expected.to_owned()]);
    }
}

/// 新版本的文件已经在文件夹里、只是文件名的大小写与平台给的不同：与安装时一样认作同一个文件，不报更新。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_version_already_present_under_another_case_is_not_reported() {
    let env = Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    env.put("resourcepacks/Pack-1.zip", b"one");
    env.put("resourcepacks/PACK-2.ZIP", b"two");
    env.identifies(&[(b"one", "v1"), (b"two", "v2")]).await;

    let origins = env
        .petalfall
        .check_pack_updates("1.21.1")
        .await
        .unwrap()
        .origins;
    let seen: Vec<_> = origins
        .iter()
        .map(|o| {
            (
                o.file_name.as_str(),
                o.latest.as_ref().map(|v| v.version_id.as_str()),
            )
        })
        .collect();
    assert_eq!(seen, [("Pack-1.zip", None)]);
}

/// 平台上新版本沿用旧版本的文件名（或只差大小写）：占着这个名字的是装着的旧版本，不是新版本已经在了，照报更新；装上
/// 换掉的就是它。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_version_reusing_the_old_file_name_is_reported() {
    for (old, new) in [("Pack.zip", "Pack.zip"), ("pack.zip", "Pack.zip")] {
        let env = Updating::new(&[("v2", new, b"two"), ("v1", old, b"one")]).await;
        env.put(&format!("resourcepacks/{old}"), b"one");
        env.identifies(&[(b"one", "v1")]).await;

        let origins = env
            .petalfall
            .check_pack_updates("1.21.1")
            .await
            .unwrap()
            .origins;
        let seen: Vec<_> = origins
            .iter()
            .map(|o| {
                (
                    o.file_name.as_str(),
                    o.latest.as_ref().map(|v| v.version_id.as_str()),
                )
            })
            .collect();
        assert_eq!(seen, [(old, Some("v2"))], "旧文件 {old}，新文件 {new}");

        let outcome = env.install(ResourceType::ResourcePack, None, "v2").await;
        assert_eq!(outcome.replaced, vec![old.to_owned()]);
        assert_eq!(env.files("resourcepacks"), pairs(&[(new, "two")]));
    }
}

/// 工程另发了数据包版本，资源包文件夹里也放着一份：认要换下的旧资源包时不把它算进来。没启用的几份里该换最新的资源包
/// 版本，检查更新报在它上面，装新版本换下的也是它，数据包那份留着。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_of_another_kind_are_not_taken_for_old_versions() {
    let env = Updating::tagged(&[
        ("v2", "p-2.zip", b"two", "1.21.1", "minecraft"),
        ("d1", "d-1.zip", b"data", "1.21.1", "datapack"),
        ("v1", "p-1.zip", b"one", "1.21.1", "minecraft"),
    ])
    .await;
    env.put("resourcepacks/p-1.zip", b"one");
    env.put("resourcepacks/d-1.zip", b"data");
    env.put("options.txt", b"resourcePacks:[\"vanilla\"]\n");
    env.identifies(&[(b"one", "v1"), (b"data", "d1")]).await;

    let origins = env
        .petalfall
        .check_pack_updates("1.21.1")
        .await
        .unwrap()
        .origins;
    let seen: Vec<_> = origins
        .iter()
        .map(|o| {
            (
                o.file_name.as_str(),
                o.latest.as_ref().map(|v| v.version_id.as_str()),
            )
        })
        .collect();
    assert_eq!(seen, [("d-1.zip", None), ("p-1.zip", Some("v2"))]);

    let outcome = env.install(ResourceType::ResourcePack, None, "v2").await;
    assert_eq!(outcome.replaced, vec!["p-1.zip".to_owned()]);
    assert_eq!(
        env.files("resourcepacks"),
        pairs(&[("d-1.zip", "data"), ("p-2.zip", "two")])
    );
}

/// 工程在资源包文件夹里只有一份、又认不出是资源包的旧版本（数据包版本）：装新版本换不下它，没有别的实例共用文件夹，
/// 也不是留给别的实例的，不报更新，更不标「另装」。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lone_file_the_update_cannot_replace_is_not_reported() {
    let env = Updating::tagged(&[
        ("v2", "p-2.zip", b"two", "1.21.1", "minecraft"),
        ("d1", "d-1.zip", b"data", "1.21.1", "datapack"),
    ])
    .await;
    env.put("resourcepacks/d-1.zip", b"data");
    env.identifies(&[(b"data", "d1")]).await;

    let origins = env
        .petalfall
        .check_pack_updates("1.21.1")
        .await
        .unwrap()
        .origins;
    let seen: Vec<_> = origins
        .iter()
        .map(|o| {
            (
                o.file_name.as_str(),
                o.latest.as_ref().map(|v| v.version_id.as_str()),
                o.keeps_current,
            )
        })
        .collect();
    assert_eq!(seen, [("d-1.zip", None, false)]);
}

/// 游戏开着时不换：开工前就开着的，一个字节都不下载；下载途中打开的，下好的新文件也不留下。旧文件与设置原样。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_game_stops_the_replacement() {
    let env = Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    let options = "resourcePacks:[\"file/Pack-1.zip\"]\n";
    env.put("resourcepacks/Pack-1.zip", b"one");
    env.put("options.txt", options.as_bytes());

    for (answers_before_running, downloads) in [(0, 0), (1, 1)] {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let err = env
            .try_install(ResourceType::ResourcePack, None, "v2", Refuse, || {
                if asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < answers_before_running
                {
                    return Ok(());
                }
                Err(CoreError::InvalidResourceTarget("游戏开着".into()))
            })
            .await
            .unwrap_err();

        assert_eq!(err.to_string(), "安装目标无效：游戏开着");
        let requests = env.server.received_requests().await.unwrap();
        let fetched = requests
            .iter()
            .filter(|request| request.url.path() == "/v2/Pack-2.zip")
            .count();
        assert_eq!(fetched, downloads);
        assert_eq!(env.files("resourcepacks"), pairs(&[("Pack-1.zip", "one")]));
        assert_eq!(env.read("options.txt"), options);
    }
}

/// 共用资源包目录的两个实例一起更新同一个包：后一个等前一个换完，看到新文件已经在位，两个都成功。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn instances_sharing_the_folder_can_update_together() {
    let mut env =
        Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    env.shared_with("1.21").await;
    env.put("../../resourcepacks/Pack-1.zip", b"one");
    env.put(
        "../../options.txt",
        b"resourcePacks:[\"file/Pack-1.zip\"]\n",
    );

    let (first, second) = tokio::join!(
        env.install_pack_into("1.21.1", "v2"),
        env.install_pack_into("1.21", "v2")
    );

    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(
        [first.replaced, second.replaced].concat(),
        vec!["Pack-1.zip".to_owned()]
    );
    assert_eq!((first.active, second.active), (Some(true), Some(true)));
    assert_eq!(
        env.files("../../resourcepacks"),
        pairs(&[("Pack-2.zip", "two")])
    );
    assert_eq!(env.trash(), pairs(&[("Pack-1.zip", "one")]));
    assert_eq!(
        env.read("../../options.txt"),
        "resourcePacks:[\"file/Pack-2.zip\"]\n"
    );
}

/// 共用资源包目录时，按 MC 版本分文件的工程各用各的：给 1.21.1 装它那一份，不把 1.20.1 的当成旧版本换掉。没有实例
/// 用得上的旧文件照换。检查更新照报新版本，旧文件换不下时标明装上是另放一份。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_another_sharing_instance_needs_is_kept() {
    for (other, kept) in [("1.20.1", true), ("1.19.4", false)] {
        let mut env = Updating::for_games(&[
            ("v2", "Pack-1.21.1.zip", b"two", "1.21.1"),
            ("v1", "Pack-1.20.1.zip", b"one", "1.20.1"),
        ])
        .await;
        env.shared_with(other).await;
        let options = "resourcePacks:[\"file/Pack-1.20.1.zip\"]\n";
        env.put("../../resourcepacks/Pack-1.20.1.zip", b"one");
        env.put("../../options.txt", options.as_bytes());
        env.identifies(&[(b"one", "v1")]).await;

        let origins = env
            .petalfall
            .check_pack_updates("1.21.1")
            .await
            .unwrap()
            .origins;
        let seen: Vec<_> = origins
            .iter()
            .map(|o| {
                (
                    o.file_name.as_str(),
                    o.latest.as_ref().map(|v| v.version_id.as_str()),
                    o.keeps_current,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [("Pack-1.20.1.zip", Some("v2"), kept)],
            "共用目录的实例：{other}"
        );

        let outcome = env.install_pack_into("1.21.1", "v2").await.unwrap();

        if kept {
            assert!(outcome.replaced.is_empty());
            assert_eq!(outcome.active, Some(false));
            assert_eq!(
                env.files("../../resourcepacks"),
                pairs(&[("Pack-1.20.1.zip", "one"), ("Pack-1.21.1.zip", "two")])
            );
            assert_eq!(env.read("../../options.txt"), options);
        } else {
            assert_eq!(outcome.replaced, vec!["Pack-1.20.1.zip".to_owned()]);
            assert_eq!(outcome.active, Some(true));
            assert_eq!(
                env.files("../../resourcepacks"),
                pairs(&[("Pack-1.21.1.zip", "two")])
            );
        }
    }
}

/// 共用目录里按 MC 版本分文件的工程并排放着几份、每一份都是别的实例在用的：一份都换不下，与只有一份时一样照报新版本、
/// 标明另装，只报在一份上：启用着的那份，都没启用时最新的那份。装上只是另放一份，几份都留着，设置不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn side_by_side_files_all_needed_elsewhere_report_one_alongside() {
    for (enabled, expected) in [
        (Some("Pack-1.19.4.zip"), "Pack-1.19.4.zip"),
        (None, "Pack-1.20.1.zip"),
    ] {
        let mut env = Updating::for_games(&[
            ("v3", "Pack-1.21.1.zip", b"three", "1.21.1"),
            ("v2", "Pack-1.20.1.zip", b"two", "1.20.1"),
            ("v1", "Pack-1.19.4.zip", b"one", "1.19.4"),
        ])
        .await;
        env.shared_with("1.20.1").await;
        env.shared_with("1.19.4").await;
        env.put("../../resourcepacks/Pack-1.20.1.zip", b"two");
        env.put("../../resourcepacks/Pack-1.19.4.zip", b"one");
        let options = match enabled {
            Some(name) => format!("resourcePacks:[\"vanilla\",\"file/{name}\"]\n"),
            None => "resourcePacks:[\"vanilla\"]\n".to_owned(),
        };
        env.put("../../options.txt", options.as_bytes());
        env.identifies(&[(b"one", "v1"), (b"two", "v2")]).await;

        let origins = env
            .petalfall
            .check_pack_updates("1.21.1")
            .await
            .unwrap()
            .origins;
        let seen: Vec<_> = origins
            .iter()
            .map(|o| {
                (
                    o.file_name.as_str(),
                    o.latest.as_ref().map(|v| v.version_id.as_str()),
                    o.keeps_current,
                )
            })
            .collect();
        let reported = |name: &'static str| {
            if name == expected {
                (name, Some("v3"), true)
            } else {
                (name, None, false)
            }
        };
        assert_eq!(
            seen,
            [reported("Pack-1.19.4.zip"), reported("Pack-1.20.1.zip")],
            "启用着：{enabled:?}"
        );

        let outcome = env.install_pack_into("1.21.1", "v3").await.unwrap();
        assert!(outcome.replaced.is_empty());
        assert_eq!(
            env.files("../../resourcepacks"),
            pairs(&[
                ("Pack-1.19.4.zip", "one"),
                ("Pack-1.20.1.zip", "two"),
                ("Pack-1.21.1.zip", "three")
            ])
        );
        assert_eq!(env.read("../../options.txt"), options);
    }
}

/// 回收站收不下旧文件时照实报错；重试接着做完，不再多下载一份。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_finishes_what_the_recycle_bin_refused() {
    let env = Updating::new(&[("v2", "Pack-2.zip", b"two"), ("v1", "Pack-1.zip", b"one")]).await;
    env.put("resourcepacks/Pack-1.zip", b"one");
    env.put("options.txt", b"resourcePacks:[\"file/Pack-1.zip\"]\n");

    let err = env
        .try_install(ResourceType::ResourcePack, None, "v2", Refuse, || Ok(()))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::Instance(petalfall_instance::Error::Recycle { path, .. }) if *path == env.at("resourcepacks/Pack-1.zip")),
        "实际：{err:?}"
    );

    let outcome = env.install(ResourceType::ResourcePack, None, "v2").await;
    assert_eq!(outcome.replaced, vec!["Pack-1.zip".to_owned()]);
    assert_eq!(outcome.active, Some(true));
    assert_eq!(env.files("resourcepacks"), pairs(&[("Pack-2.zip", "two")]));
    assert_eq!(env.trash(), pairs(&[("Pack-1.zip", "one")]));
    assert_eq!(
        env.read("options.txt"),
        "resourcePacks:[\"file/Pack-2.zip\"]\n"
    );
    let requests = env.server.received_requests().await.unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.url.path() == "/v2/Pack-2.zip")
            .count(),
        1
    );
}

#[test]
fn only_the_versions_in_use_are_outdated() {
    let names =
        |list: &[&str]| -> Vec<String> { list.iter().map(|name| (*name).to_owned()).collect() };
    let recognized = || names(&["3.zip", "2.zip", "1.zip"]);
    // 一个都没启用：换最新的那个。
    assert_eq!(
        outdated_packs(recognized(), &names(&["vanilla"]), false),
        names(&["3.zip"])
    );
    // 启用着的几个都换，放着没用的留下。
    assert_eq!(
        outdated_packs(recognized(), &names(&["1.zip", "2.zip"]), false),
        names(&["2.zip", "1.zip"])
    );
    // 同名的旧文件要换下来时，没启用的都留着。
    assert_eq!(outdated_packs(recognized(), &[], true), names(&[]));
    assert_eq!(
        outdated_packs(recognized(), &names(&["1.zip"]), true),
        names(&["1.zip"])
    );
}

/// 关闭隔离时资源落在 .minecraft 根下的同名目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_instance_uses_root_directories() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "rp1", "Faithful.zip", b"rp").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = petalfall(mc, IsolationPolicy::Disabled, &server.uri());
    let rp = petalfall
        .install_resource_alone(
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::ResourcePack,
                world: None,
            },
            Platform::Modrinth,
            "faithful",
            "rp1",
            None,
        )
        .await
        .unwrap();
    assert_eq!(rp.path, mc.join("resourcepacks/Faithful.zip"));
}

/// 数据包装进指定存档的 datapacks/；存档不存在、未指明存档、存档名越界都在触网前报错。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_pack_goes_into_the_named_world_and_bad_worlds_are_rejected() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "dp1", "terralith.zip", b"datapack").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    tokio::fs::create_dir_all(mc.join("versions/1.21.1/saves/新的世界"))
        .await
        .unwrap();
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri());
    let target = |world| ResourceTarget {
        version_id: "1.21.1",
        resource_type: ResourceType::DataPack,
        world,
    };

    let dp = petalfall
        .install_resource_alone(
            target(Some("新的世界")),
            Platform::Modrinth,
            "terralith",
            "dp1",
            None,
        )
        .await
        .unwrap();
    let expected = mc.join("versions/1.21.1/saves/新的世界/datapacks/terralith.zip");
    assert_eq!(dp.path, expected);
    assert_eq!(dp.world.as_deref(), Some("新的世界"));
    assert_eq!(tokio::fs::read(&expected).await.unwrap(), b"datapack");

    let missing = petalfall
        .install_resource_alone(
            target(Some("别的世界")),
            Platform::Modrinth,
            "terralith",
            "dp1",
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&missing, CoreError::WorldNotFound { world, .. } if world == "别的世界"),
        "实际：{missing:?}"
    );
    for bad in ["..", "a/b", "..\\x", ""] {
        let err = petalfall
            .install_resource_alone(
                target(Some(bad)),
                Platform::Modrinth,
                "terralith",
                "dp1",
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::InvalidResourceTarget(_)),
            "{bad:?}：{err:?}"
        );
    }
    let no_world = petalfall
        .install_resource_alone(target(None), Platform::Modrinth, "terralith", "dp1", None)
        .await
        .unwrap_err();
    assert!(matches!(no_world, CoreError::InvalidResourceTarget(_)));
    // 越界的存档名没有在实例目录之外造出任何东西。
    assert!(!mc.join("versions/1.21.1/a").exists());
}

/// 平台给的文件名带路径分隔符时拒收，什么都不写。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn platform_file_name_with_traversal_is_rejected() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "evil", "../../evil.zip", b"x").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri());
    let err = petalfall
        .install_resource_alone(
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::ResourcePack,
                world: None,
            },
            Platform::Modrinth,
            "p",
            "evil",
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::UnsafeFileName { file_name, .. } if file_name == "../../evil.zip"),
        "实际：{err:?}"
    );
    assert!(!mc.join("evil.zip").exists());
    assert!(!mc.join("versions/evil.zip").exists());
}

/// 平台给的文件名是 8.3 短名的形状时同样拒收：按它写下去可能落到同目录里短名恰好是它的已有文件上。
/// 目录里原有的文件不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn platform_file_name_shaped_like_a_short_name_is_rejected() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "alias", "FAITHF~1.ZIP", b"x").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let packs = mc.join("versions/1.21.1/resourcepacks");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.join("faithful-32x.zip"), b"old").unwrap();
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri());
    let err = petalfall
        .install_resource_alone(
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::ResourcePack,
                world: None,
            },
            Platform::Modrinth,
            "p",
            "alias",
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::UnsafeFileName { file_name, .. } if file_name == "FAITHF~1.ZIP"),
        "实际：{err:?}"
    );
    assert_eq!(
        std::fs::read(packs.join("faithful-32x.zip")).unwrap(),
        b"old"
    );
    let names: Vec<_> = std::fs::read_dir(&packs)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["faithful-32x.zip"]);
}

/// 另存到文件夹：同名的别的文件不覆盖，换成带序号的名字；已经存过的同一个文件不再下载，名字照旧。不碰游戏目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_file_keeps_other_files_and_reuses_the_same_one() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "m1", "sodium.jar", b"sodium").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().join(".minecraft");
    let folder = tmp.path().join("服务器 Mod");
    tokio::fs::create_dir_all(&folder).await.unwrap();
    tokio::fs::write(folder.join("sodium.jar"), b"player-patched")
        .await
        .unwrap();
    let petalfall = petalfall(&mc, IsolationPolicy::All, &server.uri());

    let saved = petalfall
        .save_platform_file(Platform::Modrinth, "sodium", "m1", &folder, None)
        .await
        .unwrap();
    assert_eq!(
        saved,
        SavedFile {
            file_name: "sodium (1).jar".into(),
            path: folder.join("sodium (1).jar"),
        }
    );
    assert_eq!(tokio::fs::read(&saved.path).await.unwrap(), b"sodium");
    assert_eq!(
        tokio::fs::read(folder.join("sodium.jar")).await.unwrap(),
        b"player-patched"
    );

    let again = petalfall
        .save_platform_file(Platform::Modrinth, "sodium", "m1", &folder, None)
        .await
        .unwrap();
    assert_eq!(again, saved);
    let downloads = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/sodium.jar")
        .count();
    assert_eq!(downloads, 1);
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(&folder).await.unwrap();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        names.push(entry.file_name().into_string().unwrap());
    }
    names.sort();
    assert_eq!(names, ["sodium (1).jar", "sodium.jar"]);
    assert!(!mc.exists());
}

/// Mod 也不行：直接下到 mods/ 会绕过 Mod 管理，同名 jar 被无备份地覆盖。目录里原有的文件不动。
#[tokio::test]
async fn modpack_plugin_and_mod_are_not_single_resources() {
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let mods = mc.join("versions/1.21.1/mods");
    tokio::fs::create_dir_all(&mods).await.unwrap();
    tokio::fs::write(mods.join("sodium.jar"), b"player-patched")
        .await
        .unwrap();
    let petalfall = petalfall(mc, IsolationPolicy::All, "http://127.0.0.1:9");
    for resource_type in [
        ResourceType::Modpack,
        ResourceType::Plugin,
        ResourceType::World,
        ResourceType::Mod,
    ] {
        let err = petalfall
            .install_resource_alone(
                ResourceTarget {
                    version_id: "1.21.1",
                    resource_type,
                    world: None,
                },
                Platform::Modrinth,
                "p",
                "v",
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::InvalidResourceTarget(_)),
            "{resource_type:?}：{err:?}"
        );
    }
    assert_eq!(
        tokio::fs::read(mods.join("sodium.jar")).await.unwrap(),
        b"player-patched"
    );
}

/// CurseForge 资源包没有下载地址、download-url 端点也拒绝时，报成需要手动下载：多问一次工程拼出网页链接，
/// 落点是这次安装的 resourcepacks/，哈希与大小照文件对象给；什么都不下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_blocked_resource_is_reported_with_its_page_and_landing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123/files/456"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 456, "modId": 123, "displayName": "Pack", "fileName": "pack.zip",
                "hashes": [{"value": "0f4a890d07402280686a518579fa9fa02309e315", "algo": 1}],
                "downloadUrl": null, "fileLength": 10, "fileFingerprint": 778
            }})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123/files/456/download-url"))
        .respond_with(ResponseTemplate::new(403))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 123, "name": "Pack", "slug": "pack", "summary": "", "classId": 12,
                "links": {"websiteUrl": "https://www.curseforge.com/minecraft/texture-packs/pack/"}
            }})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri()).with_curseforge_key("k");

    let err = petalfall
        .install_resource_alone(
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::ResourcePack,
                world: None,
            },
            Platform::CurseForge,
            "123",
            "456",
            None,
        )
        .await
        .unwrap_err();
    let CoreError::FileDistributionBlocked { files } = &err else {
        panic!("实际：{err:?}");
    };
    assert_eq!(
        files,
        &[BlockedFile {
            project_id: 123,
            file_id: 456,
            file_name: "pack.zip".into(),
            web_url: "https://www.curseforge.com/minecraft/texture-packs/pack/files/456".into(),
            destination: "resourcepacks/pack.zip".into(),
            sha1: Some("0f4a890d07402280686a518579fa9fa02309e315".into()),
            fingerprint: 778,
            size: Some(10),
        }]
    );
    assert_eq!(
        err.to_string(),
        "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：pack.zip"
    );
    assert!(!mc.join("versions/1.21.1/resourcepacks/pack.zip").exists());
    server.verify().await;
}

/// 受限资源包手动下载并认领之后再装一次：不再报受限，暂存位的副本复制进 resourcepacks/，覆盖同名旧文件，
/// 暂存位留着副本。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_resource_installs_from_the_claimed_copy() {
    let bytes: &[u8] = b"claimed-pack";
    let sha1: String = Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123/files/456"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 456, "modId": 123, "displayName": "Pack", "fileName": "pack.zip",
                "hashes": [{"value": sha1, "algo": 1}],
                "downloadUrl": null, "fileLength": bytes.len(), "fileFingerprint": 778
            }})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123/files/456/download-url"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 123, "name": "Pack", "slug": "pack", "summary": "", "classId": 12,
                "links": {"websiteUrl": "https://www.curseforge.com/minecraft/texture-packs/pack/"}
            }})),
        )
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri()).with_curseforge_key("k");
    let target = ResourceTarget {
        version_id: "1.21.1",
        resource_type: ResourceType::ResourcePack,
        world: None,
    };

    let err = petalfall
        .install_resource_alone(target, Platform::CurseForge, "123", "456", None)
        .await
        .unwrap_err();
    let CoreError::FileDistributionBlocked { files } = err else {
        panic!("没认领时应报受限：{err:?}");
    };
    let downloads = mc.join("Downloads");
    tokio::fs::create_dir_all(&downloads).await.unwrap();
    tokio::fs::write(downloads.join("pack (1).zip"), bytes)
        .await
        .unwrap();
    let report = petalfall
        .claim_blocked_files(&downloads, &files)
        .await
        .unwrap();
    assert!(report.missing.is_empty(), "{report:?}");
    let landing = mc.join("versions/1.21.1/resourcepacks");
    tokio::fs::create_dir_all(&landing).await.unwrap();
    tokio::fs::write(landing.join("pack.zip"), b"old")
        .await
        .unwrap();

    let outcome = petalfall
        .install_resource_alone(target, Platform::CurseForge, "123", "456", None)
        .await
        .unwrap();

    assert_eq!(outcome.file_name, "pack.zip");
    assert_eq!(outcome.path, landing.join("pack.zip"));
    assert_eq!(outcome.platform, Platform::CurseForge);
    assert_eq!(tokio::fs::read(&outcome.path).await.unwrap(), bytes);
    let mut names: Vec<String> = Vec::new();
    let mut entries = tokio::fs::read_dir(&landing).await.unwrap();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    assert_eq!(names, vec!["pack.zip"]);
    assert!(
        petalfall
            .blocked_claims_dir()
            .join("curseforge-456/pack.zip")
            .is_file()
    );
}

/// 文件对象自带地址与 download-url 端点兜底出来的 CurseForge 任务挂 CurseForge 凭据，Modrinth 的任务
/// 不挂（按文件编号拼出来的地址也不挂，见后面拼地址的用例）。数据包的落点写法带上存档。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_tasks_carry_the_download_credential_and_modrinth_tasks_do_not() {
    let server = MockServer::start().await;
    let uri = server.uri();
    mount_modrinth_version(&server, "rp1", "Faithful.zip", b"rp").await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/7/files/70"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 70, "modId": 7, "displayName": "d", "fileName": "direct.zip",
                "downloadUrl": format!("{uri}/cdn/direct.zip"), "fileLength": 2
            }})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/8/files/80"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 80, "modId": 8, "displayName": "f", "fileName": "fallback.zip",
                "downloadUrl": null, "fileLength": 3
            }})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/8/files/80/download-url"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"data": format!("{uri}/cdn/fallback.zip")})),
        )
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall(tmp.path(), IsolationPolicy::All, &uri).with_curseforge_key("k");
    let dir = tmp.path().join("rp");

    let (_, modrinth) = petalfall
        .platform_file_task(Platform::Modrinth, "faithful", "rp1", &dir, "resourcepacks")
        .await
        .unwrap();
    assert!(modrinth.credential.is_none());
    for (project, file, url) in [
        ("7", "70", format!("{uri}/cdn/direct.zip")),
        ("8", "80", format!("{uri}/cdn/fallback.zip")),
    ] {
        let (_, task) = petalfall
            .platform_file_task(Platform::CurseForge, project, file, &dir, "resourcepacks")
            .await
            .unwrap();
        assert_eq!(task.url, url);
        let credential = task.credential.as_ref().expect("CurseForge 任务应带凭据");
        assert_eq!(
            credential.realm(),
            petalfall_download::CredentialRealm::CurseForge
        );
        assert_eq!(credential.header_name().as_str(), "x-api-key");
    }
    assert_eq!(
        join_landing("saves/新的世界/datapacks", "a.zip"),
        "saves/新的世界/datapacks/a.zip"
    );
    assert_eq!(join_landing("", "a.zip"), "a.zip");
}

// ---- 拿不到下载地址时按设置拼出 CDN 地址 ----

fn derived_path(file_id: u32, file_name: &str) -> String {
    format!("/files/{}/{}/{file_name}", file_id / 1000, file_id % 1000)
}

/// 作者关掉第三方分发的一个 CurseForge 资源包。编号随机且不小于 1000（拼得出 CDN 地址），内容随机、
/// 长度从 1 字节起。
struct Restricted {
    file_id: u32,
    bytes: Vec<u8>,
    /// 按编号与文件名拼出的 CDN 路径。
    cdn_path: String,
}

impl Restricted {
    fn new() -> Self {
        let file_id = fastrand::u32(1000..);
        let mut bytes = vec![0u8; fastrand::usize(1..=4096)];
        fastrand::fill(&mut bytes);
        Self {
            file_id,
            bytes,
            cdn_path: derived_path(file_id, "pack.zip"),
        }
    }

    fn version_id(&self) -> String {
        self.file_id.to_string()
    }

    /// 报受限时该给出的那一条：与设置无关。
    fn blocked(&self) -> BlockedFile {
        BlockedFile {
            project_id: 123,
            file_id: self.file_id,
            file_name: "pack.zip".into(),
            web_url: format!(
                "https://www.curseforge.com/minecraft/texture-packs/pack/files/{}",
                self.file_id
            ),
            destination: "resourcepacks/pack.zip".into(),
            sha1: Some(sha1_hex(&self.bytes)),
            fingerprint: 778,
            size: Some(self.bytes.len() as u64),
        }
    }
}

const PACK: ResourceTarget<'static> = ResourceTarget {
    version_id: "1.21.1",
    resource_type: ResourceType::ResourcePack,
    world: None,
};

/// 文件对象不给地址、download-url 端点 403，工程给网页链接（报受限时拼链接用）。
async fn mount_restricted(server: &MockServer, file: &Restricted) {
    Mock::given(method("GET"))
        .and(path(format!("/v1/mods/123/files/{}", file.file_id)))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": file.file_id, "modId": 123, "displayName": "Pack", "fileName": "pack.zip",
                "hashes": [{"value": sha1_hex(&file.bytes), "algo": 1}],
                "downloadUrl": null, "fileLength": file.bytes.len(), "fileFingerprint": 778
            }})),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/v1/mods/123/files/{}/download-url",
            file.file_id
        )))
        .respond_with(ResponseTemplate::new(403))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/123"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                "id": 123, "name": "Pack", "slug": "pack", "summary": "", "classId": 12,
                "links": {"websiteUrl": "https://www.curseforge.com/minecraft/texture-packs/pack/"}
            }})),
        )
        .mount(server)
        .await;
}

/// 拼出的地址上的探测（HEAD，回 `head`）与下载（GET，回文件内容），各该收到多少次。
async fn mount_derived(
    server: &MockServer,
    file: &Restricted,
    head: u16,
    heads: impl Into<wiremock::Times>,
    gets: u64,
) {
    Mock::given(method("HEAD"))
        .and(path(file.cdn_path.as_str()))
        .respond_with(ResponseTemplate::new(head))
        .expect(heads)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(file.cdn_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(file.bytes.clone()))
        .expect(gets)
        .mount(server)
        .await;
}

/// CurseForge API 与拼地址用的 CDN 根都指到 `server`。凭据作用域也指到它：任务误挂了凭据，x-api-key
/// 就会真的发到拼出的地址上，测试才抓得到。
fn restricted_petalfall(mc: &Path, server: &MockServer, enabled: bool) -> Petalfall {
    let port = server.address().port();
    let mut petalfall = petalfall(mc, IsolationPolicy::All, &server.uri())
        .with_curseforge_key("k")
        .with_curseforge_cdn_scope(petalfall_download::CredentialScope::new(
            [format!("127.0.0.1:{port}")],
            false,
        ))
        .with_curseforge_cdn_base(server.uri());
    petalfall.set_download_restricted_curseforge_files(enabled);
    petalfall
}

/// 拼出的地址收到的请求，按到达顺序：方法，以及带没带 x-api-key。
async fn derived_requests(server: &MockServer, file: &Restricted) -> Vec<(String, bool)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == file.cdn_path)
        .map(|request| {
            (
                request.method.as_str().to_owned(),
                request.headers.contains_key("x-api-key"),
            )
        })
        .collect()
}

/// 设置关着：照旧报受限，清单照文件对象给；拼出的地址既没被探测也没被下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restricted_resource_with_the_setting_off_never_touches_the_derived_url() {
    let server = MockServer::start().await;
    let file = Restricted::new();
    mount_restricted(&server, &file).await;
    mount_derived(&server, &file, 200, 0, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = restricted_petalfall(mc, &server, false);

    let err = petalfall
        .install_resource_alone(PACK, Platform::CurseForge, "123", &file.version_id(), None)
        .await
        .unwrap_err();

    let CoreError::FileDistributionBlocked { files } = &err else {
        panic!("实际：{err:?}");
    };
    assert_eq!(files, &[file.blocked()]);
    assert!(!mc.join("versions/1.21.1/resourcepacks/pack.zip").exists());
    server.verify().await;
    assert_eq!(
        derived_requests(&server, &file).await,
        Vec::<(String, bool)>::new()
    );
}

/// 设置开着、探测 200：不报受限，按拼出的地址下到 resourcepacks/，内容与平台一致（大小与 sha1 照文件
/// 对象校验）。凭据作用域覆盖这个地址，下载那一跳仍不带 x-api-key：拼出的地址不挂凭据。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restricted_resource_with_the_setting_on_downloads_from_the_derived_url_without_the_key() {
    let server = MockServer::start().await;
    let file = Restricted::new();
    mount_restricted(&server, &file).await;
    mount_derived(&server, &file, 200, 1, 1).await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = restricted_petalfall(mc, &server, true);

    let outcome = petalfall
        .install_resource_alone(PACK, Platform::CurseForge, "123", &file.version_id(), None)
        .await
        .unwrap();

    let expected = mc.join("versions/1.21.1/resourcepacks/pack.zip");
    assert_eq!(outcome.file_name, "pack.zip");
    assert_eq!(outcome.path, expected);
    assert_eq!(outcome.platform, Platform::CurseForge);
    assert_eq!(tokio::fs::read(&expected).await.unwrap(), file.bytes);
    server.verify().await;
    assert_eq!(
        derived_requests(&server, &file).await,
        vec![("HEAD".to_owned(), false), ("GET".to_owned(), false)]
    );
}

/// 拼出的地址建的任务带上文件对象里的大小与 sha1，下载后照样校验；凭据不挂。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn derived_task_keeps_the_size_and_sha1_but_not_the_credential() {
    let server = MockServer::start().await;
    let file = Restricted::new();
    mount_restricted(&server, &file).await;
    mount_derived(&server, &file, 200, 1, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = restricted_petalfall(tmp.path(), &server, true);
    let dir = tmp.path().join("rp");

    let (file_name, task) = petalfall
        .platform_file_task(
            Platform::CurseForge,
            "123",
            &file.version_id(),
            &dir,
            "resourcepacks",
        )
        .await
        .unwrap();

    assert_eq!(file_name, "pack.zip");
    assert_eq!(
        task,
        DownloadTask {
            url: format!("{}{}", server.uri(), file.cdn_path),
            dest: dir.join("pack.zip"),
            sha1: Some(sha1_hex(&file.bytes)),
            sha256: None,
            md5: None,
            size: Some(file.bytes.len() as u64),
            credential: None,
            host_policy: None,
            size_limit: None,
            tail_retry: true,
            one_try_per_source: false,
        }
    );
    server.verify().await;
}

/// 设置开着、探测回 404 或 410：仍报受限，清单与设置关着时一字不差；拼出的地址只被探测、没被下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restricted_resource_the_cdn_refuses_is_still_reported_blocked() {
    for status in [404u16, 410] {
        let server = MockServer::start().await;
        let file = Restricted::new();
        mount_restricted(&server, &file).await;
        mount_derived(&server, &file, status, 1, 0).await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.21.1").await;
        let mut petalfall = restricted_petalfall(mc, &server, false);
        let off = petalfall
            .install_resource_alone(PACK, Platform::CurseForge, "123", &file.version_id(), None)
            .await
            .unwrap_err();
        petalfall.set_download_restricted_curseforge_files(true);

        let on = petalfall
            .install_resource_alone(PACK, Platform::CurseForge, "123", &file.version_id(), None)
            .await
            .unwrap_err();

        let (
            CoreError::FileDistributionBlocked { files: off_files },
            CoreError::FileDistributionBlocked { files: on_files },
        ) = (&off, &on)
        else {
            panic!("{status}：关着 {off:?}，开着 {on:?}");
        };
        assert_eq!(on_files, off_files, "{status}");
        assert_eq!(on_files, &[file.blocked()], "{status}");
        assert_eq!(
            on.to_string(),
            "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：pack.zip",
            "{status}"
        );
        assert!(
            !mc.join("versions/1.21.1/resourcepacks/pack.zip").exists(),
            "{status}"
        );
        server.verify().await;
        assert_eq!(
            derived_requests(&server, &file).await,
            vec![("HEAD".to_owned(), false)],
            "{status}"
        );
    }
}

/// 设置开着、探测回 500：报探测的错而不是受限（一次网络抖动不该把能自动下的文件推给用户手动下），
/// 什么都不下载。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restricted_resource_probe_failure_is_an_error_not_blocked() {
    let server = MockServer::start().await;
    let file = Restricted::new();
    mount_restricted(&server, &file).await;
    mount_derived(&server, &file, 500, 1.., 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let petalfall = restricted_petalfall(mc, &server, true);

    let err = petalfall
        .install_resource_alone(PACK, Platform::CurseForge, "123", &file.version_id(), None)
        .await
        .unwrap_err();

    let derived = format!("{}{}", server.uri(), file.cdn_path);
    assert!(
        matches!(
            &err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { url, status: 500 })
                if url == &derived
        ),
        "实际：{err:?}"
    );
    assert!(!mc.join("versions/1.21.1/resourcepacks/pack.zip").exists());
    server.verify().await;
}

/// 认领过副本之后打开设置、拼出的地址能下：按地址下载，不用认领的副本（阶段是「开始下载」而不是
/// 「使用手动下载的」，拼出的地址被 GET 了一次）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn derived_download_comes_before_the_claimed_copy() {
    let server = MockServer::start().await;
    let file = Restricted::new();
    mount_restricted(&server, &file).await;
    mount_derived(&server, &file, 200, 1, 1).await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    let mut petalfall = restricted_petalfall(mc, &server, false);
    let err = petalfall
        .install_resource_alone(PACK, Platform::CurseForge, "123", &file.version_id(), None)
        .await
        .unwrap_err();
    let CoreError::FileDistributionBlocked { files } = err else {
        panic!("设置关着、没认领时应报受限：{err:?}");
    };
    let downloads = mc.join("Downloads");
    tokio::fs::create_dir_all(&downloads).await.unwrap();
    tokio::fs::write(downloads.join("pack (1).zip"), &file.bytes)
        .await
        .unwrap();
    let report = petalfall
        .claim_blocked_files(&downloads, &files)
        .await
        .unwrap();
    assert!(report.missing.is_empty(), "{report:?}");
    petalfall.set_download_restricted_curseforge_files(true);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    let outcome = petalfall
        .install_resource_alone(
            PACK,
            Platform::CurseForge,
            "123",
            &file.version_id(),
            Some(&tx),
        )
        .await
        .unwrap();

    let mut stages = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let CoreEvent::Stage(stage) = event {
            stages.push(stage);
        }
    }
    assert!(
        stages.iter().any(|stage| stage == "开始下载 pack.zip"),
        "{stages:?}"
    );
    assert!(
        !stages
            .iter()
            .any(|stage| stage.starts_with("使用手动下载的")),
        "{stages:?}"
    );
    assert_eq!(
        outcome.path,
        mc.join("versions/1.21.1/resourcepacks/pack.zip")
    );
    assert_eq!(tokio::fs::read(&outcome.path).await.unwrap(), file.bytes);
    server.verify().await;
    assert_eq!(
        derived_requests(&server, &file).await,
        vec![("HEAD".to_owned(), false), ("GET".to_owned(), false)]
    );
}

// ---- curseforge_fallback_url ----

/// 直接对着 `server` 的客户端：API 与拼地址用的 CDN 根都指到它。最多试两次且几乎不等，探测出错的用例
/// 不必等满默认退避。
fn fallback_client(server: &MockServer, mc: &Path) -> CurseForgeClient {
    petalfall(mc, IsolationPolicy::All, &server.uri())
        .with_curseforge_key("k")
        .with_curseforge_cdn_base(server.uri())
        .curseforge_client()
        .unwrap()
        .with_retry(petalfall_base::retry::RetryPolicy {
            max_attempts: 2,
            initial_delay: std::time::Duration::from_millis(1),
            max_delay: std::time::Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        })
}

/// download-url 端点对 `file_id` 回 `response`，且只该被问一次。
async fn mount_endpoint(server: &MockServer, file_id: u32, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(format!("/v1/mods/123/files/{file_id}/download-url")))
        .respond_with(response)
        .expect(1)
        .mount(server)
        .await;
}

/// `server` 收到的 HEAD（探测）请求路径。
async fn probes(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.method.as_str() == "HEAD")
        .map(|request| request.url.path().to_owned())
        .collect()
}

/// 端点给了地址就用它，标成 Endpoint；设置开不开都不拼地址、不探测。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_takes_the_endpoint_url_first() {
    for derive in [false, true] {
        let server = MockServer::start().await;
        let file_id = fastrand::u32(1000..);
        let given = format!("{}/endpoint/pack.zip", server.uri());
        mount_endpoint(
            &server,
            file_id,
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": given})),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let client = fallback_client(&server, tmp.path());

        let got = curseforge_fallback_url(&client, 123, file_id, "pack.zip", derive)
            .await
            .unwrap();

        assert_eq!(got, Some(FallbackUrl::Endpoint(given)), "{derive}");
        assert_eq!(probes(&server).await, Vec::<String>::new(), "{derive}");
        server.verify().await;
    }
}

/// 端点 403 而设置关着：返回 None，拼出的地址一次都没被请求。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_with_the_setting_off_stops_at_the_endpoint() {
    let server = MockServer::start().await;
    let file_id = fastrand::u32(1000..);
    mount_endpoint(&server, file_id, ResponseTemplate::new(403)).await;
    Mock::given(path(derived_path(file_id, "pack.zip")))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let client = fallback_client(&server, tmp.path());

    let got = curseforge_fallback_url(&client, 123, file_id, "pack.zip", false)
        .await
        .unwrap();

    assert_eq!(got, None);
    assert_eq!(probes(&server).await, Vec::<String>::new());
    server.verify().await;
}

/// 端点拒绝（403、404、空串）而设置开着、探测 200：返回 Derived，地址以注入的 CDN 根开头，路径按编号
/// 整除 1000 与余数分两段。编号取 1000（余数为 0 的下界）与随机值。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_derives_and_probes_when_the_endpoint_refuses() {
    let refusals: [fn() -> ResponseTemplate; 3] = [
        || ResponseTemplate::new(403),
        || ResponseTemplate::new(404),
        || ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": ""})),
    ];
    for (case, refusal) in refusals.into_iter().enumerate() {
        for file_id in [1000, fastrand::u32(1000..)] {
            let server = MockServer::start().await;
            mount_endpoint(&server, file_id, refusal()).await;
            let cdn_path = derived_path(file_id, "pack.zip");
            Mock::given(method("HEAD"))
                .and(path(cdn_path.as_str()))
                .respond_with(ResponseTemplate::new(200))
                .expect(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let client = fallback_client(&server, tmp.path());

            let got = curseforge_fallback_url(&client, 123, file_id, "pack.zip", true)
                .await
                .unwrap();

            let Some(FallbackUrl::Derived(url)) = got else {
                panic!("第 {case} 种拒绝、编号 {file_id}：{got:?}");
            };
            assert!(
                url.starts_with(&format!("{}/files/", server.uri())),
                "{url}"
            );
            assert_eq!(url, format!("{}{cdn_path}", server.uri()));
            server.verify().await;
        }
    }
    assert_eq!(derived_path(1000, "a.jar"), "/files/1/0/a.jar");
}

/// 探测经 302 落到别的路径（线上 edge.forgecdn.net 跳到 mediafilez.forgecdn.net）：Derived 装的是跳转终点，
/// 之后的下载与范围读取都对它发，不再碰对带 Range 的请求回 404 的拼出地址。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_carries_the_redirect_target_of_the_probe() {
    let server = MockServer::start().await;
    let file_id = fastrand::u32(1000..);
    mount_endpoint(&server, file_id, ResponseTemplate::new(403)).await;
    let cdn_path = derived_path(file_id, "pack.zip");
    let media = format!("/mediafilez{cdn_path}");
    Mock::given(method("HEAD"))
        .and(path(cdn_path.as_str()))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}{media}", server.uri()).as_str()),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(media.as_str()))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let client = fallback_client(&server, tmp.path());

    let got = curseforge_fallback_url(&client, 123, file_id, "pack.zip", true)
        .await
        .unwrap();

    assert_eq!(
        got,
        Some(FallbackUrl::Derived(format!("{}{media}", server.uri())))
    );
    assert_eq!(probes(&server).await, vec![cdn_path, media]);
    server.verify().await;
}

/// 探测回 401、403、404、410：CDN 不给，返回 None 而不是报错。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_is_none_when_the_probe_says_no() {
    for status in [401u16, 403, 404, 410] {
        let server = MockServer::start().await;
        let file_id = fastrand::u32(1000..);
        mount_endpoint(&server, file_id, ResponseTemplate::new(403)).await;
        Mock::given(method("HEAD"))
            .and(path(derived_path(file_id, "pack.zip")))
            .respond_with(ResponseTemplate::new(status))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let client = fallback_client(&server, tmp.path());

        let got = curseforge_fallback_url(&client, 123, file_id, "pack.zip", true)
            .await
            .unwrap();

        assert_eq!(got, None, "{status}");
        server.verify().await;
    }
}

/// 探测回 500：报错，错里是拼出的地址与状态码，不当成「不能下」。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_probe_failure_is_an_error() {
    let server = MockServer::start().await;
    let file_id = fastrand::u32(1000..);
    mount_endpoint(&server, file_id, ResponseTemplate::new(403)).await;
    let cdn_path = derived_path(file_id, "pack.zip");
    Mock::given(method("HEAD"))
        .and(path(cdn_path.as_str()))
        .respond_with(ResponseTemplate::new(500))
        .expect(1..)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let client = fallback_client(&server, tmp.path());

    let err = curseforge_fallback_url(&client, 123, file_id, "pack.zip", true)
        .await
        .unwrap_err();

    let derived = format!("{}{cdn_path}", server.uri());
    assert!(
        matches!(
            &err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { url, status: 500 })
                if url == &derived
        ),
        "实际：{err:?}"
    );
    server.verify().await;
}

/// 拼不出地址（文件名带路径分隔符或是 `..`，编号小于 1000）：返回 None，不发探测。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_url_is_none_without_probing_when_nothing_can_be_derived() {
    for (file_id, file_name) in [
        (fastrand::u32(1000..), "mods/pack.zip"),
        (fastrand::u32(1000..), "mods\\pack.zip"),
        (fastrand::u32(1000..), ".."),
        (999, "pack.zip"),
    ] {
        let server = MockServer::start().await;
        mount_endpoint(&server, file_id, ResponseTemplate::new(403)).await;
        let tmp = tempfile::tempdir().unwrap();
        let client = fallback_client(&server, tmp.path());

        let got = curseforge_fallback_url(&client, 123, file_id, file_name, true)
            .await
            .unwrap();

        assert_eq!(got, None, "{file_id} {file_name:?}");
        assert_eq!(
            probes(&server).await,
            Vec::<String>::new(),
            "{file_id} {file_name:?}"
        );
        server.verify().await;
    }
}

#[test]
fn safe_file_names_exclude_traversal_separators_and_trailing_dots() {
    for ok in ["sodium-0.6.jar", "新的世界", "My World (2)", ".hidden"] {
        assert!(is_safe_file_name(ok), "{ok}");
    }
    for bad in ["", ".", "..", "a/b", "a\\b", "C:x", "x.", "x ", "a\u{0}b"] {
        assert!(!is_safe_file_name(bad), "{bad:?}");
    }
}

/// 平台给的文件名另拒 8.3 短名的形状，形状对上的真实长文件名（`foo~1.jar`）同样拒收，这是代价；带「~」而
/// 形状不对的照收。存档名、版本 id 走的 is_safe_file_name 不受影响。
#[test]
fn platform_file_names_also_refuse_dos_short_name_shapes() {
    for alias in [
        "SODIUM~1.JAR",
        "sodium~1.jar",
        "foo~1.jar",
        "资源包~2.zip",
        "~WEEKE~1.JSO",
        "LONGFI~12",
    ] {
        assert!(!is_safe_platform_file_name(alias), "{alias}");
        assert!(is_safe_file_name(alias), "{alias}");
    }
    for plain in [
        "sodium-0.6.jar",
        "~backup.jar",
        "a~b.jar",
        "abcdefg~1.jar",
        "notes~draft~2026.txt",
        "foo~.jar",
        "foo~1a.jar",
    ] {
        assert!(is_safe_platform_file_name(plain), "{plain}");
    }
    assert!(!is_safe_platform_file_name("../evil.jar"));
}

/// 记号比这一版新或读不懂时，资源在定位目录、取平台文件之前就被挡下：带出记号的结论与游戏目录，游戏
/// 目录里一个文件都没被改、被碰或多出来，平台一个请求都没收到。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_resource_refuses_a_rejected_game_dir_before_asking_the_platform() {
    let server = MockServer::start().await;
    mount_modrinth_version(&server, "rp1", "Faithful.zip", b"resource-pack").await;
    mount_modrinth_version(&server, "dp1", "terralith.zip", b"datapack").await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path();
    put_version(mc, "1.21.1").await;
    tokio::fs::create_dir_all(mc.join("versions/1.21.1/saves/新的世界"))
        .await
        .unwrap();
    let petalfall = petalfall(mc, IsolationPolicy::All, &server.uri());
    let game = petalfall.game_dir().to_path_buf();
    // 关卡缺席时两项都装得上：资源包进 resourcepacks/，数据包进那个存档的 datapacks/。
    let installs = [
        (
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::ResourcePack,
                world: None,
            },
            "rp1",
        ),
        (
            ResourceTarget {
                version_id: "1.21.1",
                resource_type: ResourceType::DataPack,
                world: Some("新的世界"),
            },
            "dp1",
        ),
    ];

    write_stamp(&game, NEWER_STAMP);
    let before = disk_state(&game);
    for (target, file_version_id) in installs {
        let install = petalfall.install_resource_alone(
            target,
            Platform::Modrinth,
            "p",
            file_version_id,
            None,
        );
        match with_fixture(own_format(2), install).await.unwrap_err() {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } => {
                assert_eq!(path, game, "{target:?}");
                assert_eq!((found, supported), (3, 2), "{target:?}");
                assert_eq!(written_by.as_deref(), Some(NEWER_WRITER), "{target:?}");
            }
            other => panic!("{target:?} 应报游戏目录太新，实际是 {other:?}"),
        }
        assert_eq!(disk_state(&game), before, "{target:?}");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "{target:?}"
        );
    }

    // 读不懂与号是多少无关：不换本版号，走生产的这条路。
    let unreadable = r#"{"data_format":"3"}"#;
    write_stamp(&game, unreadable);
    let expected = match parse_stamp(StampFile::Contents(unreadable.as_bytes())) {
        StampRead::Unreadable { reason } => reason,
        other => panic!("夹具应当读不懂，实际是 {other:?}"),
    };
    let before = disk_state(&game);
    for (target, file_version_id) in installs {
        match petalfall
            .install_resource_alone(target, Platform::Modrinth, "p", file_version_id, None)
            .await
            .unwrap_err()
        {
            CoreError::DataFormatUnreadable { path, reason } => {
                assert_eq!(path, game, "{target:?}");
                assert_eq!(reason, expected, "{target:?}");
            }
            other => panic!("{target:?} 应报记号读不懂，实际是 {other:?}"),
        }
        assert_eq!(disk_state(&game), before, "{target:?}");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "{target:?}"
        );
    }
}
