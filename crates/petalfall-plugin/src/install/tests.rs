use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex as StdMutex};

use petalfall_base::proxy::ProxySetting;
use serde_json::json;

use super::*;
use crate::host::{InstanceDetail, InstanceInfo};
use crate::launcher::{BoxFuture, LauncherError, LauncherServices};
use crate::model::{IndexEntry, IndexSnapshot, PluginEvent, PluginStatus};
use crate::package::LICENSE_FILE;
use crate::package::tests::{
    FIXTURE, FIXTURE_SIG_A, KEY_A, KEY_B, manifest_json, package_with, png,
};
use crate::revocations::{PluginRevocation, RevocationTarget, Severity};
use crate::system::{PluginIndex, PluginSystemConfig};

const ID: &str = "org.example.board";
const NET_A: &str = r#"{"kind": "network", "hosts": ["api.example.org"], "reason": "读取公告"}"#;
const NET_AB: &str = r#"{"kind": "network", "hosts": ["api.example.org", "*.cdn.example.org"], "reason": "读取公告"}"#;
const NOTIFY: &str = r#"{"kind": "notify", "reason": "提醒新公告"}"#;
const READ: &str = r#"{"kind": "instances.read", "reason": "判断连接的服务器"}"#;
const HOUR_MS: u64 = 60 * 60 * 1000;
const NOW: u64 = 1_800_000_000_000;

#[derive(Default)]
struct FakeLauncher {
    events: StdMutex<Vec<PluginEvent>>,
}

impl LauncherServices for FakeLauncher {
    fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn instance_detail<'a>(
        &'a self,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
        Box::pin(async { Ok(None) })
    }
    fn instance_store_dir<'a>(
        &'a self,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
        Box::pin(async { Ok(None) })
    }
    fn emit(&self, event: PluginEvent) {
        self.events.lock().unwrap().push(event);
    }
    fn proxy_setting(&self) -> ProxySetting {
        ProxySetting::Direct
    }
}

/// 假索引：快照与包都由测试放进去，下载按 id 与版本取，记下次数。
#[derive(Default)]
struct FakeIndex {
    snapshot: StdMutex<Option<IndexSnapshot>>,
    packages: StdMutex<HashMap<(String, String), Vec<u8>>>,
    downloads: AtomicUsize,
}

impl PluginIndex for FakeIndex {
    fn refresh(&self, _max_age: Duration) -> BoxFuture<'_, Result<IndexSnapshot, PluginError>> {
        Box::pin(async {
            self.cached().ok_or(PluginError::IndexUnavailable {
                reason: "测试没有放索引".into(),
            })
        })
    }
    fn cached(&self) -> Option<IndexSnapshot> {
        self.snapshot.lock().unwrap().clone()
    }
    fn download<'a>(
        &'a self,
        version: &'a IndexVersion,
    ) -> BoxFuture<'a, Result<Vec<u8>, PluginError>> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        let found = self
            .packages
            .lock()
            .unwrap()
            .get(&(version.id.clone(), version.version.to_string()))
            .cloned();
        Box::pin(async move {
            found.ok_or(PluginError::IndexUnavailable {
                reason: "测试没有放这个包".into(),
            })
        })
    }
}

struct Harness {
    data: tempfile::TempDir,
    system: PluginSystem,
    index: Arc<FakeIndex>,
    launcher: Arc<FakeLauncher>,
}

impl Harness {
    async fn new(developer_mode: bool) -> Self {
        let data = tempfile::tempdir().unwrap();
        let launcher = Arc::new(FakeLauncher::default());
        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: semver::Version::new(1, 0, 0),
            official_build: false,
            host: launcher.clone(),
        })
        .await
        .unwrap();
        let index = Arc::new(FakeIndex::default());
        system.install_index(index.clone());
        system
            .set_system(Some(true), Some(developer_mode))
            .await
            .unwrap();
        Self {
            data,
            system,
            index,
            launcher,
        }
    }

    /// 取走到此为止推过的 PanelChanged，其余事件一并清掉。
    fn take_panel_changes(&self) -> Vec<PluginEvent> {
        std::mem::take(&mut *self.launcher.events.lock().unwrap())
            .into_iter()
            .filter(|event| matches!(event, PluginEvent::PanelChanged { .. }))
            .collect()
    }

    /// 索引里放一个条目：`versions` 是（版本、发布时刻、包字节）。
    fn publish(&self, id: &str, key: &str, versions: &[(&str, u64, &[u8])]) {
        let mut packages = self.index.packages.lock().unwrap();
        let listed = versions
            .iter()
            .map(|(version, published_at, bytes)| {
                packages.insert((id.to_owned(), (*version).to_owned()), bytes.to_vec());
                IndexVersion {
                    id: id.to_owned(),
                    version: semver::Version::parse(version).unwrap(),
                    api: 1,
                    published_at: *published_at,
                    sha256: package::hex(&Sha256::digest(bytes)),
                    size: bytes.len() as u64,
                    urls: vec![],
                }
            })
            .collect();
        *self.index.snapshot.lock().unwrap() = Some(IndexSnapshot {
            serial: 1,
            generated_at: NOW,
            fetched_at: NOW,
            stale: false,
            entries: vec![IndexEntry {
                id: id.to_owned(),
                name: "公告板".into(),
                description: "显示公告。".into(),
                publisher_key: key.to_owned(),
                repository: None,
                license: "MIT".into(),
                versions: listed,
            }],
        });
    }

    async fn install_from_index(&self, id: &str, version: &str) -> PluginSummary {
        let preview = self
            .system
            .preview_install(InstallSource::Index {
                id: id.into(),
                version: version.into(),
            })
            .await
            .unwrap();
        self.system.install_previewed(&preview.token).await.unwrap()
    }

    fn registry(&self) -> Registry {
        Registry::load(self.data.path()).unwrap()
    }

    fn entry(&self) -> RegistryEntry {
        self.registry().plugins[ID].clone()
    }

    fn paths(&self) -> &PluginPaths {
        self.system.paths()
    }

    fn sideload_file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.data.path().join("downloads").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

fn board(version: &str, permissions: &[&str]) -> Vec<u8> {
    let extra = format!(
        r#", "icon": "assets/icon.png", "permissions": [{}]"#,
        permissions.join(", ")
    );
    package_with(
        &manifest_json(ID, version, &extra),
        &[("assets/icon.png", &png(8))],
    )
}

fn id() -> PluginId {
    PluginId::parse(ID).unwrap()
}

/// `board()` 的清单只有一张面板 `board`。
fn board_panel_changed() -> Vec<PluginEvent> {
    vec![PluginEvent::PanelChanged {
        plugin_id: ID.into(),
        panel_id: "board".into(),
        instance_id: None,
    }]
}

fn v(text: &str) -> semver::Version {
    semver::Version::parse(text).unwrap()
}

fn keys(records: &[GrantRecord]) -> Vec<String> {
    granted_keys(records).into_iter().collect()
}

#[tokio::test]
async fn installing_from_the_index_lays_out_files_and_grants_what_was_shown() {
    let h = Harness::new(false).await;
    let bytes = board("1.0.0", &[NET_A, NOTIFY, READ]);
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &bytes)]);

    let preview = h
        .system
        .preview_install(InstallSource::Index {
            id: ID.into(),
            version: "1.0.0".into(),
        })
        .await
        .unwrap();
    assert!(preview.signed);
    assert_eq!(
        preview.publisher_fingerprint.as_deref(),
        Some("5647 5aa7 5463 474c 0285 df5d bf2b cab7")
    );
    assert_eq!(preview.installed_version, None);
    assert_eq!(
        preview.added_permissions,
        ["network:api.example.org", "notify", "instances.read"]
    );
    assert!(preview.reads_and_sends);
    assert!(preview.has_code);
    assert!(preview.permissions.iter().all(|p| !p.granted));
    assert!(h.paths().staging().join(&preview.token).exists());

    let summary = h.system.install_previewed(&preview.token).await.unwrap();

    assert_eq!(summary.version, "1.0.0");
    assert_eq!(summary.status, PluginStatus::Ok);
    assert!(summary.has_icon);
    assert!(summary.permissions.iter().all(|p| p.granted));
    let entry = h.entry();
    assert_eq!(entry.source, source::INDEX);
    assert_eq!(entry.publisher_key.as_deref(), Some(KEY_A));
    assert_eq!(
        entry.package_sha256.as_deref(),
        Some(package::hex(&Sha256::digest(&bytes)).as_str())
    );
    assert!(entry.installed_at.is_some());
    let dir = h.paths().package_dir(&id(), &v("1.0.0"));
    assert!(dir.join("main.js").is_file());
    assert!(dir.join(LICENSE_FILE).is_file());
    let icon = std::fs::read(h.paths().icon(&id(), &v("1.0.0"))).unwrap();
    image::load_from_memory_with_format(&icon, image::ImageFormat::Png).unwrap();
    assert_eq!(
        std::fs::read_to_string(sha256_path(h.paths(), &id(), &v("1.0.0"))).unwrap(),
        entry.package_sha256.unwrap()
    );
    assert_eq!(std::fs::read_dir(h.paths().staging()).unwrap().count(), 0);
    // 同一个 token 只能用一次。
    assert!(matches!(
        h.system.install_previewed(&preview.token).await,
        Err(PluginError::PreviewExpired)
    ));
}

#[tokio::test]
async fn api_level_above_the_launcher_needs_a_newer_launcher() {
    let h = Harness::new(true).await;
    let manifest = manifest_json(ID, "1.0.0", "").replace(r#""api": 1"#, r#""api": 2"#);
    let path = h.sideload_file("board.pfplugin", &package_with(&manifest, &[]));
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Package { path })
            .await,
        Err(PluginError::NeedsNewerLauncher { .. })
    ));

    // 索引标着级别 2 的版本不下载就拒。
    let bytes = package_with(&manifest, &[]);
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &bytes)]);
    h.index.snapshot.lock().unwrap().as_mut().unwrap().entries[0].versions[0].api = 2;
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Index {
                id: ID.into(),
                version: "1.0.0".into()
            })
            .await,
        Err(PluginError::NeedsNewerLauncher { .. })
    ));
    assert_eq!(h.index.downloads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn experimental_interfaces_this_build_lacks_are_refused() {
    let h = Harness::new(true).await;
    let manifest = manifest_json(ID, "1.0.0", r#", "experimental": ["net.websocket"]"#);
    let path = h.sideload_file("board.pfplugin", &package_with(&manifest, &[]));
    let err = h
        .system
        .preview_install(InstallSource::Package { path })
        .await
        .unwrap_err();
    assert!(
        matches!(&err, PluginError::NeedsNewerLauncher { reason } if reason.contains("net.websocket")),
        "{err}"
    );
}

#[tokio::test]
async fn changing_the_publisher_key_is_refused() {
    let h = Harness::new(true).await;
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &board("1.0.0", &[NET_A]))]);
    h.install_from_index(ID, "1.0.0").await;
    let before = h.registry();

    h.publish(ID, KEY_B, &[("1.1.0", NOW, &board("1.1.0", &[NET_A]))]);
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Index {
                id: ID.into(),
                version: "1.1.0".into()
            })
            .await,
        Err(PluginError::PublisherChanged { .. })
    ));
    // 未签名的同 id 包也换不掉固定过发布者的插件。
    let path = h.sideload_file("board.pfplugin", &board("1.2.0", &[NET_A]));
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Package { path })
            .await,
        Err(PluginError::PublisherChanged { .. })
    ));
    assert_eq!(h.registry(), before);
}

#[tokio::test]
async fn sideloaded_package_signature_is_checked_against_the_pinned_key() {
    let h = Harness::new(true).await;
    h.publish(
        "org.example.notice-board",
        KEY_A,
        &[("1.4.0", NOW, FIXTURE)],
    );
    h.install_from_index("org.example.notice-board", "1.4.0")
        .await;

    let path = h.sideload_file("notice-board.pfplugin", FIXTURE);
    let signature = signature_path(&path);
    std::fs::write(&signature, FIXTURE_SIG_A).unwrap();
    let preview = h
        .system
        .preview_install(InstallSource::Package { path: path.clone() })
        .await
        .unwrap();
    assert!(preview.signed);
    assert_eq!(preview.installed_version.as_deref(), Some("1.4.0"));
    assert!(preview.added_permissions.is_empty());

    std::fs::write(
        &signature,
        include_str!("../../tests/fixtures/notice-board-1.4.0.key-b.minisig"),
    )
    .unwrap();
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Package { path })
            .await,
        Err(PluginError::PublisherChanged { .. })
    ));
}

#[tokio::test]
async fn sideloaded_signature_errors_other_than_mismatch_keep_real_error() {
    use petalfall_base::sign::SignError;

    let h = Harness::new(true).await;
    h.publish(
        "org.example.notice-board",
        KEY_A,
        &[("1.4.0", NOW, FIXTURE)],
    );
    h.install_from_index("org.example.notice-board", "1.4.0")
        .await;

    let path = h.sideload_file("notice-board.pfplugin", FIXTURE);
    let signature = signature_path(&path);

    // 截断或无法解析的 .minisig 应报真实签名错误，而非发布者变更。
    std::fs::write(&signature, "untrusted comment: truncated\nnot-valid-base64").unwrap();
    let err = h
        .system
        .preview_install(InstallSource::Package { path: path.clone() })
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginError::SignatureInvalid(SignError::Signature(_))),
        "损坏签名不应误报换钥：{err:?}"
    );

    // 固定公钥损坏时也应报真实签名错误，而非发布者变更。
    std::fs::write(&signature, FIXTURE_SIG_A).unwrap();
    h.system
        .update_registry(
            Change::Plugin("org.example.notice-board".into()),
            |registry| {
                registry
                    .plugins
                    .get_mut("org.example.notice-board")
                    .unwrap()
                    .publisher_key = Some("not-a-valid-key".into());
                Ok(())
            },
        )
        .await
        .unwrap();
    let err = h
        .system
        .preview_install(InstallSource::Package { path })
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginError::SignatureInvalid(SignError::PublicKey(_))),
        "无效公钥不应误报换钥：{err:?}"
    );

    // 穷举映射规则：仅 Mismatch 报 PublisherChanged，缺字段/重字段/签名与公钥错均保留 SignatureInvalid。
    assert!(matches!(
        map_pinned_verify_error("org.example.a", PackageError::Signature(SignError::Mismatch)),
        PluginError::PublisherChanged { id } if id == "org.example.a"
    ));
    assert!(matches!(
        map_pinned_verify_error(
            "org.example.a",
            PackageError::Signature(SignError::MissingField("api"))
        ),
        PluginError::SignatureInvalid(SignError::MissingField("api"))
    ));
    assert!(matches!(
        map_pinned_verify_error(
            "org.example.a",
            PackageError::Signature(SignError::DuplicateField("version"))
        ),
        PluginError::SignatureInvalid(SignError::DuplicateField("version"))
    ));
}

#[tokio::test]
async fn sideloading_needs_developer_mode() {
    let h = Harness::new(false).await;
    let path = h.sideload_file("board.pfplugin", &board("1.0.0", &[]));
    let folder = h.data.path().join("dev-folder");
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Package { path: path.clone() })
            .await,
        Err(PluginError::DeveloperModeRequired)
    ));
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Folder { path: folder })
            .await,
        Err(PluginError::DeveloperModeRequired)
    ));

    // 预览之后关掉开发者模式，安装时同样拒绝。
    h.system.set_system(None, Some(true)).await.unwrap();
    let preview = h
        .system
        .preview_install(InstallSource::Package { path })
        .await
        .unwrap();
    assert!(!preview.signed);
    h.system.set_system(None, Some(false)).await.unwrap();
    assert!(matches!(
        h.system.install_previewed(&preview.token).await,
        Err(PluginError::DeveloperModeRequired)
    ));
    assert!(h.registry().plugins.is_empty());
    assert!(!h.paths().package_dir(&id(), &v("1.0.0")).exists());
}

#[tokio::test]
async fn narrowing_updates_switch_and_widening_ones_wait_for_confirmation() {
    let h = Harness::new(false).await;
    let old = NOW - 30 * 24 * HOUR_MS;
    let ripe = NOW - 25 * HOUR_MS;
    let v1 = board("1.0.0", &[NET_AB, NOTIFY]);
    h.publish(ID, KEY_A, &[("1.0.0", old, &v1)]);
    h.install_from_index(ID, "1.0.0").await;
    h.take_panel_changes();

    // 只收窄：静默切换，授权跟着收窄。
    let v2 = board("1.1.0", &[NET_A, NOTIFY]);
    h.publish(ID, KEY_A, &[("1.0.0", old, &v1), ("1.1.0", ripe, &v2)]);
    let outcomes = h.system.auto_update(NOW).await.unwrap();
    assert_eq!(
        outcomes,
        [(
            ID.to_owned(),
            AutoUpdate::Installed {
                version: "1.1.0".into()
            }
        )]
    );
    let entry = h.entry();
    assert_eq!(entry.version, "1.1.0");
    assert_eq!(entry.previous_version.as_deref(), Some("1.0.0"));
    assert_eq!(keys(&entry.granted), ["network:api.example.org", "notify"]);
    assert_eq!(h.take_panel_changes(), board_panel_changed());

    // 新增权限：包解好放着，旧版本照常工作。
    let v3 = board("1.2.0", &[NET_AB, NOTIFY]);
    h.publish(
        ID,
        KEY_A,
        &[
            ("1.0.0", old, &v1),
            ("1.1.0", ripe, &v2),
            ("1.2.0", ripe, &v3),
        ],
    );
    let outcomes = h.system.auto_update(NOW).await.unwrap();
    assert_eq!(
        outcomes,
        [(
            ID.to_owned(),
            AutoUpdate::Pending {
                version: "1.2.0".into()
            }
        )]
    );
    let entry = h.entry();
    assert_eq!(entry.version, "1.1.0");
    let pending = entry.pending_update.clone().unwrap();
    assert_eq!(pending.version, "1.2.0");
    assert_eq!(keys(&pending.added), ["network:*.cdn.example.org"]);
    assert_eq!(
        h.system.installed(ID).await.unwrap().manifest.version,
        v("1.1.0")
    );
    let summary = h.system.summary_of(ID).await.unwrap();
    let shown = summary.pending_update.unwrap();
    assert_eq!(shown.version, "1.2.0");
    assert_eq!(shown.added_permissions[0].key, "network:*.cdn.example.org");
    assert!(shown.added_permissions[0].wide);
    // 还在跑旧版本，面板不用重画。
    assert!(h.take_panel_changes().is_empty());
    // 再跑一遍不重复下载。
    let downloads = h.index.downloads.load(Ordering::SeqCst);
    h.system.auto_update(NOW).await.unwrap();
    assert_eq!(h.index.downloads.load(Ordering::SeqCst), downloads);

    let summary = h.system.accept_update(ID).await.unwrap();
    assert_eq!(summary.version, "1.2.0");
    assert_eq!(h.take_panel_changes(), board_panel_changed());
    let entry = h.entry();
    assert_eq!(entry.previous_version.as_deref(), Some("1.1.0"));
    assert_eq!(entry.pending_update, None);
    assert_eq!(
        entry.package_sha256.as_deref(),
        Some(package::hex(&Sha256::digest(&v3)).as_str())
    );
    assert_eq!(
        keys(&entry.granted),
        [
            "network:*.cdn.example.org",
            "network:api.example.org",
            "notify"
        ]
    );
    // 只留当前与上一版。
    assert!(!h.paths().package_dir(&id(), &v("1.0.0")).exists());
    assert!(!h.paths().icon(&id(), &v("1.0.0")).exists());
    assert!(!sha256_path(h.paths(), &id(), &v("1.0.0")).exists());
    assert!(h.paths().package_dir(&id(), &v("1.1.0")).exists());
}

#[tokio::test]
async fn rollback_returns_to_the_previous_version_and_is_not_undone_by_auto_update() {
    let h = Harness::new(false).await;
    let old = NOW - 30 * 24 * HOUR_MS;
    let v1 = board("1.0.0", &[NET_AB]);
    let v2 = board("1.1.0", &[NET_A]);
    h.publish(ID, KEY_A, &[("1.0.0", old, &v1), ("1.1.0", old, &v2)]);
    h.install_from_index(ID, "1.0.0").await;
    h.install_from_index(ID, "1.1.0").await;
    assert_eq!(keys(&h.entry().granted), ["network:api.example.org"]);
    // 两次安装各推一次：第二次是手动装上更新的一版，同样换了代码。
    assert_eq!(
        h.take_panel_changes(),
        [board_panel_changed(), board_panel_changed()].concat()
    );

    let summary = h.system.rollback(ID).await.unwrap();

    assert_eq!(h.take_panel_changes(), board_panel_changed());
    assert_eq!(summary.version, "1.0.0");
    assert_eq!(summary.previous_version.as_deref(), Some("1.1.0"));
    let entry = h.entry();
    assert_eq!(
        entry.package_sha256.as_deref(),
        Some(package::hex(&Sha256::digest(&v1)).as_str())
    );
    assert_eq!(
        h.system.installed(ID).await.unwrap().manifest.version,
        v("1.0.0")
    );
    // 回退不扩大授权：1.1.0 时收窄掉的主机不会回来。
    assert_eq!(keys(&entry.granted), ["network:api.example.org"]);
    assert_eq!(
        h.system.auto_update(NOW).await.unwrap(),
        [(
            ID.to_owned(),
            AutoUpdate::Skipped {
                version: "1.1.0".into(),
                reason: SkipReason::RolledBack
            }
        )]
    );
    // 回退之后还能再回到较新的那一版。
    h.system.rollback(ID).await.unwrap();
    assert_eq!(h.entry().version, "1.1.0");
    assert_eq!(h.entry().previous_version.as_deref(), Some("1.0.0"));
}

#[tokio::test]
async fn versions_marked_malicious_are_refused_before_they_land() {
    let h = Harness::new(false).await;
    let old = NOW - 30 * 24 * HOUR_MS;
    let v1 = board("1.0.0", &[]);
    let v2 = board("1.1.0", &[]);
    h.publish(ID, KEY_A, &[("1.0.0", old, &v1), ("1.1.0", old, &v2)]);
    h.install_from_index(ID, "1.0.0").await;
    h.install_from_index(ID, "1.1.0").await;
    // 列表到来时 1.0.0 已不在用，没有要停的；之后回退到它、卸载后重装它都不能让它落下。
    h.system
        .apply_plugin_revocations(
            &[PluginRevocation {
                severity: Severity::Malicious,
                target: RevocationTarget::Version {
                    id: ID.into(),
                    versions: vec![v("1.0.0")],
                },
            }],
            false,
        )
        .await
        .unwrap();
    assert_eq!(h.entry().disabled_reason, None);

    let refused = |result: Result<PluginSummary, PluginError>| {
        assert!(
            matches!(result, Err(PluginError::Revoked { ref id, malicious: true }) if id == ID),
            "{result:?}"
        );
    };
    refused(h.system.rollback(ID).await);
    assert_eq!(h.entry().version, "1.1.0");

    h.system.uninstall(ID).await.unwrap();
    let preview_result = h
        .system
        .preview_install(InstallSource::Index {
            id: ID.into(),
            version: "1.0.0".into(),
        })
        .await;
    assert!(
        matches!(preview_result, Err(PluginError::Revoked { ref id, malicious: true }) if id == ID),
        "{preview_result:?}"
    );
    assert!(!h.registry().plugins.contains_key(ID));
    assert!(!h.paths().package_dir(&id(), &v("1.0.0")).exists());
    assert_eq!(std::fs::read_dir(h.paths().staging()).unwrap().count(), 0);

    // 没被撤回的版本照装。
    assert_eq!(h.install_from_index(ID, "1.1.0").await.version, "1.1.0");
}

#[tokio::test]
async fn preview_and_commit_refuse_revoked_without_clobbering_existing_versions() {
    let h = Harness::new(true).await;
    let pid = id();
    let make_pkg = |version: &str, main_js: &[u8], with_icon: bool| {
        let extra = if with_icon {
            r#", "icon": "assets/icon.png""#
        } else {
            ""
        };
        let manifest = manifest_json(ID, version, extra);
        let icon = png(8);
        let mut entries: Vec<(&str, &[u8])> = vec![
            (MANIFEST_FILE, manifest.as_bytes()),
            ("main.js", main_js),
            (LICENSE_FILE, b"MIT"),
        ];
        if with_icon {
            entries.push(("assets/icon.png", &icon));
        }
        crate::package::tests::zip_of(&entries)
    };

    let good_v1 = make_pkg("1.0.0", b"// good-v1", true);
    let good_v1_sha = package::hex(&Sha256::digest(&good_v1));
    let evil_v1 = make_pkg("1.0.0", b"// evil-v1", false);
    let evil_v1_sha = package::hex(&Sha256::digest(&evil_v1));
    assert_ne!(good_v1_sha, evil_v1_sha);

    // 先装入正常的未签名旁加载包 1.0.0（sha A）。
    let good_path = h.sideload_file("good-1.0.0.pfplugin", &good_v1);
    let p = h
        .system
        .preview_install(InstallSource::Package { path: good_path })
        .await
        .unwrap();
    h.system.install_previewed(&p.token).await.unwrap();
    let good_icon = std::fs::read(h.paths().icon(&pid, &v("1.0.0"))).unwrap();

    let evil_path = h.sideload_file("evil-1.0.0.pfplugin", &evil_v1);
    let revoke_evil = PluginRevocation {
        severity: Severity::Malicious,
        target: RevocationTarget::Package {
            sha256: evil_v1_sha.clone(),
        },
    };

    // 1. 已有恶意包吊销时，preview_install 直接拒绝且不落暂存。
    h.system
        .apply_plugin_revocations(std::slice::from_ref(&revoke_evil), false)
        .await
        .unwrap();
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Package {
                path: evil_path.clone()
            })
            .await,
        Err(PluginError::Revoked {
            malicious: true,
            ..
        })
    ));
    assert_eq!(std::fs::read_dir(h.paths().staging()).unwrap().count(), 0);

    // 2. 预览后再收到吊销，install_previewed 拒绝，且同版本 1.0.0 的目录、图标与 .sha256 完整保持为 sha A。
    h.system.apply_plugin_revocations(&[], false).await.unwrap();
    let evil_preview = h
        .system
        .preview_install(InstallSource::Package {
            path: evil_path.clone(),
        })
        .await
        .unwrap();
    h.system
        .apply_plugin_revocations(std::slice::from_ref(&revoke_evil), false)
        .await
        .unwrap();
    assert!(matches!(
        h.system.install_previewed(&evil_preview.token).await,
        Err(PluginError::Revoked {
            malicious: true,
            ..
        })
    ));
    assert_eq!(
        std::fs::read(h.paths().package_dir(&pid, &v("1.0.0")).join("main.js")).unwrap(),
        b"// good-v1"
    );
    assert_eq!(
        std::fs::read(h.paths().icon(&pid, &v("1.0.0"))).unwrap(),
        good_icon
    );
    assert_eq!(
        std::fs::read_to_string(sha256_path(h.paths(), &pid, &v("1.0.0"))).unwrap(),
        good_v1_sha
    );
    assert_eq!(
        h.entry().package_sha256.as_deref(),
        Some(good_v1_sha.as_str())
    );

    // 3. 预览后关闭开发者模式，同版本安装失败且旧 1.0.0 完整保留。
    h.system.apply_plugin_revocations(&[], false).await.unwrap();
    let preview_before_off = h
        .system
        .preview_install(InstallSource::Package {
            path: evil_path.clone(),
        })
        .await
        .unwrap();
    h.system.set_system(None, Some(false)).await.unwrap();
    assert!(matches!(
        h.system.install_previewed(&preview_before_off.token).await,
        Err(PluginError::DeveloperModeRequired)
    ));
    assert_eq!(
        std::fs::read(h.paths().package_dir(&pid, &v("1.0.0")).join("main.js")).unwrap(),
        b"// good-v1"
    );
    assert_eq!(
        std::fs::read(h.paths().icon(&pid, &v("1.0.0"))).unwrap(),
        good_icon
    );
    assert_eq!(
        std::fs::read_to_string(sha256_path(h.paths(), &pid, &v("1.0.0"))).unwrap(),
        good_v1_sha
    );

    // 4. 升级到 2.0.0 后，1.0.0 成为 previous_version；尝试用被吊销的 1.0.0 覆盖失败，回退仍回到原 sha A。
    h.system.set_system(None, Some(true)).await.unwrap();
    let v2_path = h.sideload_file(
        "good-2.0.0.pfplugin",
        &make_pkg("2.0.0", b"// good-v2", true),
    );
    let p2 = h
        .system
        .preview_install(InstallSource::Package { path: v2_path })
        .await
        .unwrap();
    h.system.install_previewed(&p2.token).await.unwrap();
    assert_eq!(h.entry().previous_version.as_deref(), Some("1.0.0"));

    let evil_preview2 = h
        .system
        .preview_install(InstallSource::Package { path: evil_path })
        .await
        .unwrap();
    h.system
        .apply_plugin_revocations(std::slice::from_ref(&revoke_evil), false)
        .await
        .unwrap();
    assert!(matches!(
        h.system.install_previewed(&evil_preview2.token).await,
        Err(PluginError::Revoked {
            malicious: true,
            ..
        })
    ));
    let rolled = h.system.rollback(ID).await.unwrap();
    assert_eq!(rolled.version, "1.0.0");
    assert_eq!(
        std::fs::read(h.paths().package_dir(&pid, &v("1.0.0")).join("main.js")).unwrap(),
        b"// good-v1"
    );
    assert_eq!(
        h.entry().package_sha256.as_deref(),
        Some(good_v1_sha.as_str())
    );

    // 5. 待确认更新目录（pending_update）同样不被同版本恶意包覆盖，accept_update 仍激活原待确认包。
    h.system.apply_plugin_revocations(&[], false).await.unwrap();
    h.system.uninstall(ID).await.unwrap();
    let old_ts = NOW - 30 * 24 * HOUR_MS;
    let idx_v1 = board("1.0.0", &[NET_A]);
    let idx_v2_bytes = crate::package::tests::zip_of(&[
        (
            MANIFEST_FILE,
            manifest_json(ID, "1.1.0", &format!(r#", "permissions": [{NET_AB}]"#)).as_bytes(),
        ),
        ("main.js", b"// pending-good-v11"),
        (LICENSE_FILE, b"MIT"),
    ]);
    let idx_v2_sha = package::hex(&Sha256::digest(&idx_v2_bytes));
    h.publish(ID, KEY_A, &[("1.0.0", old_ts, &idx_v1)]);
    h.install_from_index(ID, "1.0.0").await;
    h.publish(
        ID,
        KEY_A,
        &[("1.0.0", old_ts, &idx_v1), ("1.1.0", old_ts, &idx_v2_bytes)],
    );
    assert_eq!(
        h.system.auto_update(NOW).await.unwrap(),
        [(
            ID.to_owned(),
            AutoUpdate::Pending {
                version: "1.1.0".into()
            }
        )]
    );
    // 即使先放好了一个新包、随后事务回滚，原 pending_update 目录与摘要也完整恢复。
    let stage_dir = h.paths().staging().join("rollback-pending");
    let fake_v2 = package::read_package(&make_pkg("1.1.0", b"// fake-v11", true)).unwrap();
    write_package(&stage_dir, &fake_v2).await.unwrap();
    let placed = place_package(h.paths(), &pid, &v("1.1.0"), &stage_dir)
        .await
        .unwrap();
    placed.rollback().await;
    remove_quietly(&stage_dir).await;

    let accepted = h.system.accept_update(ID).await.unwrap();
    assert_eq!(accepted.version, "1.1.0");
    assert_eq!(
        std::fs::read(h.paths().package_dir(&pid, &v("1.1.0")).join("main.js")).unwrap(),
        b"// pending-good-v11"
    );
    assert_eq!(
        h.entry().package_sha256.as_deref(),
        Some(idx_v2_sha.as_str())
    );
}

#[tokio::test]
async fn uninstall_removes_package_icon_and_data_but_keeps_instance_storage() {
    let h = Harness::new(false).await;
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &board("1.0.0", &[]))]);
    h.install_from_index(ID, "1.0.0").await;
    let storage = h.paths().storage(&id());
    let log = h.paths().log(&id());
    for path in [&storage, &log] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"{}").unwrap();
    }
    let instance_store = PluginPaths::instance_store_file(
        &h.data.path().join("game/versions/a/.petalfall/plugins"),
        &id(),
    );
    std::fs::create_dir_all(instance_store.parent().unwrap()).unwrap();
    std::fs::write(&instance_store, br#"{"kv_version": 1, "values": {}}"#).unwrap();

    h.system.uninstall(ID).await.unwrap();

    assert!(!h.registry().plugins.contains_key(ID));
    assert!(!package_root(h.paths(), &id()).exists());
    assert!(!icon_root(h.paths(), &id()).exists());
    assert!(!data_root(h.paths(), &id()).exists());
    assert!(!log.exists());
    assert!(instance_store.exists());
    assert!(matches!(
        h.system.uninstall(ID).await,
        Err(PluginError::NotFound { .. })
    ));
}

#[tokio::test]
async fn auto_update_needs_all_three_conditions() {
    for same_key in [true, false] {
        for subset in [true, false] {
            for aged in [true, false] {
                let h = Harness::new(false).await;
                let v1 = board("1.0.0", &[NET_A]);
                h.publish(ID, KEY_A, &[("1.0.0", NOW - 48 * HOUR_MS, &v1)]);
                h.install_from_index(ID, "1.0.0").await;

                let permissions: &[&str] = if subset { &[NET_A] } else { &[NET_A, NOTIFY] };
                let v2 = board("1.1.0", permissions);
                let published_at = if aged {
                    NOW - 24 * HOUR_MS
                } else {
                    NOW - 24 * HOUR_MS + 1
                };
                h.publish(
                    ID,
                    if same_key { KEY_A } else { KEY_B },
                    &[
                        ("1.0.0", NOW - 48 * HOUR_MS, &v1),
                        ("1.1.0", published_at, &v2),
                    ],
                );
                let downloads = h.index.downloads.load(Ordering::SeqCst);

                let outcomes = h.system.auto_update(NOW).await.unwrap();

                let case = format!("same_key={same_key} subset={subset} aged={aged}");
                let (_, outcome) = &outcomes[0];
                let entry = h.entry();
                if same_key && subset && aged {
                    assert_eq!(entry.version, "1.1.0", "{case}");
                } else {
                    assert_eq!(entry.version, "1.0.0", "{case}");
                }
                let expected = match (same_key, aged, subset) {
                    (false, _, _) => AutoUpdate::Skipped {
                        version: "1.1.0".into(),
                        reason: SkipReason::PublisherChanged,
                    },
                    (true, false, _) => AutoUpdate::Skipped {
                        version: "1.1.0".into(),
                        reason: SkipReason::TooRecent,
                    },
                    (true, true, false) => AutoUpdate::Pending {
                        version: "1.1.0".into(),
                    },
                    (true, true, true) => AutoUpdate::Installed {
                        version: "1.1.0".into(),
                    },
                };
                assert_eq!(outcome, &expected, "{case}");
                // 发布者或时间不对时连包都不下。
                let downloaded = h.index.downloads.load(Ordering::SeqCst) - downloads;
                assert_eq!(downloaded, usize::from(same_key && aged), "{case}");
            }
        }
    }
}

#[tokio::test]
async fn auto_update_does_nothing_while_the_system_is_off() {
    let h = Harness::new(false).await;
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &board("1.0.0", &[]))]);
    h.install_from_index(ID, "1.0.0").await;
    h.publish(
        ID,
        KEY_A,
        &[("1.1.0", NOW - 48 * HOUR_MS, &board("1.1.0", &[]))],
    );
    h.system.set_system(Some(false), None).await.unwrap();
    assert!(h.system.auto_update(NOW).await.unwrap().is_empty());
    assert_eq!(h.entry().version, "1.0.0");
}

#[tokio::test]
async fn re_enabling_follows_the_disabled_reason() {
    let h = Harness::new(false).await;
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &board("1.0.0", &[]))]);
    h.install_from_index(ID, "1.0.0").await;
    let disable = |reason: &'static str| {
        h.system
            .update_registry(Change::Plugin(ID.into()), move |registry| {
                let entry = registry.plugins.get_mut(ID).unwrap();
                entry.disabled_reason = Some(reason.to_owned());
                entry.crashes = vec![1, 2, 3];
                Ok(())
            })
    };

    disable(disabled::REVOKED_MALICIOUS).await.unwrap();
    assert!(matches!(
        h.system.set_enabled(ID, true).await,
        Err(PluginError::Revoked {
            malicious: true,
            ..
        })
    ));
    assert_eq!(
        h.entry().disabled_reason.as_deref(),
        Some(disabled::REVOKED_MALICIOUS)
    );
    // 恶意撤回的也不能经重新安装或授权绕过。
    assert!(matches!(
        h.system
            .preview_install(InstallSource::Index {
                id: ID.into(),
                version: "1.0.0".into()
            })
            .await,
        Err(PluginError::Revoked {
            malicious: true,
            ..
        })
    ));

    for reason in [disabled::CRASHED, disabled::REVOKED_DEFECT] {
        disable(reason).await.unwrap();
        let summary = h.system.set_enabled(ID, true).await.unwrap();
        assert_eq!(summary.status, PluginStatus::Ok, "{reason}");
        let entry = h.entry();
        assert_eq!(entry.disabled_reason, None);
        assert!(entry.crashes.is_empty());
    }

    disable("quarantined_by_review").await.unwrap();
    assert!(matches!(
        h.system.set_enabled(ID, true).await,
        Err(PluginError::Disabled { .. })
    ));

    let summary = h.system.set_enabled(ID, false).await.unwrap();
    assert!(!summary.enabled);
}

#[tokio::test]
async fn permissions_can_be_revoked_and_regranted_within_the_declaration() {
    let h = Harness::new(false).await;
    h.publish(
        ID,
        KEY_A,
        &[("1.0.0", NOW, &board("1.0.0", &[NET_AB, NOTIFY]))],
    );
    h.install_from_index(ID, "1.0.0").await;

    h.system
        .set_permission(ID, "network:*.cdn.example.org", false)
        .await
        .unwrap();
    h.system.set_permission(ID, "notify", false).await.unwrap();
    assert_eq!(keys(&h.entry().granted), ["network:api.example.org"]);

    let summary = h
        .system
        .set_permission(ID, "network:*.cdn.example.org", true)
        .await
        .unwrap();
    assert!(
        summary
            .permissions
            .iter()
            .any(|p| p.key == "network:*.cdn.example.org" && p.granted)
    );
    for undeclared in ["network:evil.example.net", "instances.read"] {
        assert!(matches!(
            h.system.set_permission(ID, undeclared, true).await,
            Err(PluginError::InvalidArgument(_))
        ));
    }
    assert!(matches!(
        h.system.set_permission(ID, "clipboard.read", false).await,
        Err(PluginError::InvalidArgument(_))
    ));
}

#[tokio::test]
async fn settings_are_checked_against_the_manifest() {
    let h = Harness::new(false).await;
    let manifest = r#"{"manifest_version": 1, "id": "org.example.board", "name": "公告板",
            "description": "显示公告。", "version": "1.0.0", "api": 1, "main": "main.js", "license": "MIT",
            "contributes": {"settings": [
                {"key": "compact", "type": "toggle", "title": "紧凑", "default": false},
                {"key": "limit", "type": "number", "title": "条数", "min": 1, "max": 20, "step": 1, "default": 5},
                {"key": "server", "type": "choice", "title": "服务器",
                 "options": [{"value": "main", "title": "主服"}, {"value": "test", "title": "测试服"}], "default": "main"}
            ]}}"#;
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &package_with(manifest, &[]))]);
    h.install_from_index(ID, "1.0.0").await;

    h.system
        .set_setting(ID, "compact", json!(true))
        .await
        .unwrap();
    h.system.set_setting(ID, "limit", json!(12)).await.unwrap();
    let summary = h
        .system
        .set_setting(ID, "server", json!("test"))
        .await
        .unwrap();
    assert_eq!(summary.settings_values["compact"], json!(true));
    assert_eq!(summary.settings_values["limit"], json!(12));
    assert_eq!(summary.settings_values["server"], json!("test"));

    for (key, value) in [
        ("compact", json!("yes")),
        ("limit", json!(21)),
        ("limit", json!("5")),
        ("server", json!("beta")),
        ("missing", json!(true)),
    ] {
        assert!(
            matches!(
                h.system.set_setting(ID, key, value.clone()).await,
                Err(PluginError::InvalidArgument(_))
            ),
            "{key} = {value}"
        );
    }
}

#[tokio::test]
async fn folder_plugins_are_registered_in_place_and_survive_uninstall() {
    let h = Harness::new(true).await;
    let folder = h.data.path().join("dev/board");
    let write = |rel: &str, bytes: &[u8]| {
        let path = folder.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    write(
        MANIFEST_FILE,
        manifest_json(ID, "0.1.0", r#", "icon": "icon.png""#).as_bytes(),
    );
    write("main.js", b"export function activate() {}");
    write(LICENSE_FILE, b"MIT");
    write("icon.png", &png(4));

    let preview = h
        .system
        .preview_install(InstallSource::Folder {
            path: folder.clone(),
        })
        .await
        .unwrap();
    assert_eq!(preview.source, source::FOLDER);
    assert!(!preview.signed);
    let summary = h.system.install_previewed(&preview.token).await.unwrap();
    assert_eq!(summary.source, source::FOLDER);
    let entry = h.entry();
    assert_eq!(entry.folder.as_deref(), Some(folder.as_path()));
    assert_eq!(entry.package_sha256, None);
    assert!(!package_root(h.paths(), &id()).exists());

    let icon = h.system.icon_png(ID).await.unwrap();
    let decoded = image::load_from_memory_with_format(&icon, image::ImageFormat::Png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (4, 4));

    h.system.uninstall(ID).await.unwrap();
    assert!(folder.join(MANIFEST_FILE).exists());
}

#[tokio::test]
async fn stale_or_malformed_tokens_are_refused() {
    let h = Harness::new(false).await;
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &board("1.0.0", &[]))]);
    let preview = h
        .system
        .preview_install(InstallSource::Index {
            id: ID.into(),
            version: "1.0.0".into(),
        })
        .await
        .unwrap();
    let staged_path = h.paths().staging().join(&preview.token).join(STAGED_FILE);
    let mut staged: Staged = serde_json::from_slice(&std::fs::read(&staged_path).unwrap()).unwrap();
    staged.created_at -= millis(STAGING_TTL) + 1;
    std::fs::write(&staged_path, serde_json::to_vec(&staged).unwrap()).unwrap();

    let expired = h
        .system
        .install_previewed(&preview.token)
        .await
        .unwrap_err();
    assert!(
        matches!(expired, PluginError::PreviewExpired),
        "{expired:?}"
    );
    assert_eq!(
        expired.to_string(),
        "参数无效：安装预览已过期，请重新选择插件"
    );
    assert!(!h.paths().staging().join(&preview.token).exists());
    assert!(h.registry().plugins.is_empty());
    for token in ["../../plugins", "ABCDEF", ""] {
        assert!(matches!(
            h.system.install_previewed(token).await,
            Err(PluginError::InvalidArgument(_))
        ));
    }
}

#[tokio::test]
async fn old_staging_is_cleaned() {
    let data = tempfile::tempdir().unwrap();
    let paths = PluginPaths::new(data.path());
    let stale = paths.staging().join("stale");
    std::fs::create_dir_all(&stale).unwrap();
    clean_staging(&paths, SystemTime::now()).await.unwrap();
    assert!(stale.exists());
    clean_staging(
        &paths,
        SystemTime::now() + STAGING_TTL + Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert!(!stale.exists());
}

#[tokio::test]
async fn place_package_rolls_back_aside_and_partial_files_on_failure() {
    let data = tempfile::tempdir().unwrap();
    let paths = PluginPaths::new(data.path());
    let pid = id();
    let ver1 = v("1.0.0");

    // 先落好 1.0.0 的旧包、图标与摘要。
    let old_dir = paths.package_dir(&pid, &ver1);
    std::fs::create_dir_all(&old_dir).unwrap();
    std::fs::write(old_dir.join("main.js"), b"old-main").unwrap();
    let old_icon = paths.icon(&pid, &ver1);
    std::fs::create_dir_all(old_icon.parent().unwrap()).unwrap();
    std::fs::write(&old_icon, b"old-icon").unwrap();
    let old_sha = sha256_path(&paths, &pid, &ver1);
    std::fs::write(&old_sha, "old-sha256").unwrap();

    // 场景一：第二步 rename(from -> target) 失败（暂存目录缺 package/），旧目录必须从 aside 恢复且不留 .replaced-*。
    let broken_stage1 = paths.staging().join("broken1");
    std::fs::create_dir_all(&broken_stage1).unwrap();
    assert!(
        place_package(&paths, &pid, &ver1, &broken_stage1)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(old_dir.join("main.js")).unwrap(), b"old-main");
    assert_eq!(std::fs::read(&old_icon).unwrap(), b"old-icon");
    assert_eq!(std::fs::read_to_string(&old_sha).unwrap(), "old-sha256");
    assert!(
        dir_names(&package_root(&paths, &pid))
            .await
            .iter()
            .all(|name| !name.starts_with(REPLACED_PREFIX))
    );

    // 场景二：包目录与图标已替换后，.sha256 替换失败（缺 package.sha256），三者均须恢复为旧版本。
    let broken_stage2 = paths.staging().join("broken2");
    std::fs::create_dir_all(broken_stage2.join(STAGED_PACKAGE_DIR)).unwrap();
    std::fs::write(
        broken_stage2.join(STAGED_PACKAGE_DIR).join("main.js"),
        b"new-main",
    )
    .unwrap();
    std::fs::write(broken_stage2.join(STAGED_ICON), b"new-icon").unwrap();
    assert!(
        place_package(&paths, &pid, &ver1, &broken_stage2)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(old_dir.join("main.js")).unwrap(), b"old-main");
    assert_eq!(std::fs::read(&old_icon).unwrap(), b"old-icon");
    assert_eq!(std::fs::read_to_string(&old_sha).unwrap(), "old-sha256");
    assert!(
        dir_names(&package_root(&paths, &pid))
            .await
            .iter()
            .all(|name| !name.starts_with(REPLACED_PREFIX))
    );
    assert!(
        dir_names(&icon_root(&paths, &pid))
            .await
            .iter()
            .all(|name| !name.starts_with(REPLACED_PREFIX))
    );

    // 场景三：全新版本 2.0.0 在 .sha256 步骤失败时，不得留下未登记的包目录与图标半成品。
    let ver2 = v("2.0.0");
    let broken_stage3 = paths.staging().join("broken3");
    std::fs::create_dir_all(broken_stage3.join(STAGED_PACKAGE_DIR)).unwrap();
    std::fs::write(
        broken_stage3.join(STAGED_PACKAGE_DIR).join("main.js"),
        b"v2-main",
    )
    .unwrap();
    std::fs::write(broken_stage3.join(STAGED_ICON), b"v2-icon").unwrap();
    assert!(
        place_package(&paths, &pid, &ver2, &broken_stage3)
            .await
            .is_err()
    );
    assert!(!paths.package_dir(&pid, &ver2).exists());
    assert!(!paths.icon(&pid, &ver2).exists());
    assert!(!sha256_path(&paths, &pid, &ver2).exists());
}

#[tokio::test]
async fn concurrent_install_previewed_with_same_token_preserves_installed_version() {
    let h = Harness::new(false).await;
    let bytes = board("1.0.0", &[NET_A]);
    h.publish(ID, KEY_A, &[("1.0.0", NOW, &bytes)]);
    h.install_from_index(ID, "1.0.0").await;

    let preview = h
        .system
        .preview_install(InstallSource::Index {
            id: ID.into(),
            version: "1.0.0".into(),
        })
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        h.system.install_previewed(&preview.token),
        h.system.install_previewed(&preview.token),
    );
    let ok_count = usize::from(first.is_ok()) + usize::from(second.is_ok());
    assert_eq!(
        ok_count, 1,
        "同一 token 并发安装只能成功一次：{first:?} / {second:?}"
    );
    let err = first.err().or_else(|| second.err()).unwrap();
    assert!(
        matches!(err, PluginError::PreviewExpired),
        "第二次并发调用应干净报凭据已过期：{err:?}"
    );
    // 已装版本目录、图标、摘要均保持完整，不留 .replaced-* 残留。
    assert!(
        h.paths()
            .package_dir(&id(), &v("1.0.0"))
            .join(MANIFEST_FILE)
            .is_file()
    );
    assert!(h.paths().icon(&id(), &v("1.0.0")).is_file());
    assert!(sha256_path(h.paths(), &id(), &v("1.0.0")).is_file());
    assert!(
        dir_names(&package_root(h.paths(), &id()))
            .await
            .iter()
            .all(|name| !name.starts_with(REPLACED_PREFIX))
    );
    assert_eq!(
        h.system.installed(ID).await.unwrap().manifest.version,
        v("1.0.0")
    );
}
