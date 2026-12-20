use std::collections::BTreeMap;

use petalfall_base::minisign::{GeneratedKey, generate_key, sign_detached};
use petalfall_instance::IncompleteKind;
use petalfall_modpack::sync_manifest::{parse_sync_manifest, trusted_comment_for};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::read_seen;
use super::*;
use crate::config::PetalfallConfig;
use crate::modpack::{DiscardedImport, read_instance_modpack};
use crate::pack_sync::hash::Checksum;
use crate::pack_sync::model::VersionRef;
use crate::pack_sync::policy::FilePolicy;
use crate::pack_sync::store::{
    Established, FileOrigin, HashSource, LedgerFile, Lenient, PackRecord, Provenance,
    SYNC_STATE_FORMAT, save_state,
};

const SHA256_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA256_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHA1_A: &str = "1111111111111111111111111111111111111111";

fn no_revocation(_key: &SignerKey) -> bool {
    false
}

fn test_facade(root: &Path, modrinth_base: &str) -> Petalfall {
    Petalfall::for_test(
        PetalfallConfig::default(),
        root.join("data"),
        root.join("game"),
    )
    .with_modrinth_base(modrinth_base)
}

fn sign_manifest_json(
    manifest_url: &Url,
    key: &GeneratedKey,
    passphrase: &str,
    payload: &serde_json::Value,
) -> (Vec<u8>, String) {
    let bytes = serde_json::to_vec_pretty(payload).unwrap();
    let parsed = parse_sync_manifest(&bytes, manifest_url).unwrap();
    let comment = trusted_comment_for(&parsed);
    let sig = sign_detached(&key.secret, passphrase, &bytes, &comment).unwrap();
    (bytes, sig)
}

async fn mount_signed_manifest(
    server: &MockServer,
    route: &str,
    bytes: Vec<u8>,
    sig: String,
) -> Url {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{route}.minisig")))
        .respond_with(ResponseTemplate::new(200).set_body_string(sig))
        .mount(server)
        .await;
    Url::parse(&format!("{}{route}", server.uri())).unwrap()
}

fn sample_payload(base_uri: &str, name: &str, serial: u64) -> serde_json::Value {
    json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": {
            "id": "lotus-survival",
            "name": name,
            "summary": "服主维护的生存整合包"
        },
        "release": {
            "epoch": 1,
            "serial": serial,
            "version": format!("1.0.{serial}"),
            "notes": "首次发布"
        },
        "game": {
            "minecraft": "1.21.1",
            "loader": { "kind": "fabric", "version": "0.16.10" }
        },
        "recommended": {
            "memory_mb": 6144,
            "java_major": 21
        },
        "files_base": format!("{base_uri}/files/"),
        "groups": [
            { "id": "shaders", "name": "光影", "summary": "可选光影", "default": true },
            { "id": "audio", "name": "音效", "default": false }
        ],
        "files": [
            {
                "path": "mods/sodium.jar",
                "sha256": SHA256_A,
                "sha1": SHA1_A,
                "size": 1000,
                "downloads": ["https://cdn.modrinth.com/data/proj1/versions/v1/sodium.jar"]
            },
            {
                "path": "mods/custom-server.jar",
                "sha256": SHA256_B,
                "size": 2500,
                "group": "shaders"
            }
        ],
        "servers": [
            { "name": "星穹生存主服", "address": "mc.lotus.example.org:25565" },
            { "name": "备份节点", "address": "mc2.lotus.example.org" }
        ]
    })
}

fn write_minimal_instance_json(version_dir: &Path, name: &str) {
    let json_bytes = serde_json::to_vec_pretty(&json!({
        "id": name,
        "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "libraries": []
    }))
    .unwrap();
    std::fs::write(version_dir.join(format!("{name}.json")), json_bytes).unwrap();
}

fn sample_ledger(mods: &[&str]) -> SyncState {
    let files = mods
        .iter()
        .map(|name| LedgerFile {
            path: format!("mods/{name}"),
            origin: Lenient::Known(FileOrigin::Remote),
            policy: Lenient::Known(FilePolicy::Managed),
            pack: Checksum::sha1(SHA1_A),
            pack_size: 4,
            written: Checksum::sha1(SHA1_A),
            size: 4,
            mtime_ms: Some(1),
            sha512: None,
            sha1: Some(SHA1_A.to_owned()),
            provenance: Lenient::Known(Provenance::Platform),
            project_id: None,
            version_id: None,
            from_version: None,
            kept_away: false,
            extra: BTreeMap::new(),
        })
        .collect();
    SyncState {
        format: SYNC_STATE_FORMAT,
        established: Lenient::Known(Established::Import),
        established_at: 1_767_225_600_000,
        pack: PackRecord {
            platform: None,
            project_id: None,
            version: Some(VersionRef {
                version_id: "1:1".into(),
                name: Some("1.0.1".into()),
                version_number: Some("1.0.1".into()),
                published_at: None,
            }),
            sha512: None,
            size: None,
            hash_source: Lenient::Known(HashSource::Computed),
            minecraft: "1.21.1".into(),
            loader: None,
            extra: BTreeMap::new(),
        },
        files,
        extra: BTreeMap::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_counts_hosts_lan_http_and_revocation() {
    let pack_server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    let key = generate_key("pass").unwrap();
    let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
    let (bytes, sig) = sign_manifest_json(
        &url,
        &key,
        "pass",
        &sample_payload(&pack_server.uri(), "星穹测试服", 1),
    );
    mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            SHA1_A: {
                "id": "v1",
                "project_id": "proj1",
                "name": "0.6.0",
                "version_number": "0.6.0",
                "version_type": "release",
                "date_published": "2026-01-01T00:00:00Z",
                "status": "listed",
                "files": [{
                    "hashes": { "sha1": SHA1_A },
                    "url": "https://cdn.modrinth.com/data/proj1/versions/v1/sodium.jar",
                    "filename": "sodium.jar",
                    "primary": true,
                    "size": 1000
                }]
            }
        })))
        .mount(&modrinth)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri());
    let link = super::super::link::subscription_link(&url, &key.public);

    let preview = facade
        .preview_signed_subscription_with(&link, &no_revocation)
        .await
        .unwrap();
    assert_eq!(
        preview.digest,
        preview_digest(&url, true, &bytes, &key.public)
    );
    assert!(preview.platform_checked);
    assert_eq!(preview.platform_files.count, 1);
    assert_eq!(preview.platform_files.bytes, 1000);
    assert_eq!(preview.owner_files.count, 1);
    assert_eq!(preview.owner_files.bytes, 2500);
    assert_eq!(preview.owner_files.jars.len(), 1);
    assert_eq!(preview.owner_files.jars[0].path, "mods/custom-server.jar");
    assert_eq!(
        preview.owner_files.jars[0].group.as_deref(),
        Some("shaders")
    );
    assert_eq!(preview.hosts.len(), 1);
    assert!(
        !preview.hosts[0].encrypted,
        "wiremock 走 http，应标为不加密"
    );
    assert!(preview.hosts[0].lan, "127.0.0.1 应标为局域网");
    assert_eq!(preview.hosts[0].role, SignedHostRole::Manifest);
    assert_eq!(preview.suggested_name, "星穹测试服");
    assert_eq!(preview.groups.len(), 2);
    assert_eq!(preview.groups[0].files, 1);
    assert_eq!(preview.groups[0].bytes, 2500);
    assert_eq!(preview.servers.len(), 2);

    // 命中吊销列表时直接拒收。
    let revoked_key = key.public.clone();
    let err = facade
        .preview_signed_subscription_with(&link, &|k| *k == revoked_key)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::SignerRevoked)
    ));
}

const CF_SHA1_CORE: &str = "c000000000000000000000000000000000000001";
const CF_SHA1_SKY: &str = "c000000000000000000000000000000000000002";
const CF_SHA1_PLAIN: &str = "c000000000000000000000000000000000000003";

fn cf_file(
    path: &str,
    sha1: &str,
    size: u64,
    group: Option<&str>,
    file_id: u32,
    restricted: bool,
) -> serde_json::Value {
    let name = path.rsplit('/').next().unwrap();
    let mut file = json!({
        "path": path,
        "sha256": SHA256_A,
        "sha1": sha1,
        "size": size,
        "downloads": [format!(
            "https://edge.forgecdn.net/files/{}/{}/{name}",
            file_id / 1000,
            file_id % 1000
        )],
        "curseforge": { "project": file_id / 100, "file": file_id, "restricted": restricted },
    });
    if let Some(group) = group {
        file["group"] = json!(group);
    }
    file
}

/// 不属于任何组的受限文件一个、光影组里受限文件一个、音效组里不受限的 CurseForge 文件一个，外加服主自供一个。
fn restricted_payload(base_uri: &str) -> serde_json::Value {
    let mut payload = sample_payload(base_uri, "受限测试服", 1);
    payload["files"] = json!([
        cf_file("mods/core.jar", CF_SHA1_CORE, 300, None, 5_000_001, true),
        cf_file("shaderpacks/sky.zip", CF_SHA1_SKY, 400, Some("shaders"), 5_000_002, true),
        cf_file("mods/plain.jar", CF_SHA1_PLAIN, 500, Some("audio"), 5_000_003, false),
        { "path": "mods/custom-server.jar", "sha256": SHA256_B, "size": 2500 }
    ]);
    payload
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_counts_restricted_curseforge_files_and_curseforge_platform_files() {
    let pack_server = MockServer::start().await;
    let platform = MockServer::start().await;
    let key = generate_key("pass").unwrap();
    let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
    let (bytes, sig) =
        sign_manifest_json(&url, &key, "pass", &restricted_payload(&pack_server.uri()));
    mount_signed_manifest(&pack_server, "/manifest.json", bytes, sig).await;
    let cf_object = |id: u32, mod_id: u32, name: &str, sha1: &str, length: u64| {
        json!({
            "id": id,
            "modId": mod_id,
            "displayName": name,
            "fileName": name,
            "hashes": [{ "value": sha1, "algo": 1 }],
            "fileLength": length,
            "downloadUrl": null,
            "fileStatus": 4,
            "isAvailable": true,
        })
    };
    Mock::given(method("POST"))
        .and(path("/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [
            cf_object(5_000_001, 50_000, "core.jar", CF_SHA1_CORE, 300),
            cf_object(5_000_002, 50_000, "sky.zip", CF_SHA1_SKY, 400),
            cf_object(5_000_003, 50_000, "plain.jar", CF_SHA1_PLAIN, 500),
        ] })))
        .mount(&platform)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &platform.uri())
        .with_curseforge_key("test-key")
        .with_curseforge_base(platform.uri());
    let link = super::super::link::subscription_link(&url, &key.public);
    let preview = facade
        .preview_signed_subscription_with(&link, &no_revocation)
        .await
        .unwrap();

    assert_eq!(preview.restricted_files, 1);
    assert_eq!(
        preview
            .groups
            .iter()
            .map(|group| (group.id.as_str(), group.restricted_files))
            .collect::<Vec<_>>(),
        vec![("shaders", 1), ("audio", 0)]
    );
    assert!(preview.platform_checked);
    assert_eq!(preview.platform_files.count, 3);
    assert_eq!(preview.platform_files.bytes, 1200);
    assert_eq!(preview.owner_files.count, 1);
    assert_eq!(preview.owner_files.jars.len(), 1);
    assert_eq!(preview.owner_files.jars[0].path, "mods/custom-server.jar");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepare_requires_restricted_download_setting_for_selected_content() {
    let pack_server = MockServer::start().await;
    let key = generate_key("pass").unwrap();
    let url_a = Url::parse(&format!("{}/a/manifest.json", pack_server.uri())).unwrap();
    let (bytes_a, sig_a) = sign_manifest_json(
        &url_a,
        &key,
        "pass",
        &restricted_payload(&pack_server.uri()),
    );
    mount_signed_manifest(&pack_server, "/a/manifest.json", bytes_a.clone(), sig_a).await;
    // 受限文件只在默认不选的音效组里。
    let url_b = Url::parse(&format!("{}/b/manifest.json", pack_server.uri())).unwrap();
    let mut payload_b = sample_payload(&pack_server.uri(), "受限测试服", 1);
    payload_b["files"] = json!([cf_file(
        "resourcepacks/rain.zip",
        CF_SHA1_SKY,
        400,
        Some("audio"),
        5_000_004,
        true
    )]);
    let (bytes_b, sig_b) = sign_manifest_json(&url_b, &key, "pass", &payload_b);
    mount_signed_manifest(&pack_server, "/b/manifest.json", bytes_b.clone(), sig_b).await;

    let dir = tempfile::tempdir().unwrap();
    // 这条路径不该向任何平台发请求，平台地址指向不可达端口。
    let mut facade = test_facade(dir.path(), "http://127.0.0.1:9");
    let request = |url: &Url, bytes: &[u8]| SubscribeSignedRequest {
        link: super::super::link::subscription_link(url, &key.public),
        digest: preview_digest(url, true, bytes, &key.public),
        name: Some("受限测试服".into()),
        groups: vec!["shaders".into()],
        pin_servers: vec![],
        mode: SignedMode::Auto,
    };

    // 1. 设置关着：不属于任何组的与选中光影组里的各一个，共 2 个；不建实例目录。
    let err = facade
        .prepare_signed_subscription_with(&request(&url_a, &bytes_a), &no_revocation)
        .await
        .err()
        .expect("所选内容有受限的 CurseForge 文件且设置关着时应拒绝");
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::RestrictedFilesDisabled { count: 2 })
    ));
    assert!(!dir.path().join("game/versions/受限测试服").exists());

    // 2. 受限文件只在没选的组里：照常通过。
    let prepared = facade
        .prepare_signed_subscription_with(&request(&url_b, &bytes_b), &no_revocation)
        .await
        .unwrap();
    assert_eq!(prepared.name(), "受限测试服");

    // 3. 设置开着：通过。
    facade.set_download_restricted_curseforge_files(true);
    let prepared = facade
        .prepare_signed_subscription_with(&request(&url_a, &bytes_a), &no_revocation)
        .await
        .unwrap();
    assert_eq!(prepared.groups, vec!["shaders".to_owned()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_stale_digest_fails_and_full_subscribe_writes_isolation_binding_seen_and_pins() {
    let pack_server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    let key = generate_key("pass").unwrap();
    let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
    let (bytes, sig) = sign_manifest_json(
        &url,
        &key,
        "pass",
        &sample_payload(&pack_server.uri(), "星穹测试服", 1),
    );
    mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

    let dir = tempfile::tempdir().unwrap();
    let mut facade = test_facade(dir.path(), &modrinth.uri());
    let link = super::super::link::subscription_link(&url, &key.public);

    // 1. 摘要不符（包括预览时为公网、提交时升级为局域网的场景）均报 signed_preview_stale。
    let stale_req = SubscribeSignedRequest {
        link: link.clone(),
        digest: preview_digest(&url, false, &bytes, &key.public),
        name: Some("我的签名服".into()),
        groups: vec!["shaders".into()],
        pin_servers: vec![0],
        mode: SignedMode::Auto,
    };
    let err = facade
        .prepare_signed_subscription_with(&stale_req, &no_revocation)
        .await
        .err()
        .expect("局域网标记升级后摘要不符应失败");
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::PreviewStale)
    ));

    // 2. 正确摘要通过准备并建实例。
    let digest = preview_digest(&url, true, &bytes, &key.public);
    let req = SubscribeSignedRequest {
        link: link.clone(),
        digest,
        name: Some("我的签名服".into()),
        groups: vec!["shaders".into()],
        pin_servers: vec![0, 1],
        mode: SignedMode::Ask,
    };
    let prepared = facade
        .prepare_signed_subscription_with(&req, &no_revocation)
        .await
        .unwrap();
    assert_eq!(prepared.name(), "我的签名服");

    let outcome = facade
        .execute_signed_subscription_with(
            prepared,
            "task-sub-1",
            None,
            None,
            async |_p, name, version_dir, _m, _stage, _hold| {
                write_minimal_instance_json(version_dir, name);
                Ok(2)
            },
            async |p, name, signed| {
                // 假甲段：绑定与 seen 应在两路开跑前落盘，applied 初始为 None。
                let version_dir = p.existing_instance_dir(name).await?;
                let binding = read_binding(&version_dir).await?.expect("绑定应已写入");
                assert!(binding.applied.is_none());
                assert!(
                    read_seen(&version_dir, &signed.signer, &url)
                        .await?
                        .is_some()
                );
                Ok((version_dir, signed.manifest.release.stamp.clone()))
            },
            async |_p, _name, (version_dir, stamp)| {
                let mut binding = read_binding(&version_dir).await?.expect("绑定应已写入");
                binding.applied = Some(stamp);
                write_binding(&version_dir, &binding).await?;
                Ok(())
            },
        )
        .await
        .unwrap();

    assert_eq!(outcome.instance_id, "我的签名服");
    assert_eq!(
        outcome.missing_assets, 2,
        "基础安装放过的资源文件数要带出来"
    );
    // 版本隔离必须为 Enabled。
    let settings = VersionSettingsStore::for_version_dir(&outcome.version_dir)
        .load()
        .await
        .unwrap();
    assert_eq!(settings.isolation, IsolationOverride::Enabled);
    // 不写 modpack.json。
    assert!(
        read_instance_modpack(&outcome.version_dir)
            .await
            .unwrap()
            .is_none()
    );
    // 未完成标记已清除。
    assert!(
        MarkerStore::for_version_dir(&outcome.version_dir)
            .load()
            .await
            .unwrap()
            .is_none()
    );
    // 绑定与 seen 均已落盘。
    let binding = read_binding(&outcome.version_dir).await.unwrap().unwrap();
    assert_eq!(binding.mode, SignedMode::Ask);
    assert_eq!(binding.groups, vec!["shaders".to_owned()]);
    assert!(binding.allow_lan);
    assert_eq!(binding.recommended_memory_mb, Some(6144));
    assert_eq!(binding.java_major, Some(21));

    // 固定服务器合并：预先放一个同地址不同大小写的条目，不重复添加，只追加新地址。
    facade
        .set_pinned_servers(vec![PinnedServer {
            name: "已有条".into(),
            address: "MC.LOTUS.EXAMPLE.ORG".into(),
            instance: Some("旧实例".into()),
        }])
        .unwrap();
    let changed = merge_pinned_servers(&mut facade, &outcome.pinned_servers).unwrap();
    assert!(changed);
    let pinned = facade.pinned_servers();
    assert_eq!(pinned.len(), 2);
    assert_eq!(pinned[0].name, "已有条");
    assert_eq!(pinned[1].address, "mc2.lotus.example.org");
    assert_eq!(pinned[1].instance.as_deref(), Some("我的签名服"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_failure_writes_incomplete_marker_and_cleans_up() {
    let pack_server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    let key = generate_key("pass").unwrap();
    let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
    let (bytes, sig) = sign_manifest_json(
        &url,
        &key,
        "pass",
        &sample_payload(&pack_server.uri(), "失败测试服", 1),
    );
    mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri());
    let link = super::super::link::subscription_link(&url, &key.public);
    let req = SubscribeSignedRequest {
        link,
        digest: preview_digest(&url, true, &bytes, &key.public),
        name: Some("失败实例".into()),
        groups: vec![],
        pin_servers: vec![],
        mode: SignedMode::Auto,
    };
    let prepared = facade
        .prepare_signed_subscription_with(&req, &no_revocation)
        .await
        .unwrap();
    let created = prepared.dir_created();
    let saw_marker = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_marker_clone = saw_marker.clone();

    let err = facade
        .execute_signed_subscription_with(
            prepared,
            "task-fail-9",
            None,
            None,
            async |_p, _name, version_dir, _m, _stage, _hold| {
                let marker = MarkerStore::for_version_dir(version_dir)
                    .load()
                    .await?
                    .expect("建目录后应先写下未完成标记");
                if matches!(
                    marker.kind,
                    IncompleteKind::Modpack { ref task_id } if task_id == "task-fail-9"
                ) {
                    saw_marker_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                Err(SignedSyncError::Unreachable {
                    url: "http://mock/fail".into(),
                    reason: "模拟中途失败".into(),
                }
                .into())
            },
            async |_p, _n, _s| Ok(()),
            async |_p, _n, ()| Ok(()),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::Unreachable { .. })
    ));
    assert!(saw_marker.load(std::sync::atomic::Ordering::SeqCst));
    assert!(created.get());
    assert!(!dir.path().join("game/versions/失败实例").exists());
    // 失败路径已自删目录，再次 discard 幂等返回 AlreadyGone。
    assert_eq!(
        facade
            .discard_modpack_import("失败实例", &created)
            .await
            .unwrap(),
        DiscardedImport::AlreadyGone
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_starts_pack_fetch_before_base_install_finishes() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let pack_server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    let key = generate_key("pass").unwrap();
    let url = Url::parse(&format!("{}/manifest.json", pack_server.uri())).unwrap();
    let (bytes, sig) = sign_manifest_json(
        &url,
        &key,
        "pass",
        &sample_payload(&pack_server.uri(), "并行测试服", 1),
    );
    mount_signed_manifest(&pack_server, "/manifest.json", bytes.clone(), sig).await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri());
    let link = super::super::link::subscription_link(&url, &key.public);
    let req = SubscribeSignedRequest {
        link,
        digest: preview_digest(&url, true, &bytes, &key.public),
        name: Some("并行实例".into()),
        groups: vec![],
        pin_servers: vec![],
        mode: SignedMode::Auto,
    };
    let prepared = facade
        .prepare_signed_subscription_with(&req, &no_revocation)
        .await
        .unwrap();

    let fetch_started = tokio::sync::Notify::new();
    let base_done = AtomicBool::new(false);
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        facade.execute_signed_subscription_with(
            prepared,
            "task-par-1",
            None,
            None,
            async |_p, name, version_dir, _m, _stage, _hold| {
                // 基础安装等甲段开跑才收尾：两路先后跑的话这里永远等不到。
                fetch_started.notified().await;
                write_minimal_instance_json(version_dir, name);
                base_done.store(true, Ordering::SeqCst);
                Ok(0)
            },
            async |_p, _name, _signed| {
                let base_finished_first = base_done.load(Ordering::SeqCst);
                fetch_started.notify_one();
                Ok(base_finished_first)
            },
            async |_p, _name, base_finished_first| {
                assert!(!base_finished_first, "甲段开跑时基础安装不该已经完成");
                assert!(base_done.load(Ordering::SeqCst), "乙段要等基础安装完成");
                Ok(())
            },
        ),
    )
    .await
    .expect("整合包文件的下载要与基础安装同时开跑")
    .unwrap();

    assert!(
        MarkerStore::for_version_dir(&outcome.version_dir)
            .load()
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resubscribe_replaces_signer_and_keeps_instance_files_and_ledger() {
    let pack_server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    let old_key = generate_key("old").unwrap();
    let new_key = generate_key("new").unwrap();
    let old_url = Url::parse(&format!("{}/old/manifest.json", pack_server.uri())).unwrap();
    let new_url = Url::parse(&format!("{}/new/manifest.json", pack_server.uri())).unwrap();
    let (old_bytes, old_sig) = sign_manifest_json(
        &old_url,
        &old_key,
        "old",
        &sample_payload(&pack_server.uri(), "旧服", 2),
    );
    let mut new_payload = sample_payload(&pack_server.uri(), "新服", 5);
    new_payload["groups"] = json!([
        { "id": "shaders", "name": "光影", "summary": "可选光影", "default": true },
        { "id": "audio", "name": "音效", "default": false },
        { "id": "extra", "name": "扩展纹理", "default": true }
    ]);
    let (new_bytes, new_sig) = sign_manifest_json(&new_url, &new_key, "new", &new_payload);
    mount_signed_manifest(&pack_server, "/old/manifest.json", old_bytes, old_sig).await;
    mount_signed_manifest(
        &pack_server,
        "/new/manifest.json",
        new_bytes.clone(),
        new_sig,
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri());
    let version_dir = dir.path().join("game/versions/我的服");
    std::fs::create_dir_all(version_dir.join("config")).unwrap();
    write_minimal_instance_json(&version_dir, "我的服");
    std::fs::write(version_dir.join("config/player.toml"), b"keep = true").unwrap();

    let ledger = sample_ledger(&["sodium.jar"]);
    save_state(&version_dir, &ledger).await.unwrap();
    write_binding(
        &version_dir,
        &SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: old_url.to_string(),
            signer: old_key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Ask,
            groups: vec!["audio".into()],
            known_groups: vec!["shaders".into(), "audio".into()],
            confirmed_hosts: vec![],
            allow_lan: true,
            paused: true,
            applied: Some(crate::pack_signed::ReleaseStamp {
                epoch: 1,
                serial: 2,
            }),
            recommended_memory_mb: Some(4096),
            java_major: Some(17),
            subscribed_at: 100,
            checked_at_ms: None,
        },
    )
    .await
    .unwrap();

    let new_link = super::super::link::subscription_link(&new_url, &new_key.public);
    let resub_preview = facade
        .preview_signed_resubscribe_with("我的服", &new_link, &no_revocation)
        .await
        .unwrap();
    assert_eq!(resub_preview.old_signer.key, old_key.public.as_base64());
    assert_eq!(resub_preview.next.signer.key, new_key.public.as_base64());

    // 模拟 DNS 重绑定升级局域网：以 allow_lan = false 算出的旧摘要提交必须被拒。
    let lan_escalated_err = facade
        .resubscribe_signed_with(
            "我的服",
            &new_link,
            &preview_digest(&new_url, false, &new_bytes, &new_key.public),
            &no_revocation,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        lan_escalated_err,
        CoreError::SignedSync(SignedSyncError::PreviewStale)
    ));

    let status = facade
        .resubscribe_signed_with(
            "我的服",
            &new_link,
            &resub_preview.next.digest,
            &no_revocation,
        )
        .await
        .unwrap();
    assert_eq!(status.signer.key, new_key.public.as_base64());
    assert_eq!(status.manifest_url, new_url.to_string());
    assert_eq!(status.mode, SignedMode::Ask, "应保留玩家原更新模式");
    assert!(!status.paused, "重新订阅后应清掉旧暂停态");
    assert_eq!(status.seen_serial, Some(5));
    // 已知且曾被玩家主动取消勾选的默认组（shaders）不得被重新勾回；新增默认组（extra）应默认勾选。
    assert_eq!(
        status.selected_groups,
        vec!["audio".to_owned(), "extra".to_owned()]
    );
    // 新清单尚未应用（applied = None），应保留旧已应用清单的推荐内存与 Java 主版本。
    let updated_binding = read_binding(&version_dir).await.unwrap().unwrap();
    assert!(updated_binding.applied.is_none());
    assert_eq!(updated_binding.recommended_memory_mb, Some(4096));
    assert_eq!(updated_binding.java_major, Some(17));
    // 实例文件与归属账本原样不动。
    assert_eq!(
        std::fs::read(version_dir.join("config/player.toml")).unwrap(),
        b"keep = true"
    );
    assert_eq!(load_state(&version_dir).await.unwrap(), Some(ledger));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsubscribe_disables_ledger_mods_only_and_clears_state() {
    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), "http://127.0.0.1:1");
    let version_dir = dir.path().join("game/versions/退订测试");
    std::fs::create_dir_all(version_dir.join("mods")).unwrap();
    std::fs::create_dir_all(version_dir.join("config")).unwrap();
    write_minimal_instance_json(&version_dir, "退订测试");
    VersionSettingsStore::for_version_dir(&version_dir)
        .save(&VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        })
        .await
        .unwrap();

    std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack").unwrap();
    std::fs::write(version_dir.join("mods/player-own.jar"), b"mine").unwrap();
    std::fs::write(version_dir.join("config/options.toml"), b"a = 1").unwrap();

    save_state(&version_dir, &sample_ledger(&["pack-a.jar"]))
        .await
        .unwrap();
    let key = generate_key("pass").unwrap();
    write_binding(
        &version_dir,
        &SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.example/manifest.json".into(),
            signer: key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec![],
            known_groups: vec![],
            confirmed_hosts: vec![],
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1,
            checked_at_ms: None,
        },
    )
    .await
    .unwrap();

    facade.unsubscribe_signed("退订测试", true).await.unwrap();

    // 绑定、SIGNED_DIR 与归属账本均已删除。
    assert!(read_binding(&version_dir).await.unwrap().is_none());
    assert!(load_state(&version_dir).await.unwrap().is_none());
    // 账本里的 Mod 改为停用名，玩家自己的 Mod 与配置文件不动。
    assert!(!version_dir.join("mods/pack-a.jar").exists());
    assert!(version_dir.join("mods/pack-a.jar.disabled").is_file());
    assert!(version_dir.join("mods/player-own.jar").is_file());
    assert_eq!(
        std::fs::read(version_dir.join("config/options.toml")).unwrap(),
        b"a = 1"
    );
}

#[test]
fn suggest_instance_name_handles_illegal_reserved_and_long_names() {
    assert_eq!(
        suggest_instance_name("星穹:生存/服?", "lotus"),
        "星穹生存服"
    );
    assert_eq!(suggest_instance_name("CON", "lotus-pack"), "lotus-pack");
    assert_eq!(suggest_instance_name("...", "///"), FALLBACK_INSTANCE_NAME);
    // 含零宽字符与诱骗链接的名称不得直出：零宽剔除、诱骗名称退回 pack_id。
    assert_eq!(
        suggest_instance_name("星\u{200B}穹\u{FEFF}服", "lotus"),
        "星穹服"
    );
    assert_eq!(
        suggest_instance_name("访问 microsoft.com/link 领披风", "lotus-pack"),
        "lotus-pack"
    );
    let long = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五";
    let suggested = suggest_instance_name(long, "lotus");
    assert!(check_name_format(&suggested).is_ok());
    assert!(suggested.encode_utf16().count() <= MAX_NAME_UNITS);
}

#[test]
fn third_party_text_sanitization_filters_zero_width_login_impersonation_and_commands() {
    // 零宽与 BiDi 剔除后仍可识别拆字的登录链接与设备码。
    assert_eq!(
        sanitize_single_line("请访问 micro\u{200B}soft。com/link 领取奖励"),
        THIRD_PARTY_HIDDEN
    );
    assert_eq!(
        sanitize_single_line("ｍｉｃｒｏｓｏｆｔ．ｃｏｍ／ｄｅｖｉｃｅｌｏｇｉｎ"),
        THIRD_PARTY_HIDDEN
    );
    assert_eq!(
        sanitize_single_line("登录\u{00AD}代码 A\u{200C}BCD-1234"),
        THIRD_PARTY_HIDDEN
    );
    assert_eq!(
        sanitize_single_line("输入微软验证码 ABCD1234 激活"),
        THIRD_PARTY_HIDDEN
    );
    // 繁体写法的上下文词逐个生效。
    for raw in [
        "微軟 ABCD1234",
        "登入 ABCD1234",
        "登錄 ABCD1234",
        "代碼 ABCD1234",
        "驗證 ABCD1234",
        "輸入 ABCD1234",
        "領取披風 ABCD-1234",
    ] {
        assert_eq!(sanitize_single_line(raw), THIRD_PARTY_HIDDEN, "{raw}");
    }
    // 纯版本号与整合包简称无登录上下文不受误伤。
    assert_eq!(
        sanitize_single_line("ATM10 BETTERMC 1.21.1"),
        "ATM10 BETTERMC 1.21.1"
    );

    // 系统命令骗局（含全角与零宽拆字）整段隐藏。
    assert_eq!(
        sanitize_single_line("按 Ｗｉｎ＋Ｒ 粘贴 p\u{FEFF}owershell -enc xxx"),
        THIRD_PARTY_HIDDEN
    );
    assert_eq!(
        sanitize_multiline("更新说明\n请运行 cmd.exe /c foo"),
        THIRD_PARTY_HIDDEN
    );

    // 官方与产品冒充字样逐字遮罩（含零宽拆字与大小写）。
    assert_eq!(
        sanitize_single_line("落\u{200D}樱官方生存服"),
        "＊＊官方生存服"
    );
    assert_eq!(
        sanitize_single_line("Petalfall 客服主服"),
        "＊＊＊＊＊＊＊＊＊ ＊＊主服"
    );
    assert_eq!(sanitize_single_line("落櫻與微軟聯名"), "＊＊與＊＊聯名");
    assert_eq!(
        sanitize_multiline("第一行\nMicrosoft 安全中心通知"),
        "第一行\n＊＊＊＊＊＊＊＊＊ ＊＊＊＊通知"
    );
}

#[test]
fn preview_digest_changes_with_url_and_allow_lan() {
    let key = generate_key("pass").unwrap();
    let url_a = Url::parse("https://pack.example.org/manifest.json").unwrap();
    let url_b = Url::parse("https://mirror.example.org/manifest.json").unwrap();
    let bytes = br#"{"format":"petalfall-sync"}"#;

    let d_public = preview_digest(&url_a, false, bytes, &key.public);
    let d_lan = preview_digest(&url_a, true, bytes, &key.public);
    let d_other_url = preview_digest(&url_b, false, bytes, &key.public);

    assert_ne!(d_public, d_lan, "allow_lan 变化必须改变确认摘要");
    assert_ne!(d_public, d_other_url, "清单 URL 变化必须改变确认摘要");
}

#[tokio::test]
async fn collect_preview_hosts_marks_hosts_only_entry_unencrypted_when_manifest_is_http() {
    let payload = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "demo", "name": "示例" },
        "release": { "epoch": 1, "serial": 1 },
        "game": { "minecraft": "1.21.1" },
        "hosts": ["mirror.example.org"],
        "files": []
    });
    let http_url = Url::parse("http://127.0.0.1:8080/manifest.json").unwrap();
    let manifest_http =
        parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &http_url).unwrap();
    let http_hosts = collect_preview_hosts(&http_url, &manifest_http, true).await;
    let mirror_http = http_hosts
        .iter()
        .find(|h| h.host == "mirror.example.org")
        .expect("应列出 hosts 声明的镜像主机");
    assert!(
        !mirror_http.encrypted,
        "清单走 http 且 hosts 主机无明确 https 来源时不得误标加密"
    );

    let https_url = Url::parse("https://pack.example.org/manifest.json").unwrap();
    let manifest_https =
        parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &https_url).unwrap();
    let https_hosts = collect_preview_hosts(&https_url, &manifest_https, false).await;
    let mirror_https = https_hosts
        .iter()
        .find(|h| h.host == "mirror.example.org")
        .expect("应列出 hosts 声明的镜像主机");
    assert!(mirror_https.encrypted);
}

#[tokio::test]
async fn collect_hosts_skip_http_urls_under_https_manifest() {
    let https_url = Url::parse("https://pack.example.org/manifest.json").unwrap();
    let payload = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "demo", "name": "示例" },
        "release": { "epoch": 1, "serial": 1 },
        "game": { "minecraft": "1.21.1" },
        "hosts": ["files.example.org"],
        "files": [{
            "path": "mods/a.jar",
            "sha256": "a".repeat(64),
            "size": 1,
            "downloads": ["https://files.example.org/a.jar"]
        }]
    });
    let mut manifest =
        parse_sync_manifest(&serde_json::to_vec(&payload).unwrap(), &https_url).unwrap();
    // 解析只核对主机是否在表内，不看协议；直接放进 http 地址与 http 基址，只测主机收集这一步。
    manifest.files[0]
        .downloads
        .insert(0, Url::parse("http://mirror.example.org/a.jar").unwrap());
    manifest.files_base = Some(Url::parse("http://base.example.org/files/").unwrap());

    let hosts = collect_preview_hosts(&https_url, &manifest, false).await;
    let files = hosts
        .iter()
        .find(|h| h.host == "files.example.org")
        .expect("应列出 https 地址的文件主机");
    assert!(files.encrypted);
    assert!(
        hosts
            .iter()
            .all(|h| h.host != "mirror.example.org" && h.host != "base.example.org"),
        "HTTPS 清单下只用 http 的主机不会被请求，不应列出：{hosts:?}"
    );
    assert!(
        hosts.iter().all(|h| h.encrypted),
        "HTTPS 清单下不应列出不加密的主机：{hosts:?}"
    );

    assert_eq!(
        collect_confirmed_hosts(&https_url, &manifest),
        vec!["files.example.org".to_owned()]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsubscribe_keeps_binding_intact_when_pre_commit_cleanup_fails() {
    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), "http://127.0.0.1:1");
    let version_dir = dir.path().join("game/versions/退订失败回滚");
    std::fs::create_dir_all(version_dir.join("mods")).unwrap();
    write_minimal_instance_json(&version_dir, "退订失败回滚");
    VersionSettingsStore::for_version_dir(&version_dir)
        .save(&VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack").unwrap();
    save_state(&version_dir, &sample_ledger(&["pack-a.jar"]))
        .await
        .unwrap();
    let key = generate_key("pass").unwrap();
    write_binding(
        &version_dir,
        &SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.example/manifest.json".into(),
            signer: key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec![],
            known_groups: vec![],
            confirmed_hosts: vec![],
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1,
            checked_at_ms: None,
        },
    )
    .await
    .unwrap();

    // 在 sync-journal.json 位置放一个目录使 remove_file 确定性失败（跨平台），
    // 核验最后提交点 pack-sync-signed.json 仍完好且刚停用的 Mod 已被回滚恢复。
    let journal_dir = meta_dir(&version_dir).join(SYNC_JOURNAL_FILE);
    std::fs::create_dir_all(&journal_dir).unwrap();

    let err = facade
        .unsubscribe_signed("退订失败回滚", true)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Base(petalfall_base::Error::Io { .. })
    ));
    assert!(
        read_binding(&version_dir).await.unwrap().is_some(),
        "清理前期步骤失败时不得先删掉 pack-sync-signed.json"
    );
    assert!(
        version_dir.join("mods/pack-a.jar").is_file(),
        "绑定仍在位时应安全回滚已停用 Mod"
    );
    assert!(!version_dir.join("mods/pack-a.jar.disabled").exists());
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsubscribe_retry_after_seen_lock_still_disables_all_managed_mods() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), "http://127.0.0.1:1");
    let version_dir = dir.path().join("game/versions/退订重试");
    std::fs::create_dir_all(version_dir.join("mods")).unwrap();
    write_minimal_instance_json(&version_dir, "退订重试");
    VersionSettingsStore::for_version_dir(&version_dir)
        .save(&VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack-a").unwrap();
    std::fs::write(version_dir.join("mods/pack-b.jar"), b"pack-b").unwrap();
    save_state(&version_dir, &sample_ledger(&["pack-a.jar", "pack-b.jar"]))
        .await
        .unwrap();

    let key = generate_key("pass").unwrap();
    let url = Url::parse("https://pack.example/manifest.json").unwrap();
    let (bytes, sig) = sign_manifest_json(
        &url,
        &key,
        "pass",
        &sample_payload("https://pack.example", "重试服", 1),
    );
    let signed = open_signed_manifest(&bytes, &sig, &key.public, &url).unwrap();
    write_seen(&version_dir, &signed).await.unwrap();
    write_binding(
        &version_dir,
        &SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: url.to_string(),
            signer: key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec![],
            known_groups: vec![],
            confirmed_hosts: vec![],
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1,
            checked_at_ms: None,
        },
    )
    .await
    .unwrap();

    // 1. 独占锁住 pack-sync-signed/seen.json，使首次退订在删除缓存目录阶段失败。
    let seen_path = meta_dir(&version_dir)
        .join(super::super::SIGNED_DIR)
        .join(super::super::SEEN_MANIFEST_FILE);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&seen_path)
        .unwrap();
    let err = facade
        .unsubscribe_signed("退订重试", true)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Base(petalfall_base::Error::Io { .. })
    ));
    // 提交点与账本必须全部完好，Mod 已被回滚恢复为启用态。
    assert!(read_binding(&version_dir).await.unwrap().is_some());
    assert!(load_state(&version_dir).await.unwrap().is_some());
    assert!(version_dir.join("mods/pack-a.jar").is_file());
    assert!(version_dir.join("mods/pack-b.jar").is_file());

    // 2. 释放文件锁后重试退订：仍能读到账本，全部受管 Mod 必须停用为 .disabled 且绑定/账本清空。
    drop(lock);
    facade.unsubscribe_signed("退订重试", true).await.unwrap();
    assert!(read_binding(&version_dir).await.unwrap().is_none());
    assert!(load_state(&version_dir).await.unwrap().is_none());
    assert!(!version_dir.join("mods/pack-a.jar").exists());
    assert!(!version_dir.join("mods/pack-b.jar").exists());
    assert!(version_dir.join("mods/pack-a.jar.disabled").is_file());
    assert!(version_dir.join("mods/pack-b.jar.disabled").is_file());
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsubscribe_does_not_reenable_mods_when_state_removal_fails_after_commit() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), "http://127.0.0.1:1");
    let version_dir = dir.path().join("game/versions/退订提交后失败");
    std::fs::create_dir_all(version_dir.join("mods")).unwrap();
    write_minimal_instance_json(&version_dir, "退订提交后失败");
    VersionSettingsStore::for_version_dir(&version_dir)
        .save(&VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    std::fs::write(version_dir.join("mods/pack-a.jar"), b"pack-a").unwrap();
    save_state(&version_dir, &sample_ledger(&["pack-a.jar"]))
        .await
        .unwrap();
    let key = generate_key("pass").unwrap();
    write_binding(
        &version_dir,
        &SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.example/manifest.json".into(),
            signer: key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec![],
            known_groups: vec![],
            confirmed_hosts: vec![],
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1,
            checked_at_ms: None,
        },
    )
    .await
    .unwrap();

    // 以 FILE_SHARE_READ (1) 而不含 FILE_SHARE_DELETE 打开 sync-state.json：
    // 允许退订前期正常读取账本并停用 Mod，但令提交点 pack-sync-signed.json 删完之后删除 sync-state.json 失败；
    // 此时绑定已不存在，绝不允许回滚重新启用已停用 Mod。
    let _lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(meta_dir(&version_dir).join(SYNC_STATE_FILE))
        .unwrap();
    let err = facade
        .unsubscribe_signed("退订提交后失败", true)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Base(petalfall_base::Error::Io { .. })
    ));
    assert!(read_binding(&version_dir).await.unwrap().is_none());
    assert!(!version_dir.join("mods/pack-a.jar").exists());
    assert!(
        version_dir.join("mods/pack-a.jar.disabled").is_file(),
        "提交点已删时绝不可回滚重新启用已停用的受管 Mod"
    );
}

fn sha256_hex_bytes(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn sha1_hex_bytes(data: &[u8]) -> String {
    use sha1::{Digest as _, Sha1};
    let digest = Sha1::digest(data);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn sha512_hex_bytes(data: &[u8]) -> String {
    use sha2::Sha512;
    let digest = Sha512::digest(data);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

async fn mount_minimal_vanilla(server: &MockServer, mc: &str) {
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/mc/version_manifest_v2.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"latest":{{"release":"{mc}","snapshot":"{mc}"}},
                    "versions":[{{"id":"{mc}","type":"release","url":"{base}/mc/{mc}.json",
                    "time":"t","releaseTime":"t"}}]}}"#
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/mc/{mc}.json")))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"id":"{mc}","type":"release","mainClass":"net.minecraft.client.main.Main"}}"#
        )))
        .mount(server)
        .await;
}

// 检查与更新的 future 都很大，未优化构建下一起内联进全链路测试会撑爆测试线程的栈，所以放到堆上。
async fn launch_gate(facade: &Petalfall, id: &str) -> crate::pack_gate::PackGateVerdict {
    use crate::pack_gate::{GateInputs, GateMode};
    use crate::revocation::SwitchState;

    let switches = SwitchState::default();
    let inputs = GateInputs {
        revocations: None,
        switches: &switches,
        cached_latest: None,
        platform_unreachable: None,
    };
    Box::pin(facade.pack_gate(id, GateMode::Full, inputs))
        .await
        .unwrap()
        .verdict
}

async fn apply_gate_update(facade: &Petalfall, id: &str, version_id: &str, digest: String) {
    use crate::pack_sync::model::{PlanChoices, UpdateRequest};

    let target = Box::pin(facade.begin_modpack_update(id, version_id))
        .await
        .unwrap();
    let request = UpdateRequest {
        digest,
        choices: PlanChoices::default(),
        confirmed: Vec::new(),
    };
    Box::pin(facade.update_modpack(id, target, &request, "task-gate-update", None))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_signed_subscribe_initial_align_gate_update_and_rollback_full_chain() {
    use crate::pack_gate::{GateInputs, GateMode, PackGateVerdict, SignedConfirmReason};
    use crate::pack_signed::ReleaseStamp;
    use crate::pack_sync::model::{PlanChoices, UpdateRequest};
    use crate::revocation::SwitchState;

    let server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    mount_minimal_vanilla(&server, "1.21.1").await;

    let key = generate_key("pass").unwrap();
    let manifest_url = Url::parse(&format!("{}/pack/manifest.json", server.uri())).unwrap();

    let mod_v1 = b"managed-mod-v1-content";
    let mod_v1_sha256 = sha256_hex_bytes(mod_v1);
    let mod_v1_sha1 = sha1_hex_bytes(mod_v1);
    let shader_v1 = b"optional-shader-v1";
    let shader_v1_sha256 = sha256_hex_bytes(shader_v1);
    let extra_v1 = b"unselected-group-file";
    let extra_v1_sha256 = sha256_hex_bytes(extra_v1);

    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{mod_v1_sha256}",
            &mod_v1_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v1.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{shader_v1_sha256}",
            &shader_v1_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(shader_v1.to_vec()))
        .mount(&server)
        .await;

    let payload_v1 = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "e2e-pack", "name": "全链路测试服" },
        "release": { "epoch": 1, "serial": 1, "version": "1.0.1" },
        "game": { "minecraft": "1.21.1" },
        "recommended": { "memory_mb": 4096, "java_major": 21 },
        "files_base": format!("{}/files/", server.uri()),
        "groups": [
            { "id": "shaders", "name": "光影", "default": true },
            { "id": "audio", "name": "音效", "default": false }
        ],
        "files": [
            {
                "path": "mods/core.jar",
                "sha256": mod_v1_sha256,
                "sha1": mod_v1_sha1,
                "size": mod_v1.len()
            },
            {
                "path": "shaderpacks/glow.zip",
                "sha256": shader_v1_sha256,
                "size": shader_v1.len(),
                "group": "shaders"
            },
            {
                "path": "resourcepacks/audio.zip",
                "sha256": extra_v1_sha256,
                "size": extra_v1.len(),
                "group": "audio"
            }
        ]
    });
    let (bytes_v1, sig_v1) = sign_manifest_json(&manifest_url, &key, "pass", &payload_v1);
    mount_signed_manifest(&server, "/pack/manifest.json", bytes_v1.clone(), sig_v1).await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri())
        .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
    let link = super::super::link::subscription_link(&manifest_url, &key.public);

    let preview = facade
        .preview_signed_subscription_with(&link, &no_revocation)
        .await
        .unwrap();
    let prepared = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link,
                digest: preview.digest,
                name: Some("全链路实例".into()),
                groups: vec!["shaders".into()],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = facade
        .execute_signed_subscription(prepared, None, "task-e2e-sub", Some(&tx))
        .await
        .unwrap();
    drop(tx);

    // 校验首次订阅完整步骤表按序递增（原版 4 步 + 对齐 3 步）。
    let expected_plan = signed_subscribe_phases(None);
    let mut phases = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let CoreEvent::Phase { plan, index } = ev {
            assert_eq!(plan, expected_plan);
            phases.push(index);
        }
    }
    assert_eq!(phases, (0..expected_plan.len()).collect::<Vec<_>>());

    // 校验文件落盘、sync-state.json 与 binding.applied、未写 modpack.json、状态为 Ok。
    let version_dir = outcome.version_dir;
    assert_eq!(
        std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
        mod_v1
    );
    assert_eq!(
        std::fs::read(version_dir.join("shaderpacks/glow.zip")).unwrap(),
        shader_v1
    );
    assert!(!version_dir.join("resourcepacks/audio.zip").exists());
    assert!(read_instance_modpack(&version_dir).await.unwrap().is_none());

    let ledger = load_state(&version_dir)
        .await
        .unwrap()
        .expect("首次对齐应落盘 sync-state.json");
    assert_eq!(
        ledger.pack.version.as_ref().map(|v| v.version_id.as_str()),
        Some("signed-1-1")
    );
    assert_eq!(ledger.files.len(), 2);

    let binding = read_binding(&version_dir).await.unwrap().unwrap();
    assert_eq!(
        binding.applied,
        Some(ReleaseStamp {
            epoch: 1,
            serial: 1
        })
    );
    let status = facade
        .get_signed_status_with("全链路实例", &no_revocation)
        .await
        .unwrap()
        .expect("应读取到签名状态");
    assert_eq!(status.state, SignedState::Ok);
    assert_eq!(status.applied_serial, Some(1));
    assert_eq!(status.seen_serial, Some(1));
    assert_eq!(status.checked_at, None, "订阅后还没检查过");

    // 改选可选组：服主没发新版，下一次启动前检查也照已应用的这一版补下音效、移走光影，落地后不再重复。
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{extra_v1_sha256}",
            &extra_v1_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(extra_v1.to_vec()))
        .mount(&server)
        .await;
    let picked = facade
        .set_signed_groups_with("全链路实例", &["audio".into()], &no_revocation)
        .await
        .unwrap();
    assert_eq!(picked.state, SignedState::GroupsPending);
    match launch_gate(&facade, "全链路实例").await {
        PackGateVerdict::Update {
            version_id,
            plan_digest,
            ..
        } => {
            assert_eq!(version_id, "signed-1-1");
            apply_gate_update(&facade, "全链路实例", &version_id, plan_digest).await;
        }
        other => panic!("自动模式改选可选组应直接更新，实际为 {other:?}"),
    }
    assert_eq!(
        std::fs::read(version_dir.join("resourcepacks/audio.zip")).unwrap(),
        extra_v1
    );
    assert!(!version_dir.join("shaderpacks/glow.zip").exists());
    let settled = facade
        .get_signed_status_with("全链路实例", &no_revocation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.state, SignedState::Ok);
    assert_eq!(settled.selected_groups, vec!["audio"]);
    let again = launch_gate(&facade, "全链路实例").await;
    assert!(
        matches!(again, PackGateVerdict::Proceed { .. }),
        "改选已落地应直接放行，实际为 {again:?}"
    );

    // 先问模式给出的是改选可选组这条理由，不说发现新版本。
    facade
        .set_signed_mode_with("全链路实例", SignedMode::Ask, &no_revocation)
        .await
        .unwrap();
    facade
        .set_signed_groups_with("全链路实例", &["shaders".into()], &no_revocation)
        .await
        .unwrap();
    match launch_gate(&facade, "全链路实例").await {
        PackGateVerdict::Confirm {
            version_id,
            plan_digest,
            reasons,
            signed: Some(check),
            ..
        } => {
            assert!(reasons.is_empty(), "{reasons:?}");
            assert_eq!(
                check.confirm,
                vec![SignedConfirmReason::GroupsChanged {
                    added: vec!["光影".into()],
                    removed: vec!["音效".into()],
                }]
            );
            apply_gate_update(&facade, "全链路实例", &version_id, plan_digest).await;
        }
        other => panic!("先问模式改选可选组应先确认，实际为 {other:?}"),
    }
    assert_eq!(
        std::fs::read(version_dir.join("shaderpacks/glow.zip")).unwrap(),
        shader_v1
    );
    assert!(!version_dir.join("resourcepacks/audio.zip").exists());
    let back_to_auto = facade
        .set_signed_mode_with("全链路实例", SignedMode::Auto, &no_revocation)
        .await
        .unwrap();
    assert_eq!(back_to_auto.state, SignedState::Ok);

    // 挂载第 2 版清单（替换 core.jar 并新增 helper.jar），经 pack_gate -> update_modpack -> rollback_modpack。
    server.reset().await;
    let mod_v2 = b"managed-mod-v2-upgraded";
    let mod_v2_sha256 = sha256_hex_bytes(mod_v2);
    let helper_v2 = b"helper-mod-v2-added";
    let helper_v2_sha256 = sha256_hex_bytes(helper_v2);
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{mod_v2_sha256}",
            &mod_v2_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v2.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{helper_v2_sha256}",
            &helper_v2_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(helper_v2.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{shader_v1_sha256}",
            &shader_v1_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(shader_v1.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{extra_v1_sha256}",
            &extra_v1_sha256[..2]
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(extra_v1.to_vec()))
        .mount(&server)
        .await;

    let payload_v2 = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "e2e-pack", "name": "全链路测试服" },
        "release": {
            "epoch": 1,
            "serial": 2,
            "version": "1.0.2",
            "notes": "新增 helper\n\n修复进服崩溃"
        },
        "game": { "minecraft": "1.21.1" },
        "recommended": { "memory_mb": 6144, "java_major": 21 },
        "files_base": format!("{}/files/", server.uri()),
        "groups": [
            { "id": "shaders", "name": "光影", "default": true },
            { "id": "audio", "name": "音效", "default": false }
        ],
        "files": [
            {
                "path": "mods/core.jar",
                "sha256": mod_v2_sha256,
                "size": mod_v2.len()
            },
            {
                "path": "mods/helper.jar",
                "sha256": helper_v2_sha256,
                "size": helper_v2.len()
            },
            {
                "path": "shaderpacks/glow.zip",
                "sha256": shader_v1_sha256,
                "size": shader_v1.len(),
                "group": "shaders"
            },
            {
                "path": "resourcepacks/audio.zip",
                "sha256": extra_v1_sha256,
                "size": extra_v1.len(),
                "group": "audio"
            }
        ]
    });
    let (bytes_v2, sig_v2) = sign_manifest_json(&manifest_url, &key, "pass", &payload_v2);
    mount_signed_manifest(&server, "/pack/manifest.json", bytes_v2, sig_v2).await;

    let switches = SwitchState::default();
    let gate = facade
        .pack_gate(
            "全链路实例",
            GateMode::Full,
            GateInputs {
                revocations: None,
                switches: &switches,
                cached_latest: None,
                platform_unreachable: None,
            },
        )
        .await
        .unwrap();
    let notes_v2 = Some("新增 helper\n\n修复进服崩溃".to_owned());
    let (target_version_id, plan_digest) = match gate.verdict {
        PackGateVerdict::Update {
            version_id,
            plan_digest,
            signed: Some(check),
            ..
        } => {
            assert_eq!(
                check.update_notes, notes_v2,
                "启动前检查要带上这一版的更新说明"
            );
            (version_id, plan_digest)
        }
        other => panic!("自动模式常规升级应返回 Update，实际为 {other:?}"),
    };
    assert_eq!(target_version_id, "signed-1-2");
    let status_pending = facade
        .get_signed_status_with("全链路实例", &no_revocation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status_pending.state, SignedState::UpdateAvailable);
    assert_eq!(status_pending.update_notes, notes_v2);

    let target = facade
        .begin_modpack_update("全链路实例", &target_version_id)
        .await
        .unwrap();
    let update_outcome = facade
        .update_modpack(
            "全链路实例",
            target,
            &UpdateRequest {
                digest: plan_digest,
                choices: PlanChoices::default(),
                confirmed: Vec::new(),
            },
            "task-e2e-update",
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
        mod_v2
    );
    assert_eq!(
        std::fs::read(version_dir.join("mods/helper.jar")).unwrap(),
        helper_v2
    );
    assert!(!update_outcome.backup_ids.is_empty());
    let history = crate::pack_sync::store::load_history(&version_dir)
        .await
        .unwrap();
    assert_eq!(history.entries.last().unwrap().update_notes, notes_v2);

    // 更新之后反复改选可选组：每次都照第 2 版重新对齐，不占掉回到第 1 版要用的那份备份。
    for groups in [
        vec!["shaders".to_owned(), "audio".into()],
        vec!["shaders".into()],
        vec!["shaders".into(), "audio".into()],
    ] {
        facade
            .set_signed_groups_with("全链路实例", &groups, &no_revocation)
            .await
            .unwrap();
        match launch_gate(&facade, "全链路实例").await {
            PackGateVerdict::Update {
                version_id,
                plan_digest,
                signed: Some(check),
                ..
            } => {
                assert_eq!(check.update_notes, None, "照已应用的版本重新对齐不是新版本");
                apply_gate_update(&facade, "全链路实例", &version_id, plan_digest).await
            }
            other => panic!("自动模式改选可选组应直接更新，实际为 {other:?}"),
        }
    }
    assert!(version_dir.join("resourcepacks/audio.zip").exists());

    let status_v2 = facade
        .get_signed_status_with("全链路实例", &no_revocation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status_v2.state, SignedState::Ok);
    assert_eq!(status_v2.applied_serial, Some(2));
    assert_eq!(status_v2.update_notes, None, "已应用的版本不再显示更新说明");
    let checked_at = status_v2
        .checked_at
        .expect("取到清单的那次检查应记下时刻，更新落地后仍在");

    // 回到上一版（serial 1），应恢复 v1 文件、移除 helper.jar 与更新之后才选上的音效，并暂停自动更新。
    let pack_backup_id = update_outcome.backup_ids[0].clone();
    facade
        .rollback_modpack("全链路实例", &pack_backup_id, false, "task-e2e-rb", None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
        mod_v1
    );
    assert!(!version_dir.join("mods/helper.jar").exists());
    assert!(!version_dir.join("resourcepacks/audio.zip").exists());

    let status_after_rb = facade
        .get_signed_status_with("全链路实例", &no_revocation)
        .await
        .unwrap()
        .unwrap();
    assert!(status_after_rb.paused);
    assert_eq!(status_after_rb.state, SignedState::Paused);
    assert_eq!(status_after_rb.applied_serial, Some(1));

    let (server_ref, facade_ref, switches_ref) = (&server, &facade, &switches);
    let manifest_requests = move || async move {
        server_ref
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|req| req.url.path() == "/pack/manifest.json")
            .count()
    };
    let gate_full = move || async move {
        facade_ref
            .pack_gate(
                "全链路实例",
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: switches_ref,
                    cached_latest: None,
                    platform_unreachable: None,
                },
            )
            .await
            .unwrap()
    };

    // 暂停期间启动前检查不取清单，直接放行，检查时刻不动。
    let fetched_before = manifest_requests().await;
    let paused_gate = gate_full().await;
    assert!(
        matches!(paused_gate.verdict, PackGateVerdict::Proceed { .. }),
        "暂停期间应直接放行，实际为 {:?}",
        paused_gate.verdict
    );
    assert_eq!(manifest_requests().await, fetched_before);
    assert_eq!(
        read_binding(&version_dir)
            .await
            .unwrap()
            .unwrap()
            .checked_at_ms,
        Some(checked_at)
    );

    // 只切到「每次先问」不算恢复，暂停保留。
    let asked = facade
        .set_signed_mode_with("全链路实例", SignedMode::Ask, &no_revocation)
        .await
        .unwrap();
    assert_eq!(asked.mode, SignedMode::Ask);
    assert!(asked.paused);
    assert_eq!(asked.state, SignedState::Paused);

    // 先问模式下恢复：只清暂停，模式仍是先问，随后的检查取清单并先确认第 2 版。
    let resumed = facade
        .resume_signed_updates_with("全链路实例", &no_revocation)
        .await
        .unwrap();
    assert_eq!(resumed.mode, SignedMode::Ask);
    assert!(!resumed.paused);
    assert_eq!(resumed.state, SignedState::UpdateAvailable);
    match launch_gate(&facade, "全链路实例").await {
        PackGateVerdict::Confirm {
            version_id,
            signed: Some(check),
            ..
        } => {
            assert_eq!(version_id, "signed-1-2");
            assert_eq!(
                check.confirm,
                vec![SignedConfirmReason::AskMode {
                    serial: 2,
                    version: Some("1.0.2".into()),
                }]
            );
        }
        other => panic!("先问模式恢复更新后应先确认第 2 版，实际为 {other:?}"),
    }

    // 暂停时切到「自动更新」同样清掉暂停，随后的检查给出第 2 版。
    let mut repaused = read_binding(&version_dir).await.unwrap().unwrap();
    repaused.paused = true;
    write_binding(&version_dir, &repaused).await.unwrap();
    let fetched_before = manifest_requests().await;
    let resumed = facade
        .set_signed_mode_with("全链路实例", SignedMode::Auto, &no_revocation)
        .await
        .unwrap();
    assert_eq!(resumed.mode, SignedMode::Auto);
    assert!(!resumed.paused);
    assert_eq!(resumed.state, SignedState::UpdateAvailable);
    assert!(!read_binding(&version_dir).await.unwrap().unwrap().paused);

    let resumed_gate = gate_full().await;
    assert!(manifest_requests().await > fetched_before);
    match resumed_gate.verdict {
        PackGateVerdict::Update { version_id, .. } => assert_eq!(version_id, "signed-1-2"),
        other => panic!("切到自动更新后应重新给出第 2 版，实际为 {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_signed_subscribe_empty_files_writes_sync_state_and_status_ok() {
    use crate::pack_signed::ReleaseStamp;

    let server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    mount_minimal_vanilla(&server, "1.21.1").await;

    let key = generate_key("pass").unwrap();
    let manifest_url = Url::parse(&format!("{}/empty/manifest.json", server.uri())).unwrap();
    let payload = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "empty-pack", "name": "空文件测试服" },
        "release": { "epoch": 1, "serial": 1, "version": "1.0.0" },
        "game": { "minecraft": "1.21.1" },
        "files": []
    });
    let (bytes, sig) = sign_manifest_json(&manifest_url, &key, "pass", &payload);
    mount_signed_manifest(&server, "/empty/manifest.json", bytes, sig).await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri())
        .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
    let link = super::super::link::subscription_link(&manifest_url, &key.public);

    let preview = facade
        .preview_signed_subscription_with(&link, &no_revocation)
        .await
        .unwrap();
    let prepared = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link,
                digest: preview.digest,
                name: Some("空清单实例".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();

    let outcome = facade
        .execute_signed_subscription(prepared, None, "task-empty-sub", None)
        .await
        .unwrap();
    let ledger = load_state(&outcome.version_dir)
        .await
        .unwrap()
        .expect("空文件清单首次对齐也必须生成 sync-state.json");
    assert!(ledger.files.is_empty());
    assert_eq!(
        ledger.pack.version.as_ref().map(|v| v.version_id.as_str()),
        Some("signed-1-1")
    );
    let binding = read_binding(&outcome.version_dir).await.unwrap().unwrap();
    assert_eq!(
        binding.applied,
        Some(ReleaseStamp {
            epoch: 1,
            serial: 1
        })
    );
    let status = facade
        .get_signed_status_with("空清单实例", &no_revocation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.state, SignedState::Ok);
    assert_eq!(status.applied_serial, Some(1));
}

/// 首次订阅在下载这一步没成（有一个文件下不到）：半成品实例照常删掉，已下好的文件留进重试位。再订阅时先取回，
/// 核对得上就不再下载，只补没下完的那一个。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retrying_a_failed_first_subscription_reuses_the_downloaded_files() {
    let server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    mount_minimal_vanilla(&server, "1.21.1").await;

    let key = generate_key("pass").unwrap();
    let manifest_url = Url::parse(&format!("{}/retry/manifest.json", server.uri())).unwrap();
    let (core, late) = (&b"core-mod-content"[..], &b"late-mod-content"[..]);
    let (core_sha256, late_sha256) = (sha256_hex_bytes(core), sha256_hex_bytes(late));
    let core_route = format!("/files/{}/{core_sha256}", &core_sha256[..2]);
    let late_route = format!("/files/{}/{late_sha256}", &late_sha256[..2]);
    // late 先不挂：假服务器回 404，这一个文件下不到。
    Mock::given(method("GET"))
        .and(path(core_route.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(core.to_vec()))
        .mount(&server)
        .await;
    let payload = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "retry-pack", "name": "续下测试服" },
        "release": { "epoch": 1, "serial": 1, "version": "1.0.0" },
        "game": { "minecraft": "1.21.1" },
        "files_base": format!("{}/files/", server.uri()),
        "files": [
            { "path": "mods/core.jar", "sha256": core_sha256, "size": core.len() },
            { "path": "mods/late.jar", "sha256": late_sha256, "size": late.len() }
        ]
    });
    let (bytes, sig) = sign_manifest_json(&manifest_url, &key, "pass", &payload);
    mount_signed_manifest(&server, "/retry/manifest.json", bytes, sig).await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri())
        .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
    let link = super::super::link::subscription_link(&manifest_url, &key.public);
    let subscribe = || async {
        let preview = facade
            .preview_signed_subscription_with(&link, &no_revocation)
            .await
            .unwrap();
        let prepared = facade
            .prepare_signed_subscription_with(
                &SubscribeSignedRequest {
                    link: link.clone(),
                    digest: preview.digest,
                    name: Some("续下实例".into()),
                    groups: vec![],
                    pin_servers: vec![],
                    mode: SignedMode::Auto,
                },
                &no_revocation,
            )
            .await
            .unwrap();
        Box::pin(facade.execute_signed_subscription(prepared, None, "task-retry-sub", None)).await
    };
    let fetched = |route: String| {
        let server = &server;
        async move {
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|request| request.url.path() == route)
                .count()
        }
    };

    let err = subscribe().await.unwrap_err();
    assert!(matches!(err, CoreError::Download(_)), "{err:?}");
    let version_dir = facade.game_dir().join("versions").join("续下实例");
    assert!(!version_dir.exists(), "半成品实例照常删掉");
    let slots = dir.path().join("data").join("cache").join("modpacks");
    let kept: Vec<String> = std::fs::read_dir(&slots)
        .unwrap()
        .flat_map(|slot| std::fs::read_dir(slot.unwrap().path()).unwrap())
        .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(kept, vec![format!("sha256-{core_sha256}")]);

    Mock::given(method("GET"))
        .and(path(late_route.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(late.to_vec()))
        .mount(&server)
        .await;
    let outcome = subscribe().await.unwrap();

    assert_eq!(
        std::fs::read(outcome.version_dir.join("mods/core.jar")).unwrap(),
        core
    );
    assert_eq!(
        std::fs::read(outcome.version_dir.join("mods/late.jar")).unwrap(),
        late
    );
    assert_eq!(fetched(core_route).await, 1, "取回的 core 没有再下");
    assert_eq!(fetched(late_route).await, 2);
    assert_eq!(
        std::fs::read_dir(&slots).unwrap().count(),
        0,
        "取空的重试位删掉"
    );
}

/// 声明了 tacz@1 的清单：预览把服主自己提供的枪包算进文件数与字节数，但不逐个列名；订阅后枪包原样落在实例的
/// tacz/ 下、记成受管；启动前检查对同一版放行，服主换了枪包时给出更新。枪包以压缩包头开头，签名文件照样放。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tacz_gun_packs_subscribe_as_managed_files_and_update_at_launch() {
    use crate::pack_gate::{GateInputs, GateMode, PackGateVerdict, SignedCheck};
    use crate::revocation::SwitchState;

    const GUN_PACK: &str = "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip";

    let server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    mount_minimal_vanilla(&server, "1.21.1").await;
    let key = generate_key("pass").unwrap();
    let manifest_url = Url::parse(&format!("{}/tacz/manifest.json", server.uri())).unwrap();

    let jar = b"server-core-jar".as_slice();
    let gun_v1 = b"PK\x03\x04gun-pack-v1".as_slice();
    let file = |path: &str, bytes: &[u8]| {
        json!({
            "path": path,
            "sha256": sha256_hex_bytes(bytes),
            "size": bytes.len()
        })
    };
    let payload = |serial: u64, gun: &[u8]| {
        json!({
            "format": "petalfall-sync",
            "requires": ["sync@1", "tacz@1"],
            "pack": { "id": "tacz-pack", "name": "枪包测试服" },
            "release": { "epoch": 1, "serial": serial, "version": format!("1.0.{serial}") },
            "game": { "minecraft": "1.21.1" },
            "files_base": format!("{}/files/", server.uri()),
            "files": [file("mods/server-core.jar", jar), file(GUN_PACK, gun)]
        })
    };
    for bytes in [jar, gun_v1] {
        let sha256 = sha256_hex_bytes(bytes);
        Mock::given(method("GET"))
            .and(path(format!("/files/{}/{sha256}", &sha256[..2])))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
            .mount(&server)
            .await;
    }
    let (bytes_v1, sig_v1) = sign_manifest_json(&manifest_url, &key, "pass", &payload(1, gun_v1));
    mount_signed_manifest(&server, "/tacz/manifest.json", bytes_v1, sig_v1).await;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri())
        .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));
    let link = super::super::link::subscription_link(&manifest_url, &key.public);

    let preview = facade
        .preview_signed_subscription_with(&link, &no_revocation)
        .await
        .unwrap();
    assert_eq!(preview.platform_files.count, 0);
    assert_eq!(preview.owner_files.count, 2);
    assert_eq!(preview.owner_files.bytes, (jar.len() + gun_v1.len()) as u64);
    assert_eq!(
        preview
            .owner_files
            .jars
            .iter()
            .map(|listed| listed.path.as_str())
            .collect::<Vec<_>>(),
        vec!["mods/server-core.jar"]
    );

    let prepared = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link,
                digest: preview.digest,
                name: Some("枪包实例".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();
    let version_dir = facade
        .execute_signed_subscription(prepared, None, "task-tacz-sub", None)
        .await
        .unwrap()
        .version_dir;
    assert_eq!(std::fs::read(version_dir.join(GUN_PACK)).unwrap(), gun_v1);
    let ledger = load_state(&version_dir).await.unwrap().unwrap();
    let recorded = ledger
        .files
        .iter()
        .find(|file| file.path == GUN_PACK)
        .expect("枪包应记进账本");
    assert_eq!(recorded.policy, Lenient::Known(FilePolicy::Managed));
    assert_eq!(recorded.provenance, Lenient::Known(Provenance::Bundled));

    let switches = SwitchState::default();
    let (facade_ref, switches_ref) = (&facade, &switches);
    let gate = move || async move {
        facade_ref
            .pack_gate(
                "枪包实例",
                GateMode::Full,
                GateInputs {
                    revocations: None,
                    switches: switches_ref,
                    cached_latest: None,
                    platform_unreachable: None,
                },
            )
            .await
            .unwrap()
            .verdict
    };
    // 取到了清单、比过版本才放行，不是连不上时的放行。
    assert_eq!(
        gate().await,
        PackGateVerdict::Proceed {
            notice: None,
            signed: Some(SignedCheck::default()),
        }
    );

    let gun_v2 = b"PK\x03\x04gun-pack-v2".as_slice();
    let (bytes_v2, sig_v2) = sign_manifest_json(&manifest_url, &key, "pass", &payload(2, gun_v2));
    server.reset().await;
    mount_signed_manifest(&server, "/tacz/manifest.json", bytes_v2, sig_v2).await;
    match gate().await {
        PackGateVerdict::Update { version_id, .. } => assert_eq!(version_id, "signed-1-2"),
        other => panic!("服主换了枪包应给出更新，实际为 {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initial_subscribe_revoked_file_and_host_refusal_clean_up_instance_dir() {
    use crate::revocation::{RevocationList, RevokedHash};

    let server = MockServer::start().await;
    let modrinth = MockServer::start().await;
    mount_minimal_vanilla(&server, "1.21.1").await;

    let key = generate_key("pass").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), &modrinth.uri())
        .with_manifest_url(format!("{}/mc/version_manifest_v2.json", server.uri()));

    // 场景 1：清单声明的 sha1 命中文件级吊销列表 -> 下载前即阻断并清理半成品目录。
    let bad_bytes = b"revoked-declared-mod-bytes";
    let bad_sha256 = sha256_hex_bytes(bad_bytes);
    let bad_sha1 = sha1_hex_bytes(bad_bytes);
    let url_declared = Url::parse(&format!("{}/rev1/manifest.json", server.uri())).unwrap();
    let payload_declared = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "rev-pack-1", "name": "吊销文件服一" },
        "release": { "epoch": 1, "serial": 1 },
        "game": { "minecraft": "1.21.1" },
        "files_base": format!("{}/files/", server.uri()),
        "files": [{
            "path": "mods/bad.jar",
            "sha256": bad_sha256,
            "sha1": bad_sha1,
            "size": bad_bytes.len()
        }]
    });
    let (b1, s1) = sign_manifest_json(&url_declared, &key, "pass", &payload_declared);
    mount_signed_manifest(&server, "/rev1/manifest.json", b1, s1).await;

    let rev_list = RevocationList {
        serial: 1,
        issued_at: "2026-01-01T00:00:00Z".into(),
        projects: vec![],
        versions: vec![],
        hashes: vec![RevokedHash {
            sha1: Some(bad_sha1.clone()),
            sha512: None,
        }],
        signer_keys: vec![],
        switches: vec![],
    };

    let link1 = super::super::link::subscription_link(&url_declared, &key.public);
    let preview1 = facade
        .preview_signed_subscription_with(&link1, &no_revocation)
        .await
        .unwrap();
    let prepared1 = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link: link1,
                digest: preview1.digest,
                name: Some("吊销清理一".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();
    let err1 = facade
        .execute_signed_subscription(prepared1, Some(&rev_list), "task-rev-1", None)
        .await
        .unwrap_err();
    assert!(matches!(err1, CoreError::PackRevoked { scope: "file", .. }));
    assert!(
        !facade.game_dir().join("versions/吊销清理一").exists(),
        "命中文件级吊销后应清理半成品实例目录"
    );

    // 场景 2：清单省略 sha1，但实际下载到暂存区后实算 sha1 命中文件级吊销 -> 落地前阻断并清理目录。
    Mock::given(method("GET"))
        .and(path(format!("/files/{}/{bad_sha256}", &bad_sha256[..2])))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bad_bytes.to_vec()))
        .mount(&server)
        .await;
    let url_undeclared = Url::parse(&format!("{}/rev2/manifest.json", server.uri())).unwrap();
    let payload_undeclared = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "rev-pack-2", "name": "吊销文件服二" },
        "release": { "epoch": 1, "serial": 1 },
        "game": { "minecraft": "1.21.1" },
        "files_base": format!("{}/files/", server.uri()),
        "files": [{
            "path": "mods/hidden-bad.jar",
            "sha256": bad_sha256,
            "size": bad_bytes.len()
        }]
    });
    let (b2, s2) = sign_manifest_json(&url_undeclared, &key, "pass", &payload_undeclared);
    mount_signed_manifest(&server, "/rev2/manifest.json", b2, s2).await;

    let link2 = super::super::link::subscription_link(&url_undeclared, &key.public);
    let preview2 = facade
        .preview_signed_subscription_with(&link2, &no_revocation)
        .await
        .unwrap();
    let prepared2 = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link: link2,
                digest: preview2.digest.clone(),
                name: Some("吊销清理二".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();
    let err2 = facade
        .execute_signed_subscription(prepared2, Some(&rev_list), "task-rev-2", None)
        .await
        .unwrap_err();
    assert!(matches!(err2, CoreError::PackRevoked { scope: "file", .. }));
    assert!(
        !facade.game_dir().join("versions/吊销清理二").exists(),
        "暂存后命中文件级吊销应清理半成品实例目录"
    );

    // 场景 2b：吊销列表仅填写 sha512（sha1 为 None），暂存后实算 sha512 命中 -> 阻断并清理目录。
    let sha512_rev_list = RevocationList {
        serial: 2,
        issued_at: "2026-01-01T00:00:00Z".into(),
        projects: vec![],
        versions: vec![],
        hashes: vec![RevokedHash {
            sha1: None,
            sha512: Some(sha512_hex_bytes(bad_bytes)),
        }],
        signer_keys: vec![],
        switches: vec![],
    };
    let prepared_sha512 = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link: super::super::link::subscription_link(&url_undeclared, &key.public),
                digest: preview2.digest,
                name: Some("吊销清理三".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();
    let err_sha512 = facade
        .execute_signed_subscription(
            prepared_sha512,
            Some(&sha512_rev_list),
            "task-rev-sha512",
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err_sha512,
        CoreError::PackRevoked { scope: "file", .. }
    ));
    assert!(
        !facade.game_dir().join("versions/吊销清理三").exists(),
        "仅含 sha512 的文件级吊销命中后应清理半成品实例目录"
    );

    // 场景 3：下载跳转至未确认主机触发 HostPolicy 拒收 -> 报 HostRefused 并清理半成品目录。
    let redir_bytes = b"redirected-file-content";
    let redir_sha256 = sha256_hex_bytes(redir_bytes);
    Mock::given(method("GET"))
        .and(path(format!(
            "/files/{}/{redir_sha256}",
            &redir_sha256[..2]
        )))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", "https://unconfirmed-host.invalid/mod.jar"),
        )
        .mount(&server)
        .await;
    let url_host = Url::parse(&format!("{}/host/manifest.json", server.uri())).unwrap();
    let payload_host = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "host-pack", "name": "主机受限服" },
        "release": { "epoch": 1, "serial": 1 },
        "game": { "minecraft": "1.21.1" },
        "files_base": format!("{}/files/", server.uri()),
        "files": [{
            "path": "mods/redir.jar",
            "sha256": redir_sha256,
            "size": redir_bytes.len()
        }]
    });
    let (b3, s3) = sign_manifest_json(&url_host, &key, "pass", &payload_host);
    mount_signed_manifest(&server, "/host/manifest.json", b3, s3).await;

    let link3 = super::super::link::subscription_link(&url_host, &key.public);
    let preview3 = facade
        .preview_signed_subscription_with(&link3, &no_revocation)
        .await
        .unwrap();
    let prepared3 = facade
        .prepare_signed_subscription_with(
            &SubscribeSignedRequest {
                link: link3,
                digest: preview3.digest,
                name: Some("主机受限清理".into()),
                groups: vec![],
                pin_servers: vec![],
                mode: SignedMode::Auto,
            },
            &no_revocation,
        )
        .await
        .unwrap();
    let err3 = facade
        .execute_signed_subscription(prepared3, None, "task-host-refused", None)
        .await
        .unwrap_err();
    assert!(
        matches!(err3, CoreError::SignedSync(SignedSyncError::HostRefused(_))),
        "未确认跳转主机应报 HostRefused，实际为 {err3:?}"
    );
    assert!(
        !facade.game_dir().join("versions/主机受限清理").exists(),
        "命中主机策略拒收后应清理半成品实例目录"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moved_to_status_and_groups_read_seen_via_confirmed_hosts_fallback() {
    use crate::pack_signed::ReleaseStamp;

    let dir = tempfile::tempdir().unwrap();
    let facade = test_facade(dir.path(), "http://127.0.0.1:1");
    let version_dir = dir.path().join("game/versions/迁址状态服");
    std::fs::create_dir_all(version_dir.join("mods")).unwrap();
    write_minimal_instance_json(&version_dir, "迁址状态服");

    let key = generate_key("pass").unwrap();
    let old_url = Url::parse("https://old-host.example/manifest.json").unwrap();
    let new_url = Url::parse("https://new-host.example/manifest.json").unwrap();
    let payload = json!({
        "format": "petalfall-sync",
        "requires": ["sync@1"],
        "pack": { "id": "moved-pack", "name": "迁址测试服" },
        "release": { "epoch": 1, "serial": 5, "version": "1.0.5" },
        "game": { "minecraft": "1.21.1" },
        "files_base": "https://old-host.example/files/",
        "groups": [
            { "id": "shaders", "name": "光影", "default": true }
        ],
        "files": []
    });
    let (bytes, sig) = sign_manifest_json(&old_url, &key, "pass", &payload);
    let signed = open_signed_manifest(&bytes, &sig, &key.public, &old_url).unwrap();

    // 模拟迁址落定：binding.manifest_url 已切换至 new-host，confirmed_hosts 保留 old-host，
    // 磁盘上的 seen.json 仍为旧主机签发。
    write_binding(
        &version_dir,
        &SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: new_url.to_string(),
            signer: key.public.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec![],
            known_groups: vec!["shaders".into()],
            confirmed_hosts: vec!["old-host.example".into()],
            allow_lan: false,
            paused: false,
            applied: Some(ReleaseStamp {
                epoch: 1,
                serial: 5,
            }),
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 100,
            checked_at_ms: None,
        },
    )
    .await
    .unwrap();
    write_seen(&version_dir, &signed).await.unwrap();

    let status = facade
        .get_signed_status_with("迁址状态服", &no_revocation)
        .await
        .unwrap()
        .expect("迁址后应能通过 confirmed_hosts 兜底读取旧 seen");
    assert_eq!(status.seen_serial, Some(5));
    assert_eq!(status.groups.len(), 1);
    assert_eq!(status.groups[0].id, "shaders");

    let updated = facade
        .set_signed_groups_with("迁址状态服", &["shaders".to_owned()], &no_revocation)
        .await
        .unwrap();
    assert_eq!(updated.selected_groups, vec!["shaders".to_owned()]);
    assert_eq!(updated.seen_serial, Some(5));
}
