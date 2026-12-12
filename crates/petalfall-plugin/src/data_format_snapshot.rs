//! 落盘类型的快照守卫：改了插件系统写下的文件的形状，却忘了判断要不要加数据格式号时，这里的测试会挂。
//!
//! 覆盖两种文件：登记表 `plugins/plugins.json` 与键值文件（全局的 `plugins/data/<id>/storage.json` 与实例里的
//! `.petalfall/plugins/<id>.json` 同一形状）。样本在 `testdata/data-format/current/` 下：每个字段都填上非默认值，
//! 每一层都带一个不认识的键，`source` 与 `disabled_reason` 的每个取值都出现。
//!
//! 这两种文件都是旧版本不读的新文件，自带格式版本且永不升，所以没有加数据格式号。挂了怎么办：
//! - 快照比对挂了：落盘形状变了。只加了可缺省的字段时，把失败信息里的新内容更新进 `current/`；改了已有字段的类型
//!   或含义时，旧版本会读坏，按 docs/architecture.md 的「数据格式号」判断。
//! - 取值的测试挂了：`source` 或 `disabled` 加了取值，把它加进旁边的数组，样本随之变化，再按上一条判断。
//! - 格式常量的测试挂了：自带格式版本升了，旧版本会拒读或改名留存，按同一份规则判断数据格式号，再改登记值。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::model::{KV_VERSION, KvFile};
use crate::registry::{
    GrantRecord, PendingUpdate, REGISTRY_VERSION, Registry, RegistryEntry, disabled, source,
};

/// 自带格式版本的常量与登记值：常量一改就与登记值对不上，逼改动的人同步判断数据格式号。
const REGISTERED_FORMATS: [(&str, u64, u64); 2] = [
    ("REGISTRY_VERSION", REGISTRY_VERSION, 1),
    ("KV_VERSION", KV_VERSION, 1),
];

const SOURCES: [&str; 3] = [source::INDEX, source::PACKAGE, source::FOLDER];

const DISABLED_REASONS: [&str; 5] = [
    disabled::CRASHED,
    disabled::REVOKED_MALICIOUS,
    disabled::REVOKED_DEFECT,
    disabled::NEEDS_NEWER_LAUNCHER,
    disabled::DEVELOPER_MODE_OFF,
];

fn data_format_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join("data-format")
}

/// 把写出的字节与 `current/<sample_file>` 比对；不一致时把判断规则与新内容整份打在信息里。
fn assert_matches_snapshot(sample_file: &str, written: &[u8]) {
    let path = data_format_dir().join("current").join(sample_file);
    let written = std::str::from_utf8(written)
        .unwrap_or_else(|err| panic!("{sample_file} 写出的内容不是 UTF-8：{err}"));
    let expected = format!("{written}\n");
    // 工作树开着 autocrlf，检出的样本是 CRLF 行尾。
    let snapshot = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text.replace("\r\n", "\n")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => panic!("读不了快照样本 {}：{err}", path.display()),
    };
    let difference = match &snapshot {
        Some(text) if *text == expected => return,
        Some(_) => format!("与样本 {} 不一致", path.display()),
        None => format!("样本 {} 不存在（落盘文件改了名也算）", path.display()),
    };
    panic!(
        "落盘文件 {sample_file} 的形状变了：{difference}。\n\
         只加了可缺省的字段时，把下面的新内容更新进 current/；改了已有字段的类型或含义时，\n\
         按 docs/architecture.md 的「数据格式号」判断要不要加号。\n\
         ----- {sample_file} 新内容开始 -----\n\
         {expected}\
         ----- {sample_file} 新内容结束 -----"
    );
}

fn unknown(key: &str, value: Value) -> Map<String, Value> {
    Map::from_iter([(key.to_owned(), value)])
}

fn grant(kind: &str, hosts: &[&str]) -> GrantRecord {
    GrantRecord {
        kind: kind.to_owned(),
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        extra: unknown("granted_at", json!(1_733_000_000_000u64)),
    }
}

/// 第 `index` 个条目：来源与停用原因按下标轮换，保证每个取值都出现。
fn sample_entry(index: usize) -> RegistryEntry {
    let minor = index + 1;
    RegistryEntry {
        version: format!("1.{minor}.0"),
        enabled: index.is_multiple_of(2),
        source: SOURCES[index % SOURCES.len()].to_owned(),
        publisher_key: Some("RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4".to_owned()),
        granted: vec![
            grant("network", &["api.example.org", "*.cdn.example.org"]),
            grant("instances.read", &[]),
        ],
        disabled_reason: Some(DISABLED_REASONS[index].to_owned()),
        previous_version: Some(format!("1.{index}.0")),
        folder: Some(PathBuf::from("D:/Dev/plugins/notice-board")),
        package_sha256: Some(
            "56475aa75463474c0285df5dbf2bcab73da651358839e9b77481b2eab107708c".to_owned(),
        ),
        crashes: vec![1_733_000_100_000, 1_733_000_200_000],
        settings: Map::from_iter([
            ("show_closed".to_owned(), json!(true)),
            ("limit".to_owned(), json!(12)),
            ("board".to_owned(), json!("main")),
        ]),
        pending_update: Some(PendingUpdate {
            version: format!("1.{}.0", minor + 1),
            package_sha256: "24f6ed6acbfe1009c030d7ca567c33ca4830911498236b5561a6c82abec5de28"
                .to_owned(),
            added: vec![grant("open_url", &["docs.example.org"])],
            extra: unknown("downloaded_at", json!(1_733_000_300_000u64)),
        }),
        installed_at: Some(1_733_000_000_000),
        extra: unknown("pinned", json!(true)),
    }
}

fn registry_sample() -> Registry {
    let mut registry = Registry::empty();
    registry.system_enabled = true;
    registry.developer_mode = true;
    registry.extra = unknown("last_index_sync", json!(1_733_000_400_000u64));
    for index in 0..DISABLED_REASONS.len() {
        registry
            .plugins
            .insert(format!("org.example.plugin-{index}"), sample_entry(index));
    }
    registry
}

fn kv_sample() -> KvFile {
    KvFile {
        kv_version: KV_VERSION,
        values: Map::from_iter([
            ("last_seen".to_owned(), json!("2026-12-01T08:00:00Z")),
            ("counts".to_owned(), json!({"read": 3, "pinned": [1, 2]})),
        ]),
        extra: unknown("compacted_at", json!(1_733_000_500_000u64)),
    }
}

async fn written_registry(data_dir: &Path) -> Vec<u8> {
    registry_sample()
        .save(data_dir)
        .await
        .expect("样本登记表能写");
    std::fs::read(data_dir.join(crate::registry::REGISTRY_RELATIVE_PATH))
        .expect("能读回刚写的登记表")
}

#[tokio::test]
async fn plugins_json_matches_snapshot() {
    let data_dir = tempfile::tempdir().expect("能建临时目录");
    assert_matches_snapshot("plugins.json", &written_registry(data_dir.path()).await);
}

#[test]
fn plugin_kv_json_matches_snapshot() {
    let written = serde_json::to_vec_pretty(&kv_sample()).expect("样本能序列化");
    assert_matches_snapshot("plugin-kv.json", &written);
}

#[tokio::test]
async fn samples_read_back_unchanged() {
    let data_dir = tempfile::tempdir().expect("能建临时目录");
    written_registry(data_dir.path()).await;
    assert_eq!(
        Registry::load(data_dir.path()).expect("样本登记表能读"),
        registry_sample()
    );
    let kv = serde_json::to_vec_pretty(&kv_sample()).expect("样本能序列化");
    assert_eq!(
        serde_json::from_slice::<KvFile>(&kv).expect("样本键值文件能读"),
        kv_sample()
    );
}

#[test]
fn registry_sample_covers_every_source_and_disabled_reason() {
    let registry = registry_sample();
    let sources: Vec<&str> = registry
        .plugins
        .values()
        .map(|e| e.source.as_str())
        .collect();
    for value in SOURCES {
        assert!(sources.contains(&value), "样本缺来源 {value}");
    }
    let reasons: Vec<&str> = registry
        .plugins
        .values()
        .filter_map(|e| e.disabled_reason.as_deref())
        .collect();
    for value in DISABLED_REASONS {
        assert!(reasons.contains(&value), "样本缺停用原因 {value}");
    }
}

#[test]
fn format_constants_match_registered_values() {
    for (name, actual, registered) in REGISTERED_FORMATS {
        assert_eq!(
            actual, registered,
            "{name} 变了：自带格式版本的文件升版本，旧版本会拒读或改名留存，按 docs/architecture.md 的\
             「数据格式号」判断要不要给数据格式号加一，处理完再把这里的登记值改成新值"
        );
    }
}
