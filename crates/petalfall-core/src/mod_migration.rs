//! 升级游戏版本前逐个 Mod 的迁移预检：每个已装的 Mod 在目标游戏版本与加载器上该保持、更新到哪个版本，还是
//! 没有可用的版本、无法识别或查询失败。只联网读平台的版本列表，不写盘。

use std::sync::Arc;

use petalfall_base::error_with_causes;
use petalfall_instance::discover_versions;
use petalfall_modplatform::ModVersionInfo;

use crate::compat::{Compatibility, classify, is_optifine_jar};
use crate::deps::{InstanceFacts, pick_latest_compatible, project_gone};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::install::LoaderChoice;
use crate::instance_install::InstanceRequest;
use crate::instance_upgrade::current_install_spec;
use crate::modfs::{NETWORK_CONCURRENCY, bounded_map};
use crate::mods::{InstanceMod, ModSource};
use crate::modversions::ModVersionList;

/// 升级的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeTarget {
    pub mc_version: String,
    pub loader: Option<LoaderChoice>,
    /// Fabric / Quilt 缺省取推荐版；Forge / NeoForge 必须给出（同 [`InstanceRequest::validate`]）。
    pub loader_version: Option<String>,
}

impl UpgradeTarget {
    /// 交给安装的请求，`use_template` 为 false（实例里已有玩家自己的设置）。
    pub fn request(&self) -> InstanceRequest {
        InstanceRequest {
            mc_version: self.mc_version.clone(),
            loader: self.loader,
            loader_version: self.loader_version.clone(),
            use_template: false,
            optifine: None,
        }
    }
}

/// 一个 Mod 迁到目标上的结论。
// 一次预检每个 Mod 一条，随即转给前端，不值得为体积差把版本装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum ModMigration {
    /// 已装的版本在目标上照样能用，不动：它就在按目标筛出的版本列表里，或者目标只换了加载器版本。
    Keep,
    /// 更新到 `to`。`unverified`：`compat::classify(to, 目标版本, 目标加载器)` 不是 `Match`。
    Migrate {
        to: ModVersionInfo,
        unverified: bool,
    },
    /// 平台上没有能在目标上用的版本；工程已下架（`deps::project_gone`）、目标是原版也算。换了游戏版本时，mods 里的
    /// OptiFine（[`ModMigrationItem::optifine`]）同样算：它只能在自己那个游戏版本上运行，要另装适用于目标版本的那一版。
    Unadapted,
    /// 卷宗里没有来源（手动放进来、未识别），查不了。
    Unidentified,
    /// 没查出结果。
    LookupFailed { reason: LookupFailure },
}

/// 一个 Mod 没查出结果的原因。
#[derive(Debug)]
pub enum LookupFailure {
    /// 版本列表被截断，读到的部分里按目标没挑出版本。页外可能就有适配的版本，判成「未适配」会让玩家白白停用它。
    Truncated,
    /// 查询报错：网络、CurseForge 未配置 key 等。
    Error(CoreError),
}

/// 预检里的一行。
#[derive(Debug)]
pub struct ModMigrationItem {
    /// 磁盘文件名（停用的带 `.disabled`），与 `list_mods` 同一口径。
    pub file_name: String,
    pub enabled: bool,
    /// 卷宗里的工程标题；没有时取 jar 元数据里的名字；都没有为 None。
    pub title: Option<String>,
    pub source: Option<ModSource>,
    /// 这个 jar 是 OptiFine 本身（与 Forge、NeoForge 一起安装的、手动放进来的，见 [`is_optifine_jar`]）。OptiFine 不在
    /// Modrinth 与 CurseForge 上分发，只认没有来源的。
    pub optifine: bool,
    pub migration: ModMigration,
}

impl Petalfall {
    /// 逐个 Mod 查目标上的版本，联网、不写盘。按 `file_name` 排序返回。并发上限沿用 `NETWORK_CONCURRENCY`。
    /// 单个 Mod 查不到不让整次失败（记成 `LookupFailed`）；读不了 mods 目录或卷宗才报错。
    pub async fn plan_mod_migration(
        &self,
        id: &str,
        target: &UpgradeTarget,
    ) -> Result<Vec<ModMigrationItem>> {
        let installed = self.list_mods(id).await?;
        // 当前装的是什么与预检判「目标与当前相同」取自同一处：叠在改过名的基底上的实例，游戏版本要沿继承链认。
        let scan = discover_versions(self.game_dir()).await?;
        let current = current_install_spec(&scan, id).ok();
        let same_game = current
            .as_ref()
            .is_some_and(|current| current.mc_version == target.mc_version);
        let only_loader_version = same_game
            && current.as_ref().is_some_and(|current| {
                current.loader.as_deref() == target.loader.map(|choice| choice.key())
            });
        let mut tagged = Vec::with_capacity(installed.len());
        for item in installed {
            let optifine = item.source.is_none() && is_optifine_jar(&item.installed).await?;
            tagged.push((item, optifine));
        }
        let mut items = match target.loader {
            // 游戏版本与加载器种类都没变，已装的 Mod 就是在这上面跑着的，全部保持。不按平台的版本列表判：经
            // Connector 运行的 Fabric Mod 没有原生构建，平台上只标了相近游戏版本的 Mod 也筛不出来，都会判成
            // 未适配、默认停用。
            Some(_) if only_loader_version => tagged
                .into_iter()
                .map(|(item, optifine)| migration_item(item, optifine, ModMigration::Keep))
                .collect(),
            // 原版跑不了任何 Mod，有来源的一律未适配，不必问平台。
            None => tagged
                .into_iter()
                .map(|(item, optifine)| {
                    let migration = match item.source {
                        Some(_) => ModMigration::Unadapted,
                        None => unsourced(optifine, same_game),
                    };
                    migration_item(item, optifine, migration)
                })
                .collect(),
            Some(loader) => {
                let facts = Arc::new(InstanceFacts::for_target(&target.mc_version, Some(loader)));
                let petalfall = self.clone();
                let mc_version = target.mc_version.clone();
                // 单个 Mod 的查询错误在闭包里已收成 LookupFailed：bounded_map 遇到第一个 Err 就丢掉整批。
                bounded_map(tagged, NETWORK_CONCURRENCY, move |(item, optifine)| {
                    let petalfall = petalfall.clone();
                    let facts = Arc::clone(&facts);
                    let mc_version = mc_version.clone();
                    async move {
                        let migration = match &item.source {
                            None => unsourced(optifine, same_game),
                            Some(source) => {
                                petalfall
                                    .migration_on_target(source, &mc_version, loader, &facts)
                                    .await
                            }
                        };
                        Ok(migration_item(item, optifine, migration))
                    }
                })
                .await?
            }
        };
        items.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        Ok(items)
    }

    /// 一个有来源的 Mod 在目标上的结论。版本列表按目标的游戏版本与能跑的加载器下推过滤。
    async fn migration_on_target(
        &self,
        source: &ModSource,
        mc_version: &str,
        loader: LoaderChoice,
        facts: &InstanceFacts,
    ) -> ModMigration {
        let listed = self
            .mod_version_list(
                source.platform,
                &source.project_id,
                &[mc_version.to_owned()],
                facts.filter_loaders(),
            )
            .await;
        match listed {
            Ok(list) => conclude(list, &source.version_id, mc_version, loader, facts),
            Err(err) if project_gone(&err) => ModMigration::Unadapted,
            Err(err) => {
                tracing::warn!(
                    platform = source.platform.display_name(),
                    project_id = %source.project_id,
                    error = %error_with_causes(&err),
                    "迁移预检查询版本列表失败"
                );
                ModMigration::LookupFailed {
                    reason: LookupFailure::Error(err),
                }
            }
        }
    }
}

/// 按目标筛过的版本列表定结论：当前版本在列表里就不动；否则挑适配目标的最新版本。
fn conclude(
    list: ModVersionList,
    current_version_id: &str,
    mc_version: &str,
    loader: LoaderChoice,
    facts: &InstanceFacts,
) -> ModMigration {
    if list
        .versions
        .iter()
        .any(|version| version.version_id == current_version_id)
    {
        return ModMigration::Keep;
    }
    let truncated = list.truncated;
    match pick_latest_compatible(list.versions, facts) {
        Some(to) => {
            let verified = matches!(
                classify(&to, Some(mc_version), &[loader.key().to_owned()]),
                Compatibility::Match
            );
            ModMigration::Migrate {
                to,
                unverified: !verified,
            }
        }
        None if truncated => ModMigration::LookupFailed {
            reason: LookupFailure::Truncated,
        },
        None => ModMigration::Unadapted,
    }
}

/// 没有来源的 Mod 查不了平台，无法识别。OptiFine 例外：它只能在自己那个游戏版本上运行，换了游戏版本时照旧启用多半一启动
/// 就崩，判未适配、默认停用；游戏版本没变时照常无法识别、默认保留。
fn unsourced(optifine: bool, same_game: bool) -> ModMigration {
    if optifine && !same_game {
        ModMigration::Unadapted
    } else {
        ModMigration::Unidentified
    }
}

fn migration_item(item: InstanceMod, optifine: bool, migration: ModMigration) -> ModMigrationItem {
    let title = item
        .source
        .as_ref()
        .and_then(|source| source.title.clone())
        .or_else(|| {
            item.installed
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.name.clone())
        });
    ModMigrationItem {
        file_name: item.installed.file_name,
        enabled: item.installed.enabled,
        title,
        source: item.source,
        optifine,
        migration,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use crate::config::PetalfallConfig;
    use crate::ledger::{Ledger, LedgerEntry};
    use petalfall_instance::IsolationPolicy;
    use petalfall_modplatform::{ModLoader, Platform, ReleaseChannel};
    use wiremock::matchers::{method, path, path_regex, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const ID: &str = "1.20.1-fabric";
    /// Fabric 1.20.1 实例：inheritsFrom 给出 MC 版本，fabric-loader 库触发加载器探测。
    const FABRIC_JSON: &str = r#"{"id":"1.20.1-fabric","inheritsFrom":"1.20.1","type":"release",
        "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#;

    async fn put_instance(mc: &Path) {
        let dir = mc.join("versions").join(ID);
        tokio::fs::create_dir_all(dir.join("mods")).await.unwrap();
        tokio::fs::write(dir.join(format!("{ID}.json")), FABRIC_JSON)
            .await
            .unwrap();
    }

    /// 往实例的隔离 mods 目录放一个不是 jar 的文件：扫描读不出元数据。
    async fn put_mod(mc: &Path, file_name: &str) {
        let path = mc.join("versions").join(ID).join("mods").join(file_name);
        tokio::fs::write(path, file_name.as_bytes()).await.unwrap();
    }

    /// 放一个只含 fabric.mod.json 的 jar，描述文件里带展示名。
    fn put_named_jar(mc: &Path, file_name: &str, name: &str) {
        use std::io::Write;
        let path = mc.join("versions").join(ID).join("mods").join(file_name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(
            zip,
            r#"{{"schemaVersion":1,"id":"local_thing","version":"1.0.0","name":"{name}"}}"#
        )
        .unwrap();
        zip.finish().unwrap();
    }

    /// 往实例的隔离 mods 目录放一个 jar，条目是 (路径, 内容)。
    fn put_jar(mc: &Path, file_name: &str, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let path = mc.join("versions").join(ID).join("mods").join(file_name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    fn petalfall_at(mc: &Path, base: &str) -> Petalfall {
        let mut petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            mc.to_path_buf(),
            mc.to_path_buf(),
        );
        petalfall.set_isolation_policy(IsolationPolicy::All);
        // CurseForge 端点也指向 mock：测试机若恰好配了 API key，也不会打到生产端点。
        petalfall
            .with_modrinth_base(base)
            .with_curseforge_base(base)
    }

    fn entry(
        file_name: &str,
        platform: Platform,
        project_id: &str,
        version_id: &str,
        title: Option<&str>,
    ) -> LedgerEntry {
        LedgerEntry {
            file_name: file_name.to_owned(),
            platform,
            project_id: project_id.to_owned(),
            version_id: version_id.to_owned(),
            version_number: None,
            title: title.map(str::to_owned),
            icon_url: None,
            sha1: None,
            installed_at: 1_754_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        }
    }

    async fn save_ledger(petalfall: &Petalfall, entries: Vec<LedgerEntry>) {
        let mut ledger = Ledger::default();
        for entry in entries {
            ledger.upsert(entry);
        }
        petalfall.ledger_store(ID).save(&ledger).await.unwrap();
    }

    /// 一条 Modrinth 正式版版本 JSON。
    fn modrinth_version(
        id: &str,
        project: &str,
        date: &str,
        game_versions: &[&str],
        loaders: &[&str],
    ) -> serde_json::Value {
        serde_json::json!({
            "id": id, "project_id": project, "name": format!("{project} {id}"),
            "version_number": id, "version_type": "release", "date_published": date,
            "game_versions": game_versions, "loaders": loaders,
            "files": [{"hashes": {"sha1": "aa"}, "url": format!("https://cdn.example.invalid/{id}.jar"),
                "filename": format!("{project}-{id}.jar"), "primary": true, "size": 1}]
        })
    }

    /// 挂某工程的版本列表端点，只认按 1.21.1 + Fabric 下推的请求：没按目标过滤的请求落空成 404。
    async fn mount_target_versions(server: &MockServer, project: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(format!("/project/{project}/version")))
            .and(query_param("game_versions", r#"["1.21.1"]"#))
            .and(query_param("loaders", r#"["fabric"]"#))
            .respond_with(response)
            .expect(1)
            .mount(server)
            .await;
    }

    fn fabric_1_21_1() -> UpgradeTarget {
        UpgradeTarget {
            mc_version: "1.21.1".to_owned(),
            loader: Some(LoaderChoice::Fabric),
            loader_version: None,
        }
    }

    #[test]
    fn request_carries_the_target_without_the_template() {
        let target = UpgradeTarget {
            mc_version: "1.20.1".to_owned(),
            loader: Some(LoaderChoice::NeoForge),
            loader_version: Some("47.1.106".to_owned()),
        };
        assert_eq!(
            target.request(),
            InstanceRequest {
                mc_version: "1.20.1".to_owned(),
                loader: Some(LoaderChoice::NeoForge),
                loader_version: Some("47.1.106".to_owned()),
                use_template: false,
                optifine: None,
            }
        );
    }

    /// 一次预检里各种结论：当前版本在目标列表里保持；不在时挑适配的最新版，平台没标加载器的标未核实；
    /// 空列表与下架判未适配；没有来源判无法识别；平台出错判查询失败。结果按文件名排序。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_mod_gets_its_conclusion_on_the_target() {
        let server = MockServer::start().await;
        // 当前版本 k1 在目标列表里：即便有更新的 k2 也保持不动。
        mount_target_versions(
            &server,
            "keep-proj",
            ResponseTemplate::new(200).set_body_json(serde_json::json!([
                modrinth_version(
                    "k2",
                    "keep-proj",
                    "2026-06-01T00:00:00Z",
                    &["1.21.1"],
                    &["fabric"]
                ),
                modrinth_version(
                    "k1",
                    "keep-proj",
                    "2026-01-01T00:00:00Z",
                    &["1.21.1"],
                    &["fabric"]
                ),
            ])),
        )
        .await;
        mount_target_versions(
            &server,
            "mig-proj",
            ResponseTemplate::new(200).set_body_json(serde_json::json!([
                modrinth_version(
                    "m-old",
                    "mig-proj",
                    "2026-02-01T00:00:00Z",
                    &["1.21.1"],
                    &["fabric"]
                ),
                modrinth_version(
                    "m-new",
                    "mig-proj",
                    "2026-05-01T00:00:00Z",
                    &["1.21.1"],
                    &["fabric"]
                ),
            ])),
        )
        .await;
        // 只标了游戏版本、没标加载器：挑得出来，但判定不是确凿的匹配。
        mount_target_versions(
            &server,
            "unv-proj",
            ResponseTemplate::new(200).set_body_json(serde_json::json!([modrinth_version(
                "u1",
                "unv-proj",
                "2026-03-01T00:00:00Z",
                &["1.21.1"],
                &[]
            )])),
        )
        .await;
        mount_target_versions(
            &server,
            "empty-proj",
            ResponseTemplate::new(200).set_body_json(serde_json::json!([])),
        )
        .await;
        mount_target_versions(&server, "gone-proj", ResponseTemplate::new(404)).await;
        Mock::given(method("GET"))
            .and(path("/project/broken-proj/version"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_instance(mc).await;
        for file in [
            "a-keep.jar",
            "b-migrate.jar",
            "c-unverified.jar.disabled",
            "d-empty.jar",
            "e-gone.jar",
            "g-broken.jar",
        ] {
            put_mod(mc, file).await;
        }
        put_named_jar(mc, "f-local.jar", "Local Thing");
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            vec![
                entry(
                    "a-keep.jar",
                    Platform::Modrinth,
                    "keep-proj",
                    "k1",
                    Some("Keep Mod"),
                ),
                entry(
                    "b-migrate.jar",
                    Platform::Modrinth,
                    "mig-proj",
                    "m-0",
                    Some("Mig Mod"),
                ),
                // 停用的文件在卷宗里按启用态的名字记。
                entry(
                    "c-unverified.jar",
                    Platform::Modrinth,
                    "unv-proj",
                    "u0",
                    None,
                ),
                entry("d-empty.jar", Platform::Modrinth, "empty-proj", "e0", None),
                entry("e-gone.jar", Platform::Modrinth, "gone-proj", "g0", None),
                entry(
                    "g-broken.jar",
                    Platform::Modrinth,
                    "broken-proj",
                    "b0",
                    None,
                ),
            ],
        )
        .await;

        let items = petalfall
            .plan_mod_migration(ID, &fabric_1_21_1())
            .await
            .unwrap();

        let names: Vec<&str> = items.iter().map(|item| item.file_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "a-keep.jar",
                "b-migrate.jar",
                "c-unverified.jar.disabled",
                "d-empty.jar",
                "e-gone.jar",
                "f-local.jar",
                "g-broken.jar",
            ]
        );

        assert!(matches!(items[0].migration, ModMigration::Keep));
        assert_eq!(items[0].title.as_deref(), Some("Keep Mod"));
        assert!(items[0].enabled);
        assert_eq!(
            items[0].source.as_ref().map(|s| s.version_id.as_str()),
            Some("k1")
        );

        match &items[1].migration {
            ModMigration::Migrate { to, unverified } => {
                assert_eq!(to.version_id, "m-new");
                assert_eq!(to.file_name, "mig-proj-m-new.jar");
                assert!(!unverified);
            }
            other => panic!("期望更新到 m-new，得到 {other:?}"),
        }

        assert!(!items[2].enabled);
        assert_eq!(items[2].title, None);
        match &items[2].migration {
            ModMigration::Migrate { to, unverified } => {
                assert_eq!(to.version_id, "u1");
                assert!(unverified);
            }
            other => panic!("期望未核实地更新到 u1，得到 {other:?}"),
        }

        assert!(matches!(items[3].migration, ModMigration::Unadapted));
        assert!(matches!(items[4].migration, ModMigration::Unadapted));

        assert!(matches!(items[5].migration, ModMigration::Unidentified));
        assert_eq!(items[5].source, None);
        assert_eq!(items[5].title.as_deref(), Some("Local Thing"));

        match &items[6].migration {
            ModMigration::LookupFailed {
                reason: LookupFailure::Error(err),
            } => {
                assert!(err.to_string().starts_with("HTTP 状态码 500"), "{err}");
            }
            other => panic!("期望查询失败，得到 {other:?}"),
        }
    }

    /// 目标是原版：有来源的一律未适配，没来源的照样无法识别，一次都不问平台。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn vanilla_target_is_unadapted_without_touching_the_network() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_instance(mc).await;
        put_mod(mc, "sodium.jar").await;
        put_mod(mc, "mystery.jar").await;
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            vec![entry(
                "sodium.jar",
                Platform::Modrinth,
                "AANobbMI",
                "v1",
                Some("Sodium"),
            )],
        )
        .await;

        let target = UpgradeTarget {
            mc_version: "1.21.1".to_owned(),
            loader: None,
            loader_version: None,
        };
        let items = petalfall.plan_mod_migration(ID, &target).await.unwrap();

        let names: Vec<&str> = items.iter().map(|item| item.file_name.as_str()).collect();
        assert_eq!(names, ["mystery.jar", "sodium.jar"]);
        assert!(matches!(items[0].migration, ModMigration::Unidentified));
        assert!(matches!(items[1].migration, ModMigration::Unadapted));
        assert_eq!(items[1].title.as_deref(), Some("Sodium"));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 只换加载器版本：有没有来源都保持不变，一次都不问平台。换了游戏版本或加载器种类就照常逐个查。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_changing_the_loader_version_keeps_every_mod() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/AANobbMI/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_instance(mc).await;
        put_mod(mc, "sodium.jar").await;
        put_mod(mc, "mystery.jar").await;
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            vec![entry(
                "sodium.jar",
                Platform::Modrinth,
                "AANobbMI",
                "v1",
                Some("Sodium"),
            )],
        )
        .await;

        let target = |mc: &str, loader| UpgradeTarget {
            mc_version: mc.to_owned(),
            loader: Some(loader),
            loader_version: Some("0.16.10".to_owned()),
        };
        let items = petalfall
            .plan_mod_migration(ID, &target("1.20.1", LoaderChoice::Fabric))
            .await
            .unwrap();
        let names: Vec<&str> = items.iter().map(|item| item.file_name.as_str()).collect();
        assert_eq!(names, ["mystery.jar", "sodium.jar"]);
        assert!(
            items
                .iter()
                .all(|item| matches!(item.migration, ModMigration::Keep)),
            "{items:?}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());

        for changed in [
            target("1.20.4", LoaderChoice::Fabric),
            target("1.20.1", LoaderChoice::Quilt),
        ] {
            let items = petalfall.plan_mod_migration(ID, &changed).await.unwrap();
            assert!(
                matches!(items[1].migration, ModMigration::Unadapted),
                "{changed:?}"
            );
        }

        // 叠在改过名的原版基底上：版本 JSON 里继承的是玩家起的名字，游戏版本在基底那一份里。
        let versions = mc.join("versions");
        std::fs::create_dir_all(versions.join("基底")).unwrap();
        std::fs::write(
            versions.join("基底").join("基底.json"),
            r#"{"id":"基底","type":"release","clientVersion":"1.20.1","mainClass":"M"}"#,
        )
        .unwrap();
        std::fs::write(
            versions.join(ID).join(format!("{ID}.json")),
            FABRIC_JSON.replace(r#""inheritsFrom":"1.20.1""#, r#""inheritsFrom":"基底""#),
        )
        .unwrap();
        let items = petalfall
            .plan_mod_migration(ID, &target("1.20.1", LoaderChoice::Fabric))
            .await
            .unwrap();
        assert!(
            items
                .iter()
                .all(|item| matches!(item.migration, ModMigration::Keep)),
            "{items:?}"
        );
    }

    /// mods 里的 OptiFine 按 jar 的内容认，改过文件名也认得出：新版看 mods.toml 的 mod_id，老版看 jar 里的版本号。换了
    /// 游戏版本时判未适配；游戏版本不变、只换加载器种类时照旧无法识别，只换加载器版本时保持。别的没有来源的 jar 照旧无法识别。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn optifine_in_mods_is_unadapted_once_the_game_version_changes() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_instance(mc).await;
        // 与 Forge 一起安装的实例：OptiFine 只是 mods 里一个没有来源的 jar。
        std::fs::write(
            mc.join("versions").join(ID).join(format!("{ID}.json")),
            format!(
                r#"{{"id":"{ID}","inheritsFrom":"1.20.1","type":"release","mainClass":"M",
                    "libraries":[{{"name":"net.minecraftforge:forge:1.20.1-47.2.0"}}]}}"#
            ),
        )
        .unwrap();
        // 照真实的 OptiFine_1.20.1_HD_U_I6.jar：带 mod_id 为 optifine 的 mods.toml，版本号写在 Config 类的常量池里。
        put_jar(
            mc,
            "shaders.jar",
            &[
                (
                    "META-INF/mods.toml",
                    b"modLoader=\"javafml\"\nloaderVersion=\"[14,)\"\nlicense=\"All rights reserved\"\n\
                      [[mods]]\nmodId=\"optifine\"\nversion=\"1.0.0\"\ndisplayName=\"OptiFine\"\n",
                ),
                (
                    "notch/net/optifine/Config.class",
                    b"\x01\x00\x17OptiFine_1.20.1_HD_U_I6\x01",
                ),
            ],
        );
        // 1.12.2 的老版没有描述文件，只有根上的 Config 类；停用着的也认。
        put_jar(
            mc,
            "legacy.jar.disabled",
            &[("Config.class", b"\x01\x00\x17OptiFine_1.12.2_HD_U_G5\x01")],
        );
        put_named_jar(mc, "local.jar", "Local Thing");
        put_mod(mc, "broken.jar").await;
        let petalfall = petalfall_at(mc, &server.uri());

        let target = |mc_version: &str, loader, version: &str| UpgradeTarget {
            mc_version: mc_version.to_owned(),
            loader,
            loader_version: (!version.is_empty()).then(|| version.to_owned()),
        };
        let conclusions = |items: &[ModMigrationItem]| {
            items
                .iter()
                .map(|item| {
                    let kind = match item.migration {
                        ModMigration::Keep => "keep",
                        ModMigration::Unadapted => "unadapted",
                        ModMigration::Unidentified => "unidentified",
                        _ => "other",
                    };
                    (item.file_name.clone(), item.optifine, kind)
                })
                .collect::<Vec<_>>()
        };
        let expected = |optifine_kind: &'static str, rest: &'static str| {
            vec![
                ("broken.jar".to_owned(), false, rest),
                ("legacy.jar.disabled".to_owned(), true, optifine_kind),
                ("local.jar".to_owned(), false, rest),
                ("shaders.jar".to_owned(), true, optifine_kind),
            ]
        };

        for upgraded in [
            target("1.21.1", Some(LoaderChoice::Forge), "52.0.20"),
            target("1.21.1", None, ""),
        ] {
            let items = petalfall.plan_mod_migration(ID, &upgraded).await.unwrap();
            assert_eq!(
                conclusions(&items),
                expected("unadapted", "unidentified"),
                "{upgraded:?}"
            );
        }
        let items = petalfall
            .plan_mod_migration(
                ID,
                &target("1.20.1", Some(LoaderChoice::NeoForge), "47.1.106"),
            )
            .await
            .unwrap();
        assert_eq!(
            conclusions(&items),
            expected("unidentified", "unidentified")
        );
        let items = petalfall
            .plan_mod_migration(ID, &target("1.20.1", Some(LoaderChoice::Forge), "47.3.0"))
            .await
            .unwrap();
        assert_eq!(conclusions(&items), expected("keep", "keep"));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// CurseForge 的文件列表翻到页数上限还没完，按目标又挑不出版本：页外可能有，记查询失败而不是未适配。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn truncated_listing_without_a_pick_is_a_lookup_failure() {
        let server = MockServer::start().await;
        let files: Vec<serde_json::Value> = (0..50)
            .map(|k| {
                serde_json::json!({
                    "id": 1000 + k, "modId": 238222, "displayName": format!("JEI {k}"),
                    "fileName": format!("jei-{k}.jar"), "releaseType": 1,
                    "fileDate": "2026-01-01T00:00:00Z", "gameVersions": ["1.20.1", "Fabric"]
                })
            })
            .collect();
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .and(query_param("gameVersion", "1.21.1"))
            .and(query_param(
                "modLoaderType",
                ModLoader::Fabric.curseforge_loader_type().to_string(),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": files,
                "pagination": {"index": 0, "pageSize": 50, "resultCount": 50, "totalCount": 2000}
            })))
            .expect(u64::from(petalfall_modplatform::MOD_FILES_MAX_PAGES))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_instance(mc).await;
        put_mod(mc, "jei.jar").await;
        let petalfall = petalfall_at(mc, &server.uri()).with_curseforge_key("test-key");
        save_ledger(
            &petalfall,
            vec![entry(
                "jei.jar",
                Platform::CurseForge,
                "238222",
                "999",
                Some("JEI"),
            )],
        )
        .await;

        let items = petalfall
            .plan_mod_migration(ID, &fabric_1_21_1())
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert!(
            matches!(
                items[0].migration,
                ModMigration::LookupFailed {
                    reason: LookupFailure::Truncated
                }
            ),
            "{:?}",
            items[0].migration
        );
    }

    /// 比上限多两个 Mod，每次查询在服务端停留一段时间：任一时刻在飞的请求数不超过上限。
    ///
    /// 服务端收到请求后停留 `HOLD` 才回，所以到达时刻落在同一个短于 `HOLD` 的窗口里的请求必然同时在飞。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lookups_stay_within_the_network_concurrency_cap() {
        const HOLD: Duration = Duration::from_millis(300);
        let arrivals: Arc<Mutex<Vec<Instant>>> = Arc::default();
        let server = MockServer::start().await;
        let recorded = Arc::clone(&arrivals);
        Mock::given(method("GET"))
            .and(path_regex(r"^/project/[^/]+/version$"))
            .respond_with(move |_: &wiremock::Request| {
                recorded.lock().unwrap().push(Instant::now());
                ResponseTemplate::new(200)
                    .set_body_string("[]")
                    .set_delay(HOLD)
            })
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_instance(mc).await;
        let count = NETWORK_CONCURRENCY + 2;
        let mut entries = Vec::new();
        for k in 0..count {
            let file = format!("mod-{k}.jar");
            put_mod(mc, &file).await;
            entries.push(entry(
                &file,
                Platform::Modrinth,
                &format!("proj-{k}"),
                "v0",
                None,
            ));
        }
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(&petalfall, entries).await;

        let items = petalfall
            .plan_mod_migration(ID, &fabric_1_21_1())
            .await
            .unwrap();
        assert_eq!(items.len(), count);
        assert!(
            items
                .iter()
                .all(|item| matches!(item.migration, ModMigration::Unadapted))
        );

        let mut arrivals = arrivals.lock().unwrap().clone();
        assert_eq!(arrivals.len(), count);
        arrivals.sort();
        let peak = (0..arrivals.len())
            .map(|start| {
                arrivals[start..]
                    .iter()
                    .take_while(|at| at.duration_since(arrivals[start]) < HOLD / 2)
                    .count()
            })
            .max()
            .unwrap();
        assert!(
            peak <= NETWORK_CONCURRENCY,
            "同时在飞 {peak} 个，上限 {NETWORK_CONCURRENCY}"
        );
    }

    #[test]
    fn conclusion_prefers_keep_over_a_newer_version() {
        let facts = InstanceFacts::for_target("1.21.1", Some(LoaderChoice::Fabric));
        let version = |id: &str, date: &str| ModVersionInfo {
            version_id: id.to_owned(),
            project_id: "p".to_owned(),
            platform: Platform::Modrinth,
            name: id.to_owned(),
            version_number: id.to_owned(),
            release_channel: ReleaseChannel::Release,
            game_versions: vec!["1.21.1".to_owned()],
            loaders: vec![ModLoader::Fabric],
            kinds: Vec::new(),
            file_name: format!("{id}.jar"),
            file_size: None,
            sha1: None,
            download_url: None,
            date_published: date.to_owned(),
            dependencies: Vec::new(),
        };
        let list = ModVersionList {
            versions: vec![
                version("new", "2026-06-01T00:00:00Z"),
                version("cur", "2026-01-01T00:00:00Z"),
            ],
            truncated: true,
        };
        // 截断不影响：当前版本就在列表里，确知能用。
        assert!(matches!(
            conclude(list, "cur", "1.21.1", LoaderChoice::Fabric, &facts),
            ModMigration::Keep
        ));
    }
}
