//! 插件登记表的读写：新版本写进去的字段与取值经这一版读写一遍原样保留；没装过插件时启动不写盘。

use std::path::{Path, PathBuf};

use petalfall_plugin::registry::{GrantRecord, REGISTRY_RELATIVE_PATH, REGISTRY_VERSION};
use petalfall_plugin::{Registry, RegistryEntry, RegistryError};
use serde_json::{Map, Value, json};

fn grant(kind: &str, hosts: &[&str]) -> GrantRecord {
    GrantRecord {
        kind: kind.to_owned(),
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        extra: Map::new(),
    }
}

/// 50 个插件、每个 4 项授权、可选字段都填上的登记表，接近装满插件的用户的表的大小。
/// 量冷启动读表耗时的门槛测试用它造表。
pub fn registry_with_50_plugins() -> Registry {
    let mut registry = Registry::empty();
    for index in 0..50u32 {
        let disabled = index % 5 == 0;
        let entry = RegistryEntry {
            version: format!("1.{index}.0"),
            enabled: !disabled,
            source: "index".to_owned(),
            // 与 minisign 公钥的 base64 等长。
            publisher_key: Some(format!("RWS{index:053}")),
            granted: vec![
                grant("network", &["api.example.org", "*.cdn.example.org"]),
                grant("instances.read", &[]),
                grant("notify", &[]),
                grant("open_url", &["example.org", "*.docs.example.org"]),
            ],
            disabled_reason: disabled.then(|| "user".to_owned()),
            previous_version: (index > 0).then(|| format!("1.{}.0", index - 1)),
            extra: Map::new(),
        };
        registry
            .plugins
            .insert(format!("org.example.plugin-{index:02}"), entry);
    }
    registry
}

fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join(REGISTRY_RELATIVE_PATH)
}

fn write_registry_file(data_dir: &Path, bytes: &[u8]) {
    let path = registry_path(data_dir);
    let parent = path.parent().expect("登记表路径有父目录");
    std::fs::create_dir_all(parent)
        .unwrap_or_else(|err| panic!("无法建目录 {}：{err}", parent.display()));
    std::fs::write(&path, bytes)
        .unwrap_or_else(|err| panic!("无法写测试登记表 {}：{err}", path.display()));
}

fn read_json(path: &Path) -> Value {
    let bytes =
        std::fs::read(path).unwrap_or_else(|err| panic!("无法读 {}：{err}", path.display()));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|err| panic!("{} 不是合法的 JSON：{err}", path.display()))
}

fn dir_entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("无法列目录 {}：{err}", dir.display()))
        .map(|entry| {
            entry
                .expect("目录项可读")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn temp_data_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("能建临时数据目录")
}

/// 比这一版新的落樱写出的表：顶层、条目、授权三层都有这一版不认识的键，
/// `source`、`disabled_reason`、授权的 `kind` 都是这一版不认识的取值。
fn registry_from_newer_launcher() -> Value {
    json!({
        "registry_version": 1,
        "last_index_sync": "2027-03-01T08:00:00Z",
        "index_mirrors": ["https://index.example.org", "https://mirror.example.net"],
        "plugins": {
            "org.example.notice-board": {
                "version": "1.4.0",
                "enabled": false,
                "source": "marketplace",
                "publisher_key": "RWS00000000000000000000000000000000000000000000000000001",
                "granted": [
                    {
                        "kind": "network",
                        "hosts": ["api.example.org", "*.cdn.example.org"],
                        "granted_at": "2027-02-11T09:30:00Z"
                    },
                    { "kind": "notify" },
                    { "kind": "clipboard.read", "scope": { "max_bytes": 4096, "formats": ["text"] } }
                ],
                "disabled_reason": "quarantined_by_review",
                "previous_version": "1.3.2",
                "pinned": true,
                "install_order": 3,
                "rating": 4.5
            },
            "org.example.hello": {
                "version": "0.1.0",
                "enabled": true,
                "source": "dev_folder",
                "granted": []
            }
        }
    })
}

#[test]
fn missing_file_loads_as_empty_registry_without_touching_disk() {
    let data_dir = temp_data_dir();

    let registry = Registry::load(data_dir.path()).expect("没有登记表时读出空表");

    assert_eq!(registry.registry_version, REGISTRY_VERSION);
    assert!(registry.plugins.is_empty());
    assert!(registry.extra.is_empty());
    assert_eq!(registry, Registry::empty());
    assert_eq!(dir_entries(data_dir.path()), Vec::<String>::new());
}

#[tokio::test]
async fn unknown_keys_and_values_survive_a_read_write_cycle() {
    let data_dir = temp_data_dir();
    let original = registry_from_newer_launcher();
    write_registry_file(
        data_dir.path(),
        &serde_json::to_vec_pretty(&original).expect("样本能序列化"),
    );

    let registry = Registry::load(data_dir.path()).expect("新版本写出的表能读");

    assert_eq!(
        registry.extra.get("last_index_sync"),
        Some(&json!("2027-03-01T08:00:00Z"))
    );
    let board = &registry.plugins["org.example.notice-board"];
    assert_eq!(board.version, "1.4.0");
    assert!(!board.enabled);
    assert_eq!(board.source, "marketplace");
    assert_eq!(
        board.disabled_reason.as_deref(),
        Some("quarantined_by_review")
    );
    assert_eq!(board.previous_version.as_deref(), Some("1.3.2"));
    assert_eq!(board.extra.get("pinned"), Some(&json!(true)));
    assert_eq!(board.extra.get("install_order"), Some(&json!(3)));
    assert_eq!(board.granted.len(), 3);
    assert_eq!(board.granted[0].kind, "network");
    assert_eq!(
        board.granted[0].hosts,
        vec!["api.example.org", "*.cdn.example.org"]
    );
    assert_eq!(
        board.granted[0].extra.get("granted_at"),
        Some(&json!("2027-02-11T09:30:00Z"))
    );
    assert_eq!(board.granted[1].kind, "notify");
    assert!(board.granted[1].hosts.is_empty());
    assert_eq!(board.granted[2].kind, "clipboard.read");
    assert_eq!(
        board.granted[2].extra.get("scope"),
        Some(&json!({ "max_bytes": 4096, "formats": ["text"] }))
    );
    assert_eq!(registry.plugins["org.example.hello"].source, "dev_folder");

    registry
        .save(data_dir.path())
        .await
        .expect("登记表能写回原处");

    assert_eq!(read_json(&registry_path(data_dir.path())), original);
}

#[tokio::test]
async fn save_creates_the_plugins_directory_and_leaves_only_the_registry() {
    let data_dir = temp_data_dir();
    let mut registry = Registry::empty();
    registry.plugins.insert(
        "org.example.hello".to_owned(),
        RegistryEntry {
            version: "0.1.0".to_owned(),
            enabled: true,
            source: "sideload".to_owned(),
            publisher_key: None,
            granted: vec![grant("notify", &[])],
            disabled_reason: None,
            previous_version: None,
            extra: Map::new(),
        },
    );

    registry
        .save(data_dir.path())
        .await
        .expect("plugins 目录不在时也能写");

    assert_eq!(dir_entries(data_dir.path()), vec!["plugins"]);
    assert_eq!(
        dir_entries(&data_dir.path().join("plugins")),
        vec!["plugins.json"]
    );
    assert_eq!(
        read_json(&registry_path(data_dir.path())),
        json!({
            "registry_version": 1,
            "plugins": {
                "org.example.hello": {
                    "version": "0.1.0",
                    "enabled": true,
                    "source": "sideload",
                    "granted": [{ "kind": "notify" }]
                }
            }
        })
    );
    assert_eq!(
        Registry::load(data_dir.path()).expect("刚写的表能读回"),
        registry
    );
}

#[tokio::test]
async fn fifty_plugin_registry_round_trips() {
    let data_dir = temp_data_dir();
    let registry = registry_with_50_plugins();

    registry.save(data_dir.path()).await.expect("50 条的表能写");
    let loaded = Registry::load(data_dir.path()).expect("50 条的表能读");

    assert_eq!(loaded, registry);
    assert_eq!(loaded.plugins.len(), 50);
    assert!(
        loaded
            .plugins
            .values()
            .all(|entry| entry.granted.len() == 4)
    );
    let first = &loaded.plugins["org.example.plugin-00"];
    assert!(!first.enabled);
    assert_eq!(first.disabled_reason.as_deref(), Some("user"));
    assert_eq!(first.previous_version, None);
    let last = &loaded.plugins["org.example.plugin-49"];
    assert!(last.enabled);
    assert_eq!(last.version, "1.49.0");
    assert_eq!(last.previous_version.as_deref(), Some("1.48.0"));
    let kinds: Vec<&str> = last.granted.iter().map(|g| g.kind.as_str()).collect();
    assert_eq!(kinds, ["network", "instances.read", "notify", "open_url"]);
}

#[test]
fn other_registry_versions_are_unsupported() {
    // 版本先于结构判：版本 2 的条目形状变了，也该报版本不受支持而不是字段错误。
    for (version, bytes) in [
        (
            2,
            br#"{"registry_version": 2, "plugins": {"org.example.a": {"shape": "changed"}}}"#
                .as_slice(),
        ),
        (0, br#"{"registry_version": 0}"#.as_slice()),
    ] {
        let data_dir = temp_data_dir();
        write_registry_file(data_dir.path(), bytes);

        let err = Registry::load(data_dir.path()).expect_err("别的格式版本应被拒");

        match err {
            RegistryError::UnsupportedVersion { path, found } => {
                assert_eq!(found, version);
                assert_eq!(path, registry_path(data_dir.path()));
            }
            other => panic!("版本 {version} 应判 UnsupportedVersion，实际：{other:?}"),
        }
    }
}

#[test]
fn malformed_registry_is_rejected() {
    let cases: [(&str, &[u8]); 7] = [
        ("空文件", b""),
        (
            "截断的 JSON",
            br#"{"registry_version": 1, "plugins": {"#,
        ),
        ("顶层是数组", b"[]"),
        ("缺格式版本", br#"{"plugins": {}}"#),
        ("格式版本是字符串", br#"{"registry_version": "1"}"#),
        ("格式版本是负数", br#"{"registry_version": -1}"#),
        (
            "条目字段类型不对",
            br#"{"registry_version": 1, "plugins": {"org.example.a": {"version": "1.0.0", "enabled": "yes", "source": "index"}}}"#,
        ),
    ];
    for (label, bytes) in cases {
        let data_dir = temp_data_dir();
        write_registry_file(data_dir.path(), bytes);

        let err = Registry::load(data_dir.path()).expect_err(label);

        match err {
            RegistryError::Malformed { path, reason } => {
                assert_eq!(path, registry_path(data_dir.path()), "{label}");
                assert!(!reason.is_empty(), "{label}：原因不该为空");
            }
            other => panic!("{label} 应判 Malformed，实际：{other:?}"),
        }
    }
}

#[test]
fn unreadable_registry_reports_io_error_with_its_path() {
    let data_dir = temp_data_dir();
    // 同名目录占住了登记表的位置：读得到「存在」却读不出内容，不能当成没装过插件。
    std::fs::create_dir_all(registry_path(data_dir.path())).expect("能建占位目录");

    let err = Registry::load(data_dir.path()).expect_err("读目录应失败");

    match err {
        RegistryError::Io { path, .. } => assert_eq!(path, registry_path(data_dir.path())),
        other => panic!("应判 Io，实际：{other:?}"),
    }
}
