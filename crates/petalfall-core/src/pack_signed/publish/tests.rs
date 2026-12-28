use std::collections::{BTreeMap, BTreeSet};

use petalfall_base::minisign::generate_key;
use petalfall_instance::{IsolationOverride, VersionSettings, VersionSettingsStore};
use petalfall_modpack::sync_manifest::open_signed_manifest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::config::{PetalfallConfig, UiLanguage};
use crate::export::ExportBlock;
use crate::pack_signed::link::parse_subscription_link;
use crate::pack_signed::publisher_store::{
    PUBLISHER_STATE_SCHEMA, PublishGroup, PublishServer, write_publisher, write_signer_secret,
};

const ID: &str = "publish-fixture";
const FABRIC_JSON: &str = r#"{"id":"publish-fixture","inheritsFrom":"1.21.1","type":"release",
        "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#;
const PASSPHRASE: &str = "publish-test-passphrase";

struct PublishFixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    petalfall: Petalfall,
    server: MockServer,
    version_dir: PathBuf,
    signer_pub: SignerKey,
    backup_pub: SignerKey,
}

impl PublishFixture {
    fn write(&self, rel: &str, bytes: &[u8]) {
        let p = self.version_dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
}

fn sha1_hex_bytes(bytes: &[u8]) -> String {
    lower_hex(&Sha1::digest(bytes))
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    lower_hex(&Sha256::digest(bytes))
}

fn fake_sha512(sha1: &str) -> String {
    format!("{sha1}{sha1}{sha1}{}", &sha1[..8])
}

fn modrinth_version_json(
    id: &str,
    project: &str,
    file: &str,
    bytes: &[u8],
    url: &str,
) -> serde_json::Value {
    let sha1 = sha1_hex_bytes(bytes);
    serde_json::json!({
        "id": id,
        "project_id": project,
        "name": id,
        "version_number": "1.0.0",
        "version_type": "release",
        "date_published": "2026-01-01T00:00:00Z",
        "status": "listed",
        "files": [{
            "hashes": { "sha1": sha1, "sha512": fake_sha512(&sha1) },
            "url": url,
            "filename": file,
            "primary": true,
            "size": bytes.len()
        }]
    })
}

async fn setup_fixture() -> PublishFixture {
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let mc = root.join("mc");
    let data = root.join("data");
    // CurseForge 接口与拼地址用的 CDN 根也指到 mock：发布一律会向 CurseForge 认文件，构建时内嵌了 key 的话，
    // 不注入就会打到线上。
    let petalfall = Petalfall::for_test(PetalfallConfig::default(), data.clone(), mc.clone())
        .with_modrinth_base(server.uri())
        .with_curseforge_base(server.uri())
        .with_curseforge_key("test-key")
        .with_curseforge_cdn_base(server.uri());
    let version_dir = mc.join("versions").join(ID);
    std::fs::create_dir_all(&version_dir).unwrap();
    std::fs::write(version_dir.join(format!("{ID}.json")), FABRIC_JSON).unwrap();
    VersionSettingsStore::for_version_dir(&version_dir)
        .save(&VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        })
        .await
        .unwrap();

    let main_key = generate_key(PASSPHRASE).unwrap();
    let backup_key = generate_key(PASSPHRASE).unwrap();
    let state = PublisherState {
        schema: PUBLISHER_STATE_SCHEMA,
        pack_id: "lotus-pack".into(),
        signer: main_key.public.as_base64().to_owned(),
        backup_keys: vec![backup_key.public.as_base64().to_owned()],
        epoch: 1,
        serial: 0,
        manifest_url: None,
        files_base: None,
        published_files: BTreeSet::new(),
        backup_exported_at: 1_767_225_600,
    };
    write_publisher(&data, &state).await.unwrap();
    write_signer_secret(&data, "lotus-pack", &main_key.secret)
        .await
        .unwrap();

    PublishFixture {
        _tmp: tmp,
        root,
        petalfall,
        server,
        version_dir,
        signer_pub: main_key.public,
        backup_pub: backup_key.public,
    }
}

fn base_options(manifest_url: &str, files_base: Option<&str>) -> PublishOptions {
    PublishOptions {
        pack_id: "lotus-pack".into(),
        name: "莲华生存".into(),
        summary: Some("面向好友的服务器整合包".into()),
        homepage: Some("https://pack.example.org".into()),
        manifest_url: manifest_url.to_owned(),
        files_base: files_base.map(str::to_owned),
        include: vec![
            "mods".into(),
            "config".into(),
            "shaderpacks".into(),
            "options.txt".into(),
        ],
        policies: BTreeMap::from([
            ("mods".into(), SyncPolicy::Managed),
            ("config".into(), SyncPolicy::Soft),
            ("shaderpacks".into(), SyncPolicy::Soft),
            ("options.txt".into(), SyncPolicy::Seed),
        ]),
        groups: vec![PublishGroup {
            id: "shaders".into(),
            name: "推荐光影".into(),
            summary: Some("可选安装".into()),
            default: false,
        }],
        file_groups: BTreeMap::from([("shaderpacks/complementary.zip".into(), "shaders".into())]),
        servers: vec![PublishServer {
            name: "主服".into(),
            address: "mc.example.org:25565".into(),
        }],
        version: Some("1.0.0".into()),
        notes: Some("首次发布".into()),
        valid_days: None,
        retired: false,
        moved_to: None,
        memory_mb: Some(4096),
        java_major: Some(21),
        self_host_all: false,
    }
}

/// 认不出游戏版本的实例：预览照常返回，`blocked` 带着导出时报的同一个错误，不扫文件、不问平台。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_of_an_unexportable_instance_carries_the_export_error() {
    let fx = setup_fixture().await;
    fx.write("mods/custom.jar", b"jar");
    std::fs::write(
        fx.version_dir.join(format!("{ID}.json")),
        format!(r#"{{"id":"{ID}","type":"release","mainClass":"M"}}"#),
    )
    .unwrap();

    let preview = fx.petalfall.preview_pack_publish(ID).await.unwrap();

    assert!(
        matches!(
            &preview.blocked,
            Some(CoreError::ModpackExportUnsupported {
                id,
                reason: ExportBlock::VersionUnknown,
                loader: None,
            }) if id == ID
        ),
        "{:?}",
        preview.blocked
    );
    assert_eq!(preview.files, Vec::new());
    assert!(fx.server.received_requests().await.unwrap().is_empty());
}

/// 夹具实例发布两次：
/// - 预览确认默认策略与 servers.dat 默认不纳入、Modrinth jar 与光影 zip 均判为 Platform；
/// - 首次发布：serial = 1，平台文件只写 downloads 且不落入 files/，自托管文件落入 files/<前两位>/<sha256>，
///   清单经 open_signed_manifest 验过，订阅链接可往返解析；
/// - 第二次发布新增 1 个配置文件：serial = 2，files/ 仅含新增那 1 个自托管文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publish_twice_increments_serial_deduplicates_files_and_verifies_signature() {
    let fx = setup_fixture().await;
    let modrinth_mod = b"modrinth-sodium-jar-bytes".to_vec();
    let custom_mod = b"owner-custom-mod-jar".to_vec();
    let modrinth_shader = b"modrinth-shader-zip-bytes".to_vec();
    let config_a = b"difficulty=hard\n".to_vec();
    let options_txt = b"fov:0.5\n".to_vec();
    let servers_dat = b"raw-servers-dat".to_vec();

    fx.write("mods/sodium.jar", &modrinth_mod);
    fx.write("mods/custom.jar", &custom_mod);
    fx.write("mods/disabled.jar.disabled", b"ignored-disabled");
    fx.write("mods/backup.jar.old", b"ignored-backup");
    fx.write("shaderpacks/complementary.zip", &modrinth_shader);
    fx.write("config/game.toml", &config_a);
    fx.write("options.txt", &options_txt);
    fx.write("servers.dat", &servers_dat);
    // 日志不在白名单内，永远不进清单。
    fx.write("logs/latest.log", b"secret-log");

    let sodium_url = "https://cdn.modrinth.com/data/proj-sodium/versions/v1/sodium.jar";
    let shader_url = "https://cdn.modrinth.com/data/proj-shader/versions/v2/complementary.zip";
    let mock_body = serde_json::json!({
        sha1_hex_bytes(&modrinth_mod): modrinth_version_json(
            "v1", "proj-sodium", "sodium.jar", &modrinth_mod, sodium_url
        ),
        sha1_hex_bytes(&modrinth_shader): modrinth_version_json(
            "v2", "proj-shader", "complementary.zip", &modrinth_shader, shader_url
        ),
    });
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(mock_body))
        .mount(&fx.server)
        .await;

    // 1. 预览核对。
    let preview = fx.petalfall.preview_pack_publish(ID).await.unwrap();
    assert!(preview.blocked.is_none(), "{:?}", preview.blocked);
    assert_eq!(preview.minecraft, "1.21.1");
    assert_eq!(
        preview.loader.as_ref().map(|l| l.version.as_str()),
        Some("0.16.10")
    );
    let entry_map: HashMap<&str, &PublishDirStat> = preview
        .entries
        .iter()
        .map(|e| (e.entry.as_str(), e))
        .collect();
    assert_eq!(entry_map["mods"].policy, SyncPolicy::Managed);
    assert!(entry_map["mods"].included);
    assert_eq!(entry_map["mods"].files, 2);
    assert_eq!(entry_map["config"].policy, SyncPolicy::Soft);
    assert_eq!(entry_map["options.txt"].policy, SyncPolicy::Seed);
    assert_eq!(
        entry_map["options.txt"].allowed,
        vec![SyncPolicy::Soft, SyncPolicy::Seed]
    );
    assert!(entry_map["options.txt"].included);
    assert_eq!(entry_map["servers.dat"].files, 1);
    assert!(!entry_map["servers.dat"].included, "servers.dat 默认不纳入");

    let file_sources: HashMap<&str, FileSource> = preview
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.source))
        .collect();
    assert_eq!(file_sources["mods/sodium.jar"], FileSource::Platform);
    assert_eq!(
        file_sources["shaderpacks/complementary.zip"],
        FileSource::Platform
    );
    assert_eq!(file_sources["mods/custom.jar"], FileSource::Owner);
    assert_eq!(file_sources["config/game.toml"], FileSource::Owner);
    assert_eq!(file_sources["options.txt"], FileSource::Owner);
    assert!(!file_sources.contains_key("logs/latest.log"));

    // 2. 首次发布。
    let manifest_url_str = "https://pack.example.org/manifest.json";
    let files_base_str = "https://files.cdn.example.org/files/";
    let mut opts = base_options(manifest_url_str, Some(files_base_str));
    opts.valid_days = Some(30);
    let dest1 = fx.root.join("out-v1");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome1 = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &dest1, Some(&tx))
        .await
        .unwrap();
    assert_eq!(outcome1.epoch, 1);
    assert_eq!(outcome1.serial, 1);
    assert_eq!(outcome1.platform_files, 2);
    assert_eq!(outcome1.owner_files, 3);
    assert_eq!(outcome1.new_files, 3);
    assert_eq!(
        outcome1.new_bytes,
        (custom_mod.len() + config_a.len() + options_txt.len()) as u64
    );

    // 验证四个固定阶段全部按序发出。
    let mut phases_seen = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let CoreEvent::Phase { index, .. } = ev {
            phases_seen.push(index);
        }
    }
    assert_eq!(phases_seen, vec![0, 1, 2, 3]);

    // 读回清单与签名经 open_signed_manifest 完整验签。
    let m_bytes = std::fs::read(dest1.join("manifest.json")).unwrap();
    let m_sig = std::fs::read_to_string(dest1.join("manifest.json.minisig")).unwrap();
    let m_url = Url::parse(manifest_url_str).unwrap();
    let signed = open_signed_manifest(&m_bytes, &m_sig, &fx.signer_pub, &m_url).unwrap();
    assert_eq!(
        signed.manifest.release.stamp,
        ReleaseStamp {
            epoch: 1,
            serial: 1
        }
    );
    assert!(signed.manifest.release.valid_until.is_some());
    assert_eq!(signed.manifest.hosts, vec!["files.cdn.example.org"]);
    assert_eq!(signed.manifest.backup_keys, vec![fx.backup_pub.clone()]);
    assert_eq!(signed.manifest.requires, vec!["sync@1"]);

    // 平台文件只写 downloads 且不在 files/；自托管文件在 files/<前两位>/<sha256>。
    let sodium_hash = sha256_hex_bytes(&modrinth_mod);
    let custom_hash = sha256_hex_bytes(&custom_mod);
    let config_a_hash = sha256_hex_bytes(&config_a);
    let options_hash = sha256_hex_bytes(&options_txt);
    assert!(
        !dest1
            .join("files")
            .join(&sodium_hash[..2])
            .join(&sodium_hash)
            .exists()
    );
    assert_eq!(
        std::fs::read(
            dest1
                .join("files")
                .join(&custom_hash[..2])
                .join(&custom_hash)
        )
        .unwrap(),
        custom_mod
    );
    assert_eq!(
        std::fs::read(
            dest1
                .join("files")
                .join(&config_a_hash[..2])
                .join(&config_a_hash)
        )
        .unwrap(),
        config_a
    );
    assert_eq!(
        std::fs::read(
            dest1
                .join("files")
                .join(&options_hash[..2])
                .join(&options_hash)
        )
        .unwrap(),
        options_txt
    );

    let sodium_entry = signed
        .manifest
        .files
        .iter()
        .find(|f| f.path.as_str() == "mods/sodium.jar")
        .unwrap();
    assert_eq!(sodium_entry.downloads.len(), 1);
    assert_eq!(sodium_entry.downloads[0].as_str(), sodium_url);

    // 订阅链接与上传说明存在且合法。
    let link_text = std::fs::read_to_string(dest1.join("订阅链接.txt")).unwrap();
    let parsed_link = parse_subscription_link(&link_text).unwrap();
    assert_eq!(parsed_link.manifest_url, m_url);
    assert_eq!(parsed_link.signer, fx.signer_pub);
    assert_eq!(link_text.trim(), outcome1.link);
    let guide_text = std::fs::read_to_string(dest1.join("上传说明.txt")).unwrap();
    assert!(guide_text.contains("files/"));
    assert!(guide_text.contains("manifest.json"));
    assert!(guide_text.contains("「实例库」页点击「订阅整合包」"));

    // 3. 第二次发布：新增一个配置文件，开启 moved_to（其主机不得写进 hosts）。
    let config_b = b"extra=true\n".to_vec();
    let config_b_hash = sha256_hex_bytes(&config_b);
    fx.write("config/extra.toml", &config_b);
    opts.version = Some("1.0.1".into());
    opts.moved_to = Some("https://new-home.example.net/manifest.json".into());
    opts.retired = true;
    let dest2 = fx.root.join("out-v2");

    let outcome2 = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &dest2, None)
        .await
        .unwrap();
    assert_eq!(outcome2.epoch, 1);
    assert_eq!(outcome2.serial, 2);
    assert_eq!(outcome2.owner_files, 4);
    assert_eq!(
        outcome2.new_files, 1,
        "第二次发布只输出新增的 1 个自托管文件"
    );
    assert_eq!(outcome2.new_bytes, config_b.len() as u64);

    // 旧自托管文件不在 dest2/files/ 中，只有新增文件在。
    assert!(
        !dest2
            .join("files")
            .join(&custom_hash[..2])
            .join(&custom_hash)
            .exists()
    );
    assert!(
        !dest2
            .join("files")
            .join(&config_a_hash[..2])
            .join(&config_a_hash)
            .exists()
    );
    assert_eq!(
        std::fs::read(
            dest2
                .join("files")
                .join(&config_b_hash[..2])
                .join(&config_b_hash)
        )
        .unwrap(),
        config_b
    );

    let m2_bytes = std::fs::read(dest2.join("manifest.json")).unwrap();
    let m2_sig = std::fs::read_to_string(dest2.join("manifest.json.minisig")).unwrap();
    let signed2 = open_signed_manifest(&m2_bytes, &m2_sig, &fx.signer_pub, &m_url).unwrap();
    assert_eq!(
        signed2.manifest.release.stamp,
        ReleaseStamp {
            epoch: 1,
            serial: 2
        }
    );
    assert!(signed2.manifest.retired);
    assert_eq!(
        signed2.manifest.moved_to.as_ref().map(Url::as_str),
        Some("https://new-home.example.net/manifest.json")
    );
    assert_eq!(
        signed2.manifest.hosts,
        vec!["files.cdn.example.org"],
        "moved_to 的主机不能写进 hosts"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_missing_backup_non_empty_destination_and_wrong_passphrase() {
    let fx = setup_fixture().await;
    fx.write("config/a.toml", b"a=1\n");
    let opts = base_options("https://pack.example.org/manifest.json", None);

    // 1. 目标目录非空 -> DestinationNotEmpty。
    let non_empty = fx.root.join("occupied");
    std::fs::create_dir_all(&non_empty).unwrap();
    std::fs::write(non_empty.join("leftover.txt"), b"x").unwrap();
    let err = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &non_empty, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::DestinationNotEmpty(_))
    ));

    // 2. 口令错 -> PassphraseWrong，且不往目标目录写任何文件。
    let wrong_dest = fx.root.join("wrong-pass-dest");
    let err = fx
        .petalfall
        .publish_pack(ID, &opts, "wrong-passphrase", &wrong_dest, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::PassphraseWrong)
    ));
    assert!(!wrong_dest.exists(), "口令错误不应创建目标目录");

    // 3. 未导出备份（backup_exported_at == 0）或没有发布者 -> BackupRequired。
    let mut unbacked = read_publisher(fx.petalfall.data_dir(), "lotus-pack")
        .await
        .unwrap()
        .unwrap();
    unbacked.backup_exported_at = 0;
    write_publisher(fx.petalfall.data_dir(), &unbacked)
        .await
        .unwrap();
    let dest = fx.root.join("no-backup-dest");
    let err = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &dest, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::BackupRequired)
    ));

    let mut missing_opts = opts;
    missing_opts.pack_id = "nonexistent-pack".into();
    let err = fx
        .petalfall
        .publish_pack(ID, &missing_opts, PASSPHRASE, &dest, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::BackupRequired)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_local_signer_key_is_reported_as_signer_corrupt_not_backup_invalid() {
    let fx = setup_fixture().await;
    fx.write("config/a.toml", b"a=1\n");
    let opts = base_options("https://pack.example.org/manifest.json", None);
    write_signer_secret(
        fx.petalfall.data_dir(),
        "lotus-pack",
        &petalfall_base::minisign::EncryptedSecretKey("not a minisign secret key".into()),
    )
    .await
    .unwrap();

    let dest = fx.root.join("corrupt-signer-dest");
    let err = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &dest, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::SignedSync(SignedSyncError::SignerCorrupt(_))
        ),
        "实际为 {err:?}"
    );
    assert!(!dest.exists(), "私钥损坏不应创建目标目录");
    let state = read_publisher(fx.petalfall.data_dir(), "lotus-pack")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.serial, 0);
}

/// 生成密钥后没有发布就关掉弹窗：再打开时预览要认出这把密钥并带回当时的配置，可以直接发布。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn key_created_for_instance_is_found_by_preview_before_first_publish() {
    let fx = setup_fixture().await;
    fx.write("config/a.toml", b"a=1\n");
    let mut opts = base_options("https://pack.example.org/fresh/manifest.json", None);
    opts.pack_id = "lotus-fresh".into();

    let before = fx.petalfall.preview_pack_publish(ID).await.unwrap();
    assert_eq!(before.saved, None);
    assert_eq!(before.publisher, None);

    // 实例不在时不生成密钥，免得留下哪个实例都认不出的发布者。
    let mut ghost = opts.clone();
    ghost.pack_id = "lotus-ghost".into();
    let ghost_backup = fx.root.join("lotus-ghost.petalfall-keys");
    let err = fx
        .petalfall
        .create_publisher_key_for_instance("不存在的实例", &ghost, PASSPHRASE, &ghost_backup)
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::VersionNotInstalled { .. }));
    assert_eq!(
        read_publisher(fx.petalfall.data_dir(), "lotus-ghost")
            .await
            .unwrap(),
        None
    );
    assert!(!ghost_backup.exists());

    let backup = fx.root.join("lotus-fresh.petalfall-keys");
    let created = fx
        .petalfall
        .create_publisher_key_for_instance(ID, &opts, PASSPHRASE, &backup)
        .await
        .unwrap();
    assert_eq!(created.pack_id, "lotus-fresh");

    let reopened = fx.petalfall.preview_pack_publish(ID).await.unwrap();
    assert_eq!(reopened.publisher, Some(created));
    assert_eq!(reopened.saved, Some(opts.clone()));

    let dest = fx.root.join("fresh-v1");
    let outcome = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &dest, None)
        .await
        .unwrap();
    assert_eq!((outcome.epoch, outcome.serial), (1, 1));
}

fn modrinth_version_with_status(
    id: &str,
    project: &str,
    file: &str,
    bytes: &[u8],
    url: &str,
    status: Option<&str>,
) -> serde_json::Value {
    let mut obj = modrinth_version_json(id, project, file, bytes, url);
    match status {
        Some(s) => {
            obj["status"] = serde_json::Value::String(s.to_owned());
        }
        None => {
            obj.as_object_mut().unwrap().remove("status");
        }
    }
    obj
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toctou_source_mutation_aborts_without_polluting_destination_or_state() {
    let fx = setup_fixture().await;
    let original = b"original-config-bytes".to_vec();
    let orig_hash = sha256_hex_bytes(&original);
    fx.write("config/mutable.toml", &original);

    // 先单独核验 hash_planned_file 返回实际读取字节数，不受 PlannedFile.size 过期值影响。
    let stale_planned = PlannedFile {
        path: SafeRelativePath::new("config/mutable.toml").unwrap(),
        source: fx.version_dir.join("config/mutable.toml"),
        size: 999_999,
        content: None,
    };
    let (h256, _h1, actual_size) = hash_planned_file(&stale_planned).await.unwrap();
    assert_eq!(h256, orig_hash);
    assert_eq!(actual_size, original.len() as u64);

    let mut opts = base_options("https://pack.example.org/manifest.json", None);
    opts.include = vec!["config".into()];
    opts.policies = BTreeMap::from([("config".into(), SyncPolicy::Soft)]);
    opts.groups.clear();
    opts.file_groups.clear();

    let dest = fx.root.join("out-toctou");
    let mutated_path = fx.version_dir.join("config/mutable.toml");
    let err = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &opts,
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            move || {
                // 模拟在哈希与写出之间文件被篡改。
                std::fs::write(&mutated_path, b"tampered-after-hash-content").unwrap();
                Ok(())
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::SignedSync(SignedSyncError::Publish(PublishRefusal::FileChanged {
                path,
                expected_sha256,
                ..
            })) if path.ends_with("config/mutable.toml") && *expected_sha256 == orig_hash
        ),
        "{err:?}"
    );

    // 目标目录中既不能有被篡改的最终哈希文件，也不能残留 .tmp 文件或 manifest.json。
    let target_dir = dest.join("files").join(&orig_hash[..2]);
    assert!(!target_dir.join(&orig_hash).exists());
    if target_dir.exists() {
        let leftovers: Vec<_> = std::fs::read_dir(&target_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            leftovers.is_empty(),
            "失败后不应残留临时文件：{leftovers:?}"
        );
    }
    assert!(!dest.join("manifest.json").exists());

    // 本机 state.json 未被污染（serial 仍为 0，published_files 为空）。
    let state = read_publisher(fx.petalfall.data_dir(), "lotus-pack")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.serial, 0);
    assert!(state.published_files.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_publishes_serialize_and_external_state_drift_aborts() {
    let fx = setup_fixture().await;
    fx.write("config/a.toml", b"a=1\n");

    let mut opts = base_options("https://pack.example.org/manifest.json", None);
    opts.include = vec!["config".into()];
    opts.policies = BTreeMap::from([("config".into(), SyncPolicy::Soft)]);
    opts.groups.clear();
    opts.file_groups.clear();

    // 1. 同一 pack_id 并发两次发布应由进程内锁串行，产出严格递增的 serial 1 与 2。
    let pf1 = fx.petalfall.clone();
    let pf2 = fx.petalfall.clone();
    let opts1 = opts.clone();
    let opts2 = opts.clone();
    let dest1 = fx.root.join("out-conc-1");
    let dest2 = fx.root.join("out-conc-2");

    let (res1, res2) = tokio::join!(
        pf1.publish_pack(ID, &opts1, PASSPHRASE, &dest1, None),
        pf2.publish_pack(ID, &opts2, PASSPHRASE, &dest2, None),
    );
    let mut serials = vec![res1.unwrap().serial, res2.unwrap().serial];
    serials.sort();
    assert_eq!(serials, vec![1, 2]);

    let state = read_publisher(fx.petalfall.data_dir(), "lotus-pack")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.serial, 2);

    // 2. 模拟外部进程在发布中途改动了 state.json 的 epoch：写回前复核应拒绝覆盖。
    let state_path = fx
        .petalfall
        .data_dir()
        .join("sync-publisher")
        .join("lotus-pack")
        .join("state.json");
    let dest3 = fx.root.join("out-drift");
    let err = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &opts,
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest3,
            None,
            || mock_curseforge(&fx),
            move || {
                let mut disk: PublisherState =
                    serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
                disk.epoch += 1;
                std::fs::write(&state_path, serde_json::to_vec_pretty(&disk).unwrap()).unwrap();
                Ok(())
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
    ));

    let after = read_publisher(fx.petalfall.data_dir(), "lotus-pack")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.epoch, 2, "不得覆盖外部已变更的 epoch");
    assert_eq!(after.serial, 2, "不得把旧发布序号写回已变更的 state.json");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_listed_modrinth_versions_fall_back_to_owner_hosted() {
    let fx = setup_fixture().await;
    let listed_mod = b"listed-mod-jar".to_vec();
    let unlisted_mod = b"unlisted-mod-jar".to_vec();
    let archived_mod = b"archived-mod-jar".to_vec();
    let missing_status_mod = b"missing-status-mod-jar".to_vec();
    let listed_shader = b"listed-shader-zip".to_vec();
    let archived_shader = b"archived-shader-zip".to_vec();
    let missing_status_rp = b"missing-status-rp-zip".to_vec();

    fx.write("mods/listed.jar", &listed_mod);
    fx.write("mods/unlisted.jar", &unlisted_mod);
    fx.write("mods/archived.jar", &archived_mod);
    fx.write("mods/nostatus.jar", &missing_status_mod);
    fx.write("shaderpacks/listed.zip", &listed_shader);
    fx.write("shaderpacks/archived.zip", &archived_shader);
    fx.write("resourcepacks/nostatus.zip", &missing_status_rp);

    let mock_body = serde_json::json!({
        sha1_hex_bytes(&listed_mod): modrinth_version_with_status(
            "v1", "p1", "listed.jar", &listed_mod,
            "https://cdn.modrinth.com/data/p1/versions/v1/listed.jar",
            Some("listed"),
        ),
        sha1_hex_bytes(&unlisted_mod): modrinth_version_with_status(
            "v2", "p2", "unlisted.jar", &unlisted_mod,
            "https://cdn.modrinth.com/data/p2/versions/v2/unlisted.jar",
            Some("unlisted"),
        ),
        sha1_hex_bytes(&archived_mod): modrinth_version_with_status(
            "v3", "p3", "archived.jar", &archived_mod,
            "https://cdn.modrinth.com/data/p3/versions/v3/archived.jar",
            Some("archived"),
        ),
        sha1_hex_bytes(&missing_status_mod): modrinth_version_with_status(
            "v4", "p4", "nostatus.jar", &missing_status_mod,
            "https://cdn.modrinth.com/data/p4/versions/v4/nostatus.jar",
            None,
        ),
        sha1_hex_bytes(&listed_shader): modrinth_version_with_status(
            "v5", "p5", "listed.zip", &listed_shader,
            "https://cdn.modrinth.com/data/p5/versions/v5/listed.zip",
            Some("listed"),
        ),
        sha1_hex_bytes(&archived_shader): modrinth_version_with_status(
            "v6", "p6", "archived.zip", &archived_shader,
            "https://cdn.modrinth.com/data/p6/versions/v6/archived.zip",
            Some("archived"),
        ),
        sha1_hex_bytes(&missing_status_rp): modrinth_version_with_status(
            "v7", "p7", "nostatus.zip", &missing_status_rp,
            "https://cdn.modrinth.com/data/p7/versions/v7/nostatus.zip",
            None,
        ),
    });
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(mock_body))
        .mount(&fx.server)
        .await;

    let preview = fx.petalfall.preview_pack_publish(ID).await.unwrap();
    let sources: HashMap<&str, FileSource> = preview
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.source))
        .collect();
    assert_eq!(sources["mods/listed.jar"], FileSource::Platform);
    assert_eq!(sources["shaderpacks/listed.zip"], FileSource::Platform);
    assert_eq!(sources["mods/unlisted.jar"], FileSource::Owner);
    assert_eq!(sources["mods/archived.jar"], FileSource::Owner);
    assert_eq!(sources["mods/nostatus.jar"], FileSource::Owner);
    assert_eq!(sources["shaderpacks/archived.zip"], FileSource::Owner);
    assert_eq!(sources["resourcepacks/nostatus.zip"], FileSource::Owner);

    let mut opts = base_options("https://pack.example.org/manifest.json", None);
    opts.include = vec!["mods".into(), "shaderpacks".into(), "resourcepacks".into()];
    opts.policies = BTreeMap::from([
        ("mods".into(), SyncPolicy::Managed),
        ("shaderpacks".into(), SyncPolicy::Soft),
        ("resourcepacks".into(), SyncPolicy::Soft),
    ]);
    opts.groups.clear();
    opts.file_groups.clear();

    let dest = fx.root.join("out-status");
    let outcome = fx
        .petalfall
        .publish_pack(ID, &opts, PASSPHRASE, &dest, None)
        .await
        .unwrap();
    assert_eq!(outcome.platform_files, 2);
    assert_eq!(outcome.owner_files, 5);
    assert_eq!(outcome.new_files, 5);

    // 非 listed 文件都必须落到 files/ 下供服主自托管。
    for bytes in [
        &unlisted_mod,
        &archived_mod,
        &missing_status_mod,
        &archived_shader,
        &missing_status_rp,
    ] {
        let h = sha256_hex_bytes(bytes);
        assert!(dest.join("files").join(&h[..2]).join(&h).is_file());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn destination_symlink_and_late_occupation_are_rejected() {
    let fx = setup_fixture().await;
    fx.write("config/a.toml", b"a=1\n");

    // 1. 指向空目录的符号链接或目录联接必须被 ensure_destination_empty 拒绝。
    let real_empty = fx.root.join("real-empty");
    std::fs::create_dir_all(&real_empty).unwrap();
    let link_dest = fx.root.join("linked-dest");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_dest.to_string_lossy(),
                &real_empty.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "测试夹具创建目录联接失败");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real_empty, &link_dest).unwrap();
    }
    let err = ensure_destination_empty(&link_dest).await.unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::DestinationNotEmpty(_))
    ));

    // 2. 写盘前窗口期内目标目录被占用时，二次检查必须拒绝写出。
    let mut opts = base_options("https://pack.example.org/manifest.json", None);
    opts.include = vec!["config".into()];
    opts.policies = BTreeMap::from([("config".into(), SyncPolicy::Soft)]);
    opts.groups.clear();
    opts.file_groups.clear();

    let late_dest = fx.root.join("late-occupied");
    let late_dest_hook = late_dest.clone();
    let err = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &opts,
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &late_dest,
            None,
            || mock_curseforge(&fx),
            move || {
                std::fs::create_dir_all(&late_dest_hook).unwrap();
                std::fs::write(late_dest_hook.join("intruder.txt"), b"x").unwrap();
                Ok(())
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::DestinationNotEmpty(_))
    ));
    assert!(!late_dest.join("manifest.json").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_batch_failure_preserves_earlier_modrinth_zip_hits() {
    use std::sync::atomic::AtomicUsize;

    struct FirstBatchOkSecondFails {
        calls: AtomicUsize,
        by_sha1: HashMap<String, (String, Vec<u8>)>,
    }

    impl wiremock::Respond for FirstBatchOkSecondFails {
        fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n > 0 {
                return ResponseTemplate::new(500);
            }
            let body: serde_json::Value = request.body_json().unwrap();
            let first_hash = body["hashes"][0].as_str().unwrap().to_owned();
            let (name, bytes) = &self.by_sha1[&first_hash];
            let url = format!("https://cdn.modrinth.com/data/pbatch/versions/v1/{name}");
            let resp = serde_json::json!({
                first_hash: modrinth_version_json("v1", "pbatch", name, bytes, &url),
            });
            ResponseTemplate::new(200).set_body_json(resp)
        }
    }

    let fx = setup_fixture().await;
    let mut by_sha1: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    for i in 0..=HASHES_BATCH {
        let name = format!("rp-{i:04}.zip");
        let bytes = format!("resourcepack-content-{i:04}").into_bytes();
        fx.write(&format!("resourcepacks/{name}"), &bytes);
        by_sha1.insert(sha1_hex_bytes(&bytes), (name, bytes));
    }

    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(FirstBatchOkSecondFails {
            calls: AtomicUsize::new(0),
            by_sha1,
        })
        .mount(&fx.server)
        .await;

    let preview = fx.petalfall.preview_pack_publish(ID).await.unwrap();
    let platform_hits = preview
        .files
        .iter()
        .filter(|f| f.source == FileSource::Platform)
        .count();
    let owner_hits = preview
        .files
        .iter()
        .filter(|f| f.source == FileSource::Owner)
        .count();
    assert_eq!(
        platform_hits, 1,
        "第一批已命中的平台文件不应因后续批次失败被丢弃"
    );
    assert_eq!(owner_hits, HASHES_BATCH);
}

const MANIFEST_URL: &str = "https://pack.example.org/manifest.json";

/// 指到 mock 的 CurseForge 客户端，重试压到毫秒级：接口回 5xx 的用例不用干等退避。
fn mock_curseforge(fx: &PublishFixture) -> Result<CurseForgeClient> {
    Ok(fx
        .petalfall
        .curseforge_client()?
        .with_retry(petalfall_base::retry::RetryPolicy {
            max_attempts: 2,
            initial_delay: std::time::Duration::from_millis(1),
            max_delay: std::time::Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        }))
}

fn key_missing() -> Result<CurseForgeClient> {
    Err(CoreError::ModPlatform(
        petalfall_modplatform::Error::CurseForgeKeyMissing,
    ))
}

/// 指纹反查返回的一个可用的文件对象，指纹按 `bytes` 算；`download_url` 为 `None` 时写 `null`。
fn curseforge_file_json(
    project: u32,
    file_id: u32,
    name: &str,
    bytes: &[u8],
    sha1: &str,
    download_url: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "id": file_id,
        "modId": project,
        "displayName": name,
        "fileName": name,
        "hashes": [{"value": sha1, "algo": 1}, {"value": "0123456789abcdef0123456789abcdef", "algo": 2}],
        "fileLength": bytes.len(),
        "downloadUrl": download_url,
        "fileFingerprint": petalfall_modplatform::curseforge_fingerprint(bytes),
        "fileStatus": 4,
        "isAvailable": true
    })
}

async fn mount_fingerprint_matches(server: &MockServer, files: Vec<serde_json::Value>) {
    let matches: Vec<serde_json::Value> = files
        .into_iter()
        .map(|file| serde_json::json!({"id": file["modId"].clone(), "file": file}))
        .collect();
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {"isCacheBuilt": true, "exactMatches": matches}
        })))
        .mount(server)
        .await;
}

async fn mount_modrinth_sodium(server: &MockServer, sodium: &[u8]) {
    let url = "https://cdn.modrinth.com/data/proj-sodium/versions/v1/sodium.jar";
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            sha1_hex_bytes(sodium): modrinth_version_json("v1", "proj-sodium", "sodium.jar", sodium, url),
        })))
        .mount(server)
        .await;
}

/// `server` 收到的每次指纹反查请求里的指纹，按请求先后。
async fn requested_fingerprints(server: &MockServer) -> Vec<Vec<u64>> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/v1/fingerprints")
        .map(|request| {
            let body: serde_json::Value = request.body_json().unwrap();
            body["fingerprints"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_u64().unwrap())
                .collect()
        })
        .collect()
}

fn mods_and_shaders_options() -> PublishOptions {
    let mut opts = base_options(MANIFEST_URL, None);
    opts.include = vec!["mods".into(), "shaderpacks".into()];
    opts.policies = BTreeMap::from([
        ("mods".into(), SyncPolicy::Managed),
        ("shaderpacks".into(), SyncPolicy::Soft),
    ]);
    opts.groups.clear();
    opts.file_groups.clear();
    opts
}

fn blob_written(dest: &Path, bytes: &[u8]) -> bool {
    let hash = sha256_hex_bytes(bytes);
    dest.join("files").join(&hash[..2]).join(&hash).is_file()
}

fn read_back(fx: &PublishFixture, dest: &Path) -> SyncManifest {
    let bytes = std::fs::read(dest.join("manifest.json")).unwrap();
    let sig = std::fs::read_to_string(dest.join("manifest.json.minisig")).unwrap();
    let url = Url::parse(MANIFEST_URL).unwrap();
    open_signed_manifest(&bytes, &sig, &fx.signer_pub, &url)
        .unwrap()
        .manifest
}

fn manifest_entry<'a>(manifest: &'a SyncManifest, rel: &str) -> &'a SyncFile {
    manifest
        .files
        .iter()
        .find(|file| file.path.as_str() == rel)
        .unwrap()
}

fn entry_downloads(manifest: &SyncManifest, rel: &str) -> Vec<String> {
    manifest_entry(manifest, rel)
        .downloads
        .iter()
        .map(|url| url.as_str().to_owned())
        .collect()
}

/// Modrinth 认不出的文件向 CurseForge 认：
/// - 文件对象给了地址：写那个地址、不标受限；同一指纹先命中一个 SHA-1 不同的文件，逐个比后认对的那个；
/// - 文件对象不给、端点 403、拼出的地址探到 200：写线上 CDN 的规范地址、标受限；
/// - 文件对象给空串、端点给了地址：写端点的地址、不标受限；
/// - 探到 404、SHA-1 对不上、文件对象的地址主机不对：由服主托管，主机不对的也不再去问端点；
/// - Modrinth 认出的不进指纹请求。
///
/// 带标记的清单过了发布末尾的读回复核，再读回来标记与写进去的一致。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_files_are_published_as_platform_files_with_their_origin() {
    let fx = setup_fixture().await;
    let sodium = b"modrinth-sodium-jar-bytes".to_vec();
    let jei = b"curseforge-jei-jar-bytes".to_vec();
    let slime = b"curseforge-restricted-useful-slime-jar".to_vec();
    let endpoint_zip = b"curseforge-endpoint-shader-zip".to_vec();
    let gone = b"curseforge-gone-from-cdn-jar".to_vec();
    let collision = b"curseforge-fingerprint-collision-jar".to_vec();
    let foreign = b"curseforge-foreign-host-jar".to_vec();
    fx.write("mods/sodium.jar", &sodium);
    fx.write("mods/jei.jar", &jei);
    fx.write("mods/slime.jar", &slime);
    fx.write("shaderpacks/endpoint.zip", &endpoint_zip);
    fx.write("mods/gone.jar", &gone);
    fx.write("mods/collision.jar", &collision);
    fx.write("mods/foreign.jar", &foreign);
    mount_modrinth_sodium(&fx.server, &sodium).await;

    let jei_url = "https://edge.forgecdn.net/files/5101/234/jei-1.21.1-neoforge-19.21.0.247.jar";
    let slime_name = "UsefulSlime-neoforge-1.21-1.12.1.jar";
    let endpoint_url = "https://mediafilez.forgecdn.net/files/7001/5/endpoint.zip";
    mount_fingerprint_matches(
        &fx.server,
        vec![
            curseforge_file_json(
                900_001,
                6_000_001,
                "decoy.jar",
                &jei,
                &"0".repeat(40),
                Some("https://edge.forgecdn.net/files/6000/1/decoy.jar"),
            ),
            curseforge_file_json(
                238_222,
                5_101_234,
                "jei-1.21.1-neoforge-19.21.0.247.jar",
                &jei,
                &sha1_hex_bytes(&jei).to_ascii_uppercase(),
                Some(jei_url),
            ),
            curseforge_file_json(
                417_702,
                6_282_838,
                slime_name,
                &slime,
                &sha1_hex_bytes(&slime),
                None,
            ),
            curseforge_file_json(
                500_002,
                7_001_005,
                "endpoint.zip",
                &endpoint_zip,
                &sha1_hex_bytes(&endpoint_zip),
                Some(""),
            ),
            curseforge_file_json(
                500_003,
                7_002_001,
                "gone.jar",
                &gone,
                &sha1_hex_bytes(&gone),
                None,
            ),
            curseforge_file_json(
                500_004,
                7_003_001,
                "collision.jar",
                &collision,
                &sha1_hex_bytes(b"some-other-file"),
                Some("https://edge.forgecdn.net/files/7003/1/collision.jar"),
            ),
            curseforge_file_json(
                500_005,
                7_004_001,
                "foreign.jar",
                &foreign,
                &sha1_hex_bytes(&foreign),
                Some("https://downloads.example.net/files/7004/1/foreign.jar"),
            ),
        ],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/417702/files/6282838/download-url"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&fx.server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(format!("/files/6282/838/{slime_name}")))
        .respond_with(ResponseTemplate::new(200))
        .mount(&fx.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/500002/files/7001005/download-url"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": endpoint_url})),
        )
        .mount(&fx.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/500003/files/7002001/download-url"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&fx.server)
        .await;
    Mock::given(method("HEAD"))
        .and(path("/files/7002/1/gone.jar"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&fx.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/500005/files/7004001/download-url"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"data": "https://edge.forgecdn.net/files/7004/1/foreign.jar"}),
        ))
        .expect(0)
        .mount(&fx.server)
        .await;

    // 1. 预览：来源与受限标记。
    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, || mock_curseforge(&fx))
        .await
        .unwrap();
    let previewed: HashMap<&str, (FileSource, bool)> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), (file.source, file.restricted)))
        .collect();
    assert_eq!(
        previewed,
        HashMap::from([
            ("mods/sodium.jar", (FileSource::Platform, false)),
            ("mods/jei.jar", (FileSource::Platform, false)),
            ("mods/slime.jar", (FileSource::Platform, true)),
            ("shaderpacks/endpoint.zip", (FileSource::Platform, false)),
            ("mods/gone.jar", (FileSource::Owner, false)),
            ("mods/collision.jar", (FileSource::Owner, false)),
            ("mods/foreign.jar", (FileSource::Owner, false)),
        ])
    );

    // 2. 正式发布：计数、阶段事件与自托管文件。
    let dest = fx.root.join("out-curseforge");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &mods_and_shaders_options(),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            Some(&tx),
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(outcome.platform_files, 4);
    assert_eq!(outcome.owner_files, 3);
    assert_eq!(outcome.new_files, 3);
    let mut stages = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event {
            CoreEvent::Publish(stage) => stages.push(stage),
            CoreEvent::Stage(text) => panic!("发布的阶段都该带种类，多出一句：{text}"),
            _ => {}
        }
    }
    assert_eq!(
        stages,
        [
            PublishStage::Hash { count: 7 },
            PublishStage::QueryModrinth { count: 6 },
            PublishStage::QueryCurseforge { count: 6 },
            PublishStage::Write { count: 3 },
            PublishStage::Verify,
            PublishStage::Published { path: dest.clone() },
        ]
    );
    for bytes in [&sodium, &jei, &slime, &endpoint_zip] {
        assert!(!blob_written(&dest, bytes));
    }
    for bytes in [&gone, &collision, &foreign] {
        assert!(blob_written(&dest, bytes));
    }

    // 3. 读回清单：地址与标记。
    let manifest = read_back(&fx, &dest);
    assert_eq!(entry_downloads(&manifest, "mods/jei.jar"), vec![jei_url]);
    assert_eq!(
        manifest_entry(&manifest, "mods/jei.jar").curseforge,
        Some(SyncCurseForgeRef {
            project: 238_222,
            file: 5_101_234,
            restricted: false,
        })
    );
    assert_eq!(
        entry_downloads(&manifest, "mods/slime.jar"),
        vec![format!(
            "https://edge.forgecdn.net/files/6282/838/{slime_name}"
        )]
    );
    assert_eq!(
        manifest_entry(&manifest, "mods/slime.jar").curseforge,
        Some(SyncCurseForgeRef {
            project: 417_702,
            file: 6_282_838,
            restricted: true,
        })
    );
    assert_eq!(
        entry_downloads(&manifest, "shaderpacks/endpoint.zip"),
        vec![endpoint_url]
    );
    assert_eq!(
        manifest_entry(&manifest, "shaderpacks/endpoint.zip").curseforge,
        Some(SyncCurseForgeRef {
            project: 500_002,
            file: 7_001_005,
            restricted: false,
        })
    );
    assert_eq!(
        manifest_entry(&manifest, "mods/sodium.jar").curseforge,
        None
    );
    for rel in ["mods/gone.jar", "mods/collision.jar", "mods/foreign.jar"] {
        assert!(entry_downloads(&manifest, rel).is_empty(), "{rel}");
        assert_eq!(manifest_entry(&manifest, rel).curseforge, None, "{rel}");
    }

    // 4. 预览与发布各问一次 CurseForge，都只带 Modrinth 认不出的那 6 个文件的指纹。
    let mut expected: Vec<u64> = [&jei, &slime, &endpoint_zip, &gone, &collision, &foreign]
        .iter()
        .map(|bytes| u64::from(petalfall_modplatform::curseforge_fingerprint(bytes)))
        .collect();
    expected.sort_unstable();
    assert!(
        !expected.contains(&u64::from(petalfall_modplatform::curseforge_fingerprint(
            &sodium
        )))
    );
    assert_eq!(
        requested_fingerprints(&fx.server).await,
        vec![expected.clone(), expected]
    );
}

/// CurseForge 接口回 500：发布照常成功，Modrinth 认出的仍是平台文件，CurseForge 的候选由服主托管。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_outage_leaves_candidates_owner_hosted() {
    let fx = setup_fixture().await;
    let sodium = b"modrinth-sodium-jar-bytes".to_vec();
    let jei = b"curseforge-jei-jar-bytes".to_vec();
    fx.write("mods/sodium.jar", &sodium);
    fx.write("mods/jei.jar", &jei);
    mount_modrinth_sodium(&fx.server, &sodium).await;
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&fx.server)
        .await;

    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, || mock_curseforge(&fx))
        .await
        .unwrap();
    let sources: HashMap<&str, FileSource> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.source))
        .collect();
    assert_eq!(sources["mods/sodium.jar"], FileSource::Platform);
    assert_eq!(sources["mods/jei.jar"], FileSource::Owner);

    let dest = fx.root.join("out-outage");
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &mods_and_shaders_options(),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!((outcome.platform_files, outcome.owner_files), (1, 1));
    assert!(blob_written(&dest, &jei));
    let manifest = read_back(&fx, &dest);
    assert!(entry_downloads(&manifest, "mods/jei.jar").is_empty());
    assert_eq!(manifest_entry(&manifest, "mods/jei.jar").curseforge, None);
    assert!(
        !requested_fingerprints(&fx.server).await.is_empty(),
        "该向 CurseForge 问过"
    );
}

/// 选了全部自己托管：平台认得出的 jar 也输出到 files/，清单里不带平台地址，发布时不问 Modrinth 与 CurseForge。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn self_host_all_outputs_platform_files_without_asking_platforms() {
    let fx = setup_fixture().await;
    let sodium = b"modrinth-sodium-jar-bytes".to_vec();
    let jei = b"curseforge-jei-jar-bytes".to_vec();
    fx.write("mods/sodium.jar", &sodium);
    fx.write("mods/jei.jar", &jei);
    mount_modrinth_sodium(&fx.server, &sodium).await;
    mount_fingerprint_matches(
        &fx.server,
        vec![curseforge_file_json(
            238_222,
            5_101_234,
            "jei.jar",
            &jei,
            &sha1_hex_bytes(&jei),
            Some("https://edge.forgecdn.net/files/5101/234/jei.jar"),
        )],
    )
    .await;

    let mut options = mods_and_shaders_options();
    options.self_host_all = true;
    let dest = fx.root.join("out-self-host");
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &options,
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();

    assert_eq!((outcome.platform_files, outcome.owner_files), (0, 2));
    assert!(blob_written(&dest, &sodium));
    assert!(blob_written(&dest, &jei));
    let manifest = read_back(&fx, &dest);
    for rel in ["mods/sodium.jar", "mods/jei.jar"] {
        assert!(
            entry_downloads(&manifest, rel).is_empty(),
            "{rel} 不该带平台地址"
        );
        assert_eq!(manifest_entry(&manifest, rel).curseforge, None);
    }
    assert_eq!(
        manifest.files_base.as_ref().map(Url::as_str),
        Some("https://pack.example.org/files/")
    );
    assert!(
        fx.server.received_requests().await.unwrap().is_empty(),
        "全部自己托管时不该向任何平台发请求"
    );
}

/// 订阅链接与上传说明按发布那一刻的界面语言写，文件名也是；正文的逐句断言在 `publish_notes`。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notes_follow_the_interface_language() {
    let mut fx = setup_fixture().await;
    fx.write("mods/own.jar", b"owner-hosted-jar-bytes");
    let mut options = mods_and_shaders_options();
    options.self_host_all = true;

    for (lang, link_file, guide_file, first_line) in [
        (
            UiLanguage::EnUs,
            "Subscription link.txt",
            "Upload instructions.txt",
            "Modpack: 莲华生存 (lotus-pack)",
        ),
        (
            UiLanguage::ZhTw,
            "訂閱連結.txt",
            "上傳說明.txt",
            "整合包：莲华生存（lotus-pack）",
        ),
    ] {
        fx.petalfall.set_language(lang);
        let dest = fx.root.join(link_file);
        let outcome = fx
            .petalfall
            .publish_pack(ID, &options, PASSPHRASE, &dest, None)
            .await
            .unwrap();

        let mut texts: Vec<String> = std::fs::read_dir(&dest)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".txt"))
            .collect();
        texts.sort();
        let mut expected = vec![link_file.to_owned(), guide_file.to_owned()];
        expected.sort();
        assert_eq!(texts, expected);
        assert_eq!(
            std::fs::read_to_string(dest.join(link_file)).unwrap(),
            format!("{}\n", outcome.link)
        );
        let guide = std::fs::read_to_string(dest.join(guide_file)).unwrap();
        assert_eq!(guide.lines().next(), Some(first_line));
    }
}

/// 弹窗拦不住的几种填写错误：各报各的种类，简体中文的句子不变，目标目录不建。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_the_dialog_lets_through_name_what_is_wrong() {
    use serde_json::json;

    let fx = setup_fixture().await;
    let with = |edit: &dyn Fn(&mut PublishOptions)| {
        let mut options = base_options("https://pack.example.org/manifest.json", None);
        edit(&mut options);
        options
    };
    let server = |name: &str, address: &str| PublishServer {
        name: name.into(),
        address: address.into(),
    };
    let dest = fx.root.join("out-refused");
    for (options, wire, sentence) in [
        (
            with(&|o| o.name = "长".repeat(65)),
            json!({ "reason": "text_length", "field": "pack_name", "max": 64 }),
            "整合包清单不合规：pack.name 长度必须在 1 到 64 个字符之间",
        ),
        (
            with(&|o| o.name = "莲华\t生存".into()),
            json!({ "reason": "control_char", "field": "pack_name", "text": "莲华\t生存" }),
            "整合包清单不合规：pack.name 不能包含控制字符",
        ),
        (
            with(&|o| o.groups[0].name = "高清\t光影".into()),
            json!({ "reason": "control_char", "field": "group_name", "text": "高清\t光影" }),
            "整合包清单不合规：groups[].name 不能包含控制字符",
        ),
        (
            with(&|o| o.servers = vec![server("主服\t一区", "mc.example.org")]),
            json!({ "reason": "control_char", "field": "server_name", "text": "主服\t一区" }),
            "整合包清单不合规：servers[].name 不能包含控制字符",
        ),
        (
            with(&|o| o.valid_days = Some(3651)),
            json!({ "reason": "valid_days", "max": 3650 }),
            "整合包清单不合规：有效天数必须在 1 到 3650 之间",
        ),
        (
            with(&|o| o.servers = vec![server("主服", "mc.example.org\t25565")]),
            json!({ "reason": "server_address", "address": "mc.example.org\t25565" }),
            "整合包清单不合规：servers[].address 不能为空且不能包含控制字符",
        ),
        (
            with(&|o| o.servers = vec![server("主服", "mc.example.org:99999")]),
            json!({ "reason": "server_address", "address": "mc.example.org:99999" }),
            "整合包清单不合规：服务器地址无效（mc.example.org:99999）：服务器地址「mc.example.org:99999」不合法：端口须是 1 到 65535 的整数",
        ),
    ] {
        let err = fx
            .petalfall
            .publish_pack_with_hook(
                ID,
                &options,
                PublishAuth::Passphrase(PASSPHRASE.into()),
                &dest,
                None,
                || mock_curseforge(&fx),
                || Ok(()),
            )
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), sentence);
        let CoreError::SignedSync(SignedSyncError::Publish(refusal)) = err else {
            panic!("{err:?}");
        };
        assert_eq!(serde_json::to_value(refusal).unwrap(), wire);
        assert!(!dest.exists());
    }
}

/// HTTPS 清单配 http 基址：订阅端只按清单协议放行 http，这样发出去玩家下不了自托管文件，发布时就拒掉。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn https_manifest_with_http_files_base_is_rejected() {
    let fx = setup_fixture().await;
    fx.write("mods/own.jar", b"owner-hosted-jar-bytes");
    let mut options = mods_and_shaders_options();
    options.files_base = Some("http://files.example.org/files/".into());
    let dest = fx.root.join("out-mixed-scheme");
    let err = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &options,
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            key_missing,
            || Ok(()),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::SignedSync(SignedSyncError::Manifest(SyncManifestError::Invalid(msg)))
                if msg.contains("HTTPS")
        ),
        "{err:?}"
    );
    assert!(!dest.exists(), "校验失败不应创建目标目录");
}

/// 没有 CurseForge key：一个 CurseForge 请求都不发，候选由服主托管。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_curseforge_key_sends_no_curseforge_request() {
    let fx = setup_fixture().await;
    let jei = b"curseforge-jei-jar-bytes".to_vec();
    fx.write("mods/jei.jar", &jei);
    mount_fingerprint_matches(
        &fx.server,
        vec![curseforge_file_json(
            238_222,
            5_101_234,
            "jei.jar",
            &jei,
            &sha1_hex_bytes(&jei),
            Some("https://edge.forgecdn.net/files/5101/234/jei.jar"),
        )],
    )
    .await;

    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, key_missing)
        .await
        .unwrap();
    assert_eq!(preview.files.len(), 1);
    assert_eq!(preview.files[0].source, FileSource::Owner);

    let dest = fx.root.join("out-no-key");
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &mods_and_shaders_options(),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            key_missing,
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!((outcome.platform_files, outcome.owner_files), (0, 1));
    assert!(blob_written(&dest, &jei));
    let requests = fx.server.received_requests().await.unwrap();
    assert!(
        requests.iter().all(|r| !r.url.path().starts_with("/v1/")),
        "没有 key 时不该发出任何 CurseForge 请求：{:?}",
        requests.iter().map(|r| r.url.path()).collect::<Vec<_>>()
    );
}

/// TaCZ 自己往 `tacz/` 写的东西：默认枪包文件夹（里面的 zip 也不是直接放在 `tacz/` 下的枪包）、导出状态与预加载配置。
fn write_tacz_generated(fx: &PublishFixture) {
    fx.write(
        "tacz/tacz_default_gun/gunpack.meta.json",
        br#"{"namespace":"tacz"}"#,
    );
    fx.write(
        "tacz/tacz_default_gun/assets/tacz/bundled.zip",
        b"default-gun-pack-nested-zip",
    );
    fx.write("tacz/.export-state.json", b"{}");
    fx.write("tacz/tacz-pre.toml", b"DefaultPackDebug = false\n");
}

/// 只纳入 `include` 的发布选项，不写策略，各项走默认策略。
fn tacz_options(include: &[&str]) -> PublishOptions {
    let mut opts = base_options(MANIFEST_URL, None);
    opts.include = include.iter().map(|entry| (*entry).to_owned()).collect();
    opts.policies.clear();
    opts.groups.clear();
    opts.file_groups.clear();
    opts
}

/// `tacz/` 下只有直接放着的 zip 进预览与清单，TaCZ 生成的文件夹与文件都不进；枪包默认受管、默认纳入，
/// 清单声明 tacz@1，并过了发布末尾的读回复核。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tacz_gun_pack_zips_are_published_managed_and_declare_their_capability() {
    let fx = setup_fixture().await;
    let cibr_path = "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip";
    let hare_path = "tacz/HareTactics_Pack_v1.1.0 (1).zip";
    let cibr = b"tacz-cibr-guns-pack-zip".to_vec();
    let hare = b"tacz-hare-tactics-pack-zip".to_vec();
    fx.write(cibr_path, &cibr);
    fx.write(hare_path, &hare);
    write_tacz_generated(&fx);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&fx.server)
        .await;
    mount_fingerprint_matches(&fx.server, Vec::new()).await;

    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, || mock_curseforge(&fx))
        .await
        .unwrap();
    let tacz = preview
        .entries
        .iter()
        .find(|entry| entry.entry == "tacz")
        .unwrap();
    assert_eq!(
        tacz,
        &PublishDirStat {
            entry: "tacz".into(),
            policy: SyncPolicy::Managed,
            allowed: vec![SyncPolicy::Managed, SyncPolicy::Soft, SyncPolicy::Seed],
            files: 2,
            bytes: (cibr.len() + hare.len()) as u64,
            included: true,
        }
    );
    let previewed: Vec<(&str, FileSource)> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.source))
        .collect();
    assert_eq!(
        previewed,
        vec![
            (hare_path, FileSource::Owner),
            (cibr_path, FileSource::Owner)
        ]
    );

    let dest = fx.root.join("out-tacz");
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &tacz_options(&["tacz"]),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        (
            outcome.platform_files,
            outcome.owner_files,
            outcome.new_files
        ),
        (0, 2, 2)
    );
    for bytes in [&cibr, &hare] {
        assert!(blob_written(&dest, bytes));
    }

    let manifest = read_back(&fx, &dest);
    assert_eq!(manifest.requires, vec!["sync@1", "tacz@1"]);
    let published: Vec<(&str, SyncPolicy)> = manifest
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.policy))
        .collect();
    assert_eq!(
        published,
        vec![
            (hare_path, SyncPolicy::Managed),
            (cibr_path, SyncPolicy::Managed)
        ]
    );
}

/// 纳入了 tacz 而目录里只有 TaCZ 自己生成的东西：tacz 一行没有文件、默认不纳入，清单里没有 tacz 路径，
/// 也只声明 sync@1。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tacz_without_gun_pack_zips_publishes_with_the_base_capability_only() {
    let fx = setup_fixture().await;
    write_tacz_generated(&fx);
    fx.write("config/a.toml", b"a=1\n");

    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, || mock_curseforge(&fx))
        .await
        .unwrap();
    let tacz = preview
        .entries
        .iter()
        .find(|entry| entry.entry == "tacz")
        .unwrap();
    assert_eq!((tacz.files, tacz.included), (0, false));
    assert_eq!(
        preview
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        vec!["config/a.toml"]
    );

    let dest = fx.root.join("out-tacz-empty");
    fx.petalfall
        .publish_pack_with_hook(
            ID,
            &tacz_options(&["config", "tacz"]),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();
    let manifest = read_back(&fx, &dest);
    assert_eq!(manifest.requires, vec!["sync@1"]);
    assert_eq!(
        manifest
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        vec!["config/a.toml"]
    );
}

/// MCEF 的运行库与它的校验和随 mods 一起进预览与清单，受管、服主托管；下载途中留下的压缩包与临时校验和、
/// 浏览器缓存 mcef-cache、mods 下别的子目录都不进。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcef_libraries_are_published_with_mods_without_download_leftovers() {
    let fx = setup_fixture().await;
    let jar = b"mcef-forge-jar-bytes".to_vec();
    let libcef = b"libcef-dll-bytes".to_vec();
    let locale = b"zh-cn-locale-pak-bytes".to_vec();
    let checksum = b"SHA256 E98C385542620F31 windows_amd64.tar.gz".to_vec();
    fx.write("mods/mcef-forge-2.1.6-1.20.1.jar", &jar);
    fx.write("mods/mcef-libraries/windows_amd64/libcef.dll", &libcef);
    fx.write(
        "mods/mcef-libraries/windows_amd64/locales/zh-CN.pak",
        &locale,
    );
    fx.write("mods/mcef-libraries/windows_amd64.tar.gz.sha256", &checksum);
    fx.write(
        "mods/mcef-libraries/windows_amd64.tar.gz",
        b"half-downloaded-archive",
    );
    fx.write(
        "mods/mcef-libraries/windows_amd64.tar.gz.sha256.temp",
        b"checksum-being-compared",
    );
    fx.write("mods/mcef-cache/LocalPrefs.json", b"{}");
    fx.write("mods/notes/readme.txt", b"not-a-mod");
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&fx.server)
        .await;
    mount_fingerprint_matches(&fx.server, Vec::new()).await;
    let expected = [
        "mods/mcef-forge-2.1.6-1.20.1.jar",
        "mods/mcef-libraries/windows_amd64.tar.gz.sha256",
        "mods/mcef-libraries/windows_amd64/libcef.dll",
        "mods/mcef-libraries/windows_amd64/locales/zh-CN.pak",
    ];

    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, || mock_curseforge(&fx))
        .await
        .unwrap();
    let mods = preview
        .entries
        .iter()
        .find(|entry| entry.entry == "mods")
        .unwrap();
    assert_eq!(
        (mods.files, mods.bytes),
        (
            4,
            (jar.len() + libcef.len() + locale.len() + checksum.len()) as u64
        )
    );
    let previewed: Vec<(&str, FileSource)> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.source))
        .collect();
    assert_eq!(
        previewed,
        expected
            .iter()
            .map(|path| (*path, FileSource::Owner))
            .collect::<Vec<_>>()
    );

    let dest = fx.root.join("out-mcef");
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &tacz_options(&["mods"]),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!((outcome.platform_files, outcome.owner_files), (0, 4));
    for bytes in [&jar, &libcef, &locale, &checksum] {
        assert!(blob_written(&dest, bytes));
    }
    let manifest = read_back(&fx, &dest);
    let published: Vec<(&str, SyncPolicy)> = manifest
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.policy))
        .collect();
    assert_eq!(
        published,
        expected
            .iter()
            .map(|path| (*path, SyncPolicy::Managed))
            .collect::<Vec<_>>()
    );
}

/// `tacz/` 下的 zip 与资源包、光影一样向平台认：Modrinth 认出的写 Modrinth 地址；认不出的按指纹问 CurseForge，
/// 认出的写 CurseForge 地址并带出处；两边都认不出的由服主托管。只有托管的那个落进 files/。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tacz_gun_packs_are_identified_on_modrinth_then_curseforge() {
    let fx = setup_fixture().await;
    let modrinth_pack = b"tacz-modrinth-gun-pack-zip".to_vec();
    let curseforge_pack = b"tacz-curseforge-gun-pack-zip".to_vec();
    let owner_pack = b"tacz-owner-gun-pack-zip".to_vec();
    let modrinth_path = "tacz/modrinth_guns.zip";
    // 扩展名大写的也是枪包。
    let curseforge_path = "tacz/CurseForge_Guns.ZIP";
    let owner_path = "tacz/[Tacz1.1.7+]Owner_Guns (1).zip";
    fx.write(modrinth_path, &modrinth_pack);
    fx.write(curseforge_path, &curseforge_pack);
    fx.write(owner_path, &owner_pack);

    let modrinth_url = "https://cdn.modrinth.com/data/proj-guns/versions/v1/modrinth_guns.zip";
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            sha1_hex_bytes(&modrinth_pack): modrinth_version_json(
                "v1", "proj-guns", "modrinth_guns.zip", &modrinth_pack, modrinth_url
            ),
        })))
        .mount(&fx.server)
        .await;
    let curseforge_url = "https://edge.forgecdn.net/files/7100/1/CurseForge_Guns.ZIP";
    mount_fingerprint_matches(
        &fx.server,
        vec![curseforge_file_json(
            600_001,
            7_100_001,
            "CurseForge_Guns.ZIP",
            &curseforge_pack,
            &sha1_hex_bytes(&curseforge_pack),
            Some(curseforge_url),
        )],
    )
    .await;

    let preview = fx
        .petalfall
        .preview_pack_publish_with(ID, || mock_curseforge(&fx))
        .await
        .unwrap();
    let previewed: HashMap<&str, FileSource> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.source))
        .collect();
    assert_eq!(
        previewed,
        HashMap::from([
            (modrinth_path, FileSource::Platform),
            (curseforge_path, FileSource::Platform),
            (owner_path, FileSource::Owner),
        ])
    );

    let dest = fx.root.join("out-tacz-platform");
    let outcome = fx
        .petalfall
        .publish_pack_with_hook(
            ID,
            &tacz_options(&["tacz"]),
            PublishAuth::Passphrase(PASSPHRASE.into()),
            &dest,
            None,
            || mock_curseforge(&fx),
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        (
            outcome.platform_files,
            outcome.owner_files,
            outcome.new_files
        ),
        (2, 1, 1)
    );
    assert!(!blob_written(&dest, &modrinth_pack));
    assert!(!blob_written(&dest, &curseforge_pack));
    assert!(blob_written(&dest, &owner_pack));

    let manifest = read_back(&fx, &dest);
    assert_eq!(manifest.requires, vec!["sync@1", "tacz@1"]);
    assert_eq!(
        entry_downloads(&manifest, modrinth_path),
        vec![modrinth_url]
    );
    assert_eq!(manifest_entry(&manifest, modrinth_path).curseforge, None);
    assert_eq!(
        entry_downloads(&manifest, curseforge_path),
        vec![curseforge_url]
    );
    assert_eq!(
        manifest_entry(&manifest, curseforge_path).curseforge,
        Some(SyncCurseForgeRef {
            project: 600_001,
            file: 7_100_001,
            restricted: false,
        })
    );
    assert!(entry_downloads(&manifest, owner_path).is_empty());

    // 预览与发布各问一次 CurseForge，都只带 Modrinth 认不出的那两个枪包的指纹。
    let mut expected: Vec<u64> = [&curseforge_pack, &owner_pack]
        .iter()
        .map(|bytes| u64::from(petalfall_modplatform::curseforge_fingerprint(bytes)))
        .collect();
    expected.sort_unstable();
    assert_eq!(
        requested_fingerprints(&fx.server).await,
        vec![expected.clone(), expected]
    );
}

/// 免密授权：口令错不留授权；授权后不给口令也能发布，签名是原来那把主钥；撤销后读不到授权。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grant_publishes_without_the_passphrase_until_revoked() {
    let fx = setup_fixture().await;
    fx.write("config/app.toml", b"mode = 1\n");
    let mut opts = base_options("https://pack.example.org/manifest.json", None);
    opts.include = vec!["config".into()];
    opts.policies = BTreeMap::from([("config".into(), SyncPolicy::Soft)]);
    opts.groups.clear();
    opts.file_groups.clear();

    let err = fx
        .petalfall
        .grant_publish("lotus-pack", "wrong-passphrase")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::SignedSync(SignedSyncError::PassphraseWrong)
    ));
    assert!(
        fx.petalfall
            .publish_grant("lotus-pack")
            .await
            .unwrap()
            .is_none()
    );

    fx.petalfall
        .grant_publish("lotus-pack", PASSPHRASE)
        .await
        .unwrap();
    let grant = fx
        .petalfall
        .publish_grant("lotus-pack")
        .await
        .unwrap()
        .expect("授权后应读得到");
    let dest = fx.root.join("out-grant");
    let outcome = fx
        .petalfall
        .publish_pack_with_grant(ID, &opts, grant, &dest, None)
        .await
        .unwrap();
    assert_eq!((outcome.epoch, outcome.serial), (1, 1));
    let signed = open_signed_manifest(
        &std::fs::read(dest.join("manifest.json")).unwrap(),
        &std::fs::read_to_string(dest.join("manifest.json.minisig")).unwrap(),
        &fx.signer_pub,
        &Url::parse("https://pack.example.org/manifest.json").unwrap(),
    )
    .unwrap();
    assert_eq!(signed.manifest.release.stamp.serial, 1);

    assert!(
        fx.petalfall
            .revoke_publish_grant("lotus-pack")
            .await
            .unwrap()
    );
    assert!(
        fx.petalfall
            .publish_grant("lotus-pack")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !fx.petalfall
            .revoke_publish_grant("lotus-pack")
            .await
            .unwrap()
    );
}
