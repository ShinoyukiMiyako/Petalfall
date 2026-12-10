//! 服主发布密钥的查询、创建与强制备份、从备份恢复及使用备用钥换钥命令。
//!
//! 口令参数只经 IPC 传入后端，严禁写入日志、错误 `detail` 或磁盘。

use std::path::Path;

use petalfall_base::minisign::SignerKey;
use petalfall_core::pack_signed::PublisherState;
use serde::Serialize;
use tauri::State;

use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::pack_publish::{options_from_arg, PublishOptionsArg};
use crate::commands::pack_signed::SignerDto;
use crate::commands::CommandError;
use crate::facade::Facade;

// ---------------------------------------------------------------- DTO

/// 本机已登记的发布者密钥与发布进度摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublisherDto {
    pub pack_id: String,
    pub signer: SignerDto,
    pub backup_keys: Vec<SignerDto>,
    pub epoch: u64,
    pub serial: u64,
    pub manifest_url: Option<String>,
    pub files_base: Option<String>,
    pub backup_exported: bool,
}

pub(crate) fn publisher_to_dto(state: PublisherState) -> Result<PublisherDto, CommandError> {
    let signer = signer_dto_from_base64(&state.signer)?;
    let backup_keys = state
        .backup_keys
        .iter()
        .map(|raw| signer_dto_from_base64(raw))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PublisherDto {
        pack_id: state.pack_id,
        signer,
        backup_keys,
        epoch: state.epoch,
        serial: state.serial,
        manifest_url: state.manifest_url,
        files_base: state.files_base,
        backup_exported: state.backup_exported_at > 0,
    })
}

fn signer_dto_from_base64(raw: &str) -> Result<SignerDto, CommandError> {
    let key = SignerKey::from_base64(raw)
        .map_err(|err| CommandError::internal(format!("发布者公钥格式无效：{err}")))?;
    Ok(SignerDto {
        key: key.as_base64().to_owned(),
        key_id: key.key_id_hex(),
        fingerprint: key.fingerprint(),
    })
}

// ---------------------------------------------------------------- 命令

/// 经实例的 `publish.json` 查出对应 `pack_id` 的发布者状态；没为这个实例生成过密钥、也没发布过时返回 `None`。
#[tauri::command]
pub async fn get_publisher_for_instance(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Option<PublisherDto>, CommandError> {
    get_publisher_for_instance_with(&facade, &id).await
}

pub(crate) async fn get_publisher_for_instance_with(
    facade: &Facade,
    id: &str,
) -> Result<Option<PublisherDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let state = petalfall.get_publisher_for_instance(id).await?;
    state.map(publisher_to_dto).transpose()
}

/// 为实例生成主钥与备用钥（标识取 `options.pack_id`）：先写出、读回核验备份文件，通过后再落本机主钥与状态，
/// 并把这次的发布选项写进实例的 `publish.json`，之后再打开发布弹窗能认出这把密钥。写实例目录，占 `Modifying`。
#[tauri::command]
pub async fn create_publisher_key(
    id: String,
    options: PublishOptionsArg,
    passphrase: String,
    backup_destination: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<PublisherDto, CommandError> {
    create_publisher_key_with(
        &facade,
        &locks,
        &id,
        options,
        &passphrase,
        &backup_destination,
    )
    .await
}

pub(crate) async fn create_publisher_key_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    options: PublishOptionsArg,
    passphrase: &str,
    backup_destination: &str,
) -> Result<PublisherDto, CommandError> {
    if passphrase.is_empty() {
        return Err(CommandError::invalid_argument("口令不能为空"));
    }
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let state = petalfall
        .create_publisher_key_for_instance(
            id,
            &options_from_arg(options),
            passphrase,
            Path::new(backup_destination.trim()),
        )
        .await?;
    publisher_to_dto(state)
}

/// 为实例从 `.petalfall-keys` 备份文件恢复主钥，并核对当前托管清单的签名者、纪元与序号；成功后把这次的发布选项
/// 写进实例的 `publish.json`（标识换成备份里的），之后再打开发布弹窗能认出这把密钥。写实例目录，占 `Modifying`。
#[tauri::command]
pub async fn import_publisher_backup(
    id: String,
    options: PublishOptionsArg,
    path: String,
    passphrase: String,
    link: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<PublisherDto, CommandError> {
    import_publisher_backup_with(&facade, &locks, &id, options, &path, &passphrase, &link).await
}

pub(crate) async fn import_publisher_backup_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    options: PublishOptionsArg,
    path: &str,
    passphrase: &str,
    link: &str,
) -> Result<PublisherDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let state = petalfall
        .import_publisher_backup_for_instance(
            id,
            &options_from_arg(options),
            Path::new(path.trim()),
            passphrase,
            link.trim(),
        )
        .await?;
    publisher_to_dto(state)
}

/// 使用备份文件中的备用钥执行换钥（纪元加一、序号归零、生成新备用钥并写出新备份）。
#[tauri::command]
pub async fn rotate_publisher_key(
    pack_id: String,
    backup_path: String,
    passphrase: String,
    new_backup_destination: String,
    facade: State<'_, Facade>,
) -> Result<PublisherDto, CommandError> {
    rotate_publisher_key_with(
        &facade,
        &pack_id,
        &backup_path,
        &passphrase,
        &new_backup_destination,
    )
    .await
}

pub(crate) async fn rotate_publisher_key_with(
    facade: &Facade,
    pack_id: &str,
    backup_path: &str,
    passphrase: &str,
    new_backup_destination: &str,
) -> Result<PublisherDto, CommandError> {
    let petalfall = facade.snapshot().await;
    let state = petalfall
        .rotate_publisher_key(
            pack_id.trim(),
            Path::new(backup_path.trim()),
            passphrase,
            Path::new(new_backup_destination.trim()),
        )
        .await?;
    publisher_to_dto(state)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use petalfall_base::minisign::{sign_detached, verify_detached, EncryptedSecretKey};
    use petalfall_core::pack_signed::link::subscription_link;
    use petalfall_core::pack_signed::{KeyBackupFile, PUBLISHER_DIR};
    use petalfall_core::{Petalfall, PetalfallConfig};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::commands::error::code;

    fn test_facade(root: &Path) -> Facade {
        let data_dir = root.join("data");
        let game_dir = root.join("game");
        let config = PetalfallConfig {
            game_directory: Some(game_dir),
            ..PetalfallConfig::default()
        };
        let config_path = data_dir.join("config.json");
        Facade::new(Petalfall::open(config, data_dir, config_path).unwrap())
    }

    fn create_instance(root: &Path, id: &str) {
        std::fs::create_dir_all(root.join("game/versions").join(id)).unwrap();
    }

    fn sample_options(pack_id: &str) -> PublishOptionsArg {
        PublishOptionsArg {
            pack_id: pack_id.into(),
            name: "莲华生存".into(),
            summary: None,
            homepage: None,
            manifest_url: "https://pack.lotus.example.org/manifest.json".into(),
            files_base: None,
            include: vec!["mods".into()],
            policies: BTreeMap::new(),
            groups: Vec::new(),
            file_groups: BTreeMap::new(),
            servers: Vec::new(),
            version: None,
            notes: None,
            valid_days: None,
            retired: false,
            moved_to: None,
            memory_mb: None,
            java_major: None,
            self_host_all: false,
        }
    }

    #[tokio::test]
    async fn create_get_and_rotate_publisher_key_round_trip_and_hide_passphrase() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let backup_v1 = tmp.path().join("lotus.petalfall-keys");
        let backup_v2 = tmp.path().join("lotus-v2.petalfall-keys");
        let secret_pass = "ultra-secret-passphrase-999";
        let locks = InstanceLocks::default();
        create_instance(tmp.path(), "LotusPack");

        // 空口令直接被命令边界拒绝。
        let empty_err = create_publisher_key_with(
            &facade,
            &locks,
            "LotusPack",
            sample_options("lotus-survival"),
            "",
            backup_v1.to_str().unwrap(),
        )
        .await
        .unwrap_err();
        assert_eq!(empty_err.code, code::INVALID_ARGUMENT);

        // 建钥要写实例目录：实例被占住时报 instance_busy，备份与密钥都不生成。
        let busy = locks
            .in_dir(facade.snapshot().await.game_dir())
            .acquire("LotusPack", InstanceActivity::Deleting)
            .unwrap();
        let busy_err = create_publisher_key_with(
            &facade,
            &locks,
            "LotusPack",
            sample_options("lotus-survival"),
            secret_pass,
            backup_v1.to_str().unwrap(),
        )
        .await
        .unwrap_err();
        assert_eq!(busy_err.code, code::INSTANCE_BUSY);
        assert!(!backup_v1.exists());
        drop(busy);

        // 首次建钥。
        let created = create_publisher_key_with(
            &facade,
            &locks,
            "LotusPack",
            sample_options("lotus-survival"),
            secret_pass,
            backup_v1.to_str().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(created.pack_id, "lotus-survival");
        assert_eq!(created.epoch, 1);
        assert_eq!(created.serial, 0);
        assert!(created.backup_exported);
        assert_eq!(created.backup_keys.len(), 1);
        assert_eq!(created.signer.key_id.len(), 16);
        assert_eq!(created.signer.fingerprint.len(), 19);

        // 建钥时已把发布选项写进实例 publish.json：还没发布，get_publisher_for_instance 就能查出同一份 DTO。
        let fetched = get_publisher_for_instance_with(&facade, "LotusPack")
            .await
            .unwrap();
        assert_eq!(fetched, Some(created.clone()));

        // 口令错换钥：错误码为 publisher_passphrase_wrong，且消息与 detail 都不含口令原文。
        let wrong_pass = "wrong-passphrase-never-in-error";
        let wrong_err = rotate_publisher_key_with(
            &facade,
            "lotus-survival",
            backup_v1.to_str().unwrap(),
            wrong_pass,
            backup_v2.to_str().unwrap(),
        )
        .await
        .unwrap_err();
        assert_eq!(wrong_err.code, code::PUBLISHER_PASSPHRASE_WRONG);
        assert!(!wrong_err.message.contains(wrong_pass));
        assert!(wrong_err.detail.is_none());

        // 正确口令换钥：纪元升至 2、序号归零、主钥变为原备用钥且旧主钥不再出现。
        let rotated = rotate_publisher_key_with(
            &facade,
            "lotus-survival",
            backup_v1.to_str().unwrap(),
            secret_pass,
            backup_v2.to_str().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(rotated.epoch, 2);
        assert_eq!(rotated.serial, 0);
        assert_eq!(rotated.signer, created.backup_keys[0]);
        assert_ne!(rotated.signer, created.signer);
        assert_ne!(rotated.backup_keys[0], created.signer);

        // 本机 signer.key 能直接产出可经新公钥 verify_detached 验证的签名。
        let secret_text = std::fs::read_to_string(
            tmp.path()
                .join("data")
                .join(PUBLISHER_DIR)
                .join("lotus-survival")
                .join("signer.key"),
        )
        .unwrap();
        let sig = sign_detached(
            &EncryptedSecretKey(secret_text),
            secret_pass,
            b"epoch-2-manifest",
            "format:petalfall-sync\tpack:lotus-survival\tepoch:2\tserial:1",
        )
        .unwrap();
        let new_pub = SignerKey::from_base64(&rotated.signer.key).unwrap();
        verify_detached(b"epoch-2-manifest", &sig, &new_pub).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_publisher_backup_command_restores_and_maps_error_codes() {
        let server = MockServer::start().await;
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let source = test_facade(source_dir.path());
        let target = test_facade(target_dir.path());

        let pass = "backup-cmd-pass";
        let backup_path = source_dir.path().join("lotus.petalfall-keys");
        create_instance(source_dir.path(), "LotusPack");
        let created = create_publisher_key_with(
            &source,
            &InstanceLocks::default(),
            "LotusPack",
            sample_options("lotus-survival"),
            pass,
            backup_path.to_str().unwrap(),
        )
        .await
        .unwrap();
        let backup: KeyBackupFile =
            serde_json::from_slice(&std::fs::read(&backup_path).unwrap()).unwrap();
        let signer_pub = SignerKey::from_base64(&created.signer.key).unwrap();

        let manifest_raw = format!(
            r#"{{
  "format": "petalfall-sync",
  "requires": ["sync@1"],
  "pack": {{
    "id": "lotus-survival",
    "name": "Lotus Survival"
  }},
  "release": {{
    "epoch": 2,
    "serial": 9
  }},
  "game": {{
    "minecraft": "1.21.1"
  }},
  "backup_keys": ["{}"],
  "files": []
}}"#,
            created.backup_keys[0].key
        );
        let sig = sign_detached(
            &EncryptedSecretKey(backup.signer),
            pass,
            manifest_raw.as_bytes(),
            "format:petalfall-sync\tpack:lotus-survival\tepoch:2\tserial:9",
        )
        .unwrap();

        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(manifest_raw))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let manifest_url = format!("{}/manifest.json", server.uri());
        let link = subscription_link(
            &petalfall_core::pack_signed::link::parse_subscription_link(&format!(
                "{manifest_url}#petalfall-key={}",
                signer_pub.as_base64()
            ))
            .unwrap()
            .manifest_url,
            &signer_pub,
        );

        let locks = InstanceLocks::default();
        create_instance(target_dir.path(), "LotusPack");

        let bad_pass = "bad-secret-xyz";
        let wrong_pass_err = import_publisher_backup_with(
            &target,
            &locks,
            "LotusPack",
            sample_options("lotus-draft"),
            backup_path.to_str().unwrap(),
            bad_pass,
            &link,
        )
        .await
        .unwrap_err();
        assert_eq!(wrong_pass_err.code, code::PUBLISHER_PASSPHRASE_WRONG);
        assert!(!wrong_pass_err.message.contains(bad_pass));
        assert!(wrong_pass_err.detail.is_none());

        // 恢复要写实例目录：实例被占住时报 instance_busy，不恢复。
        let busy = locks
            .in_dir(target.snapshot().await.game_dir())
            .acquire("LotusPack", InstanceActivity::Deleting)
            .unwrap();
        let busy_err = import_publisher_backup_with(
            &target,
            &locks,
            "LotusPack",
            sample_options("lotus-draft"),
            backup_path.to_str().unwrap(),
            pass,
            &link,
        )
        .await
        .unwrap_err();
        assert_eq!(busy_err.code, code::INSTANCE_BUSY);
        drop(busy);
        assert_eq!(
            get_publisher_for_instance_with(&target, "LotusPack")
                .await
                .unwrap(),
            None
        );

        let restored = import_publisher_backup_with(
            &target,
            &locks,
            "LotusPack",
            sample_options("lotus-draft"),
            backup_path.to_str().unwrap(),
            pass,
            &link,
        )
        .await
        .unwrap();
        assert_eq!(restored.pack_id, "lotus-survival");
        assert_eq!(restored.signer, created.signer);
        assert_eq!(restored.backup_keys, created.backup_keys);
        assert_eq!(restored.epoch, 2);
        assert_eq!(restored.serial, 9);
        assert_eq!(
            restored.manifest_url.as_deref(),
            Some(manifest_url.as_str())
        );
        assert!(restored.backup_exported);

        // 恢复时已把发布选项写进实例 publish.json，标识换成备份里的 lotus-survival：还没发布，按实例就能查出同一份 DTO。
        let fetched = get_publisher_for_instance_with(&target, "LotusPack")
            .await
            .unwrap();
        assert_eq!(fetched, Some(restored));
    }
}
