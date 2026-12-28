//! 服主发布钥匙生命周期：生成主备钥匙并强制导出备份、导入备份恢复、用备用钥匙换钥与按实例查询。
//!
//! 安全约束：
//! - 首次建钥与换钥都必须先把 `.petalfall-keys` 备份文件写出、读回并用同一口令解开两把私钥核对公钥，
//!   确认备份可用后才写入本机 `sync-publisher/<pack_id>/`。备份写出或读回校验失败时不改动本机状态。
//! - 备用钥的私钥绝不落在本机 `sync-publisher/`，只存进服主自持的 `.petalfall-keys` 备份文件。
//! - 密钥生成与 scrypt 口令解密较重，统一放在 `tokio::task::spawn_blocking` 中执行。
//! - 口令绝不写入日志、错误 `detail` 或磁盘。

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat};
use petalfall_base::minisign::{
    EncryptedSecretKey, SignatureError, SignerKey, SigningError, generate_key, public_key_of,
};
use petalfall_base::net_guard::is_lan_ip;
use petalfall_modpack::sync_manifest::{SyncManifestError, open_signed_manifest, validate_pack_id};
use reqwest::Url;

use super::classify::host_policy_for;
use super::link::parse_subscription_link;
use super::publisher_grant::remove_publish_grant;
use super::publisher_store::{
    INSTANCE_PUBLISH_SCHEMA, InstancePublish, KEY_BACKUP_FORMAT, KEY_BACKUP_VERSION, KeyBackupFile,
    PUBLISHER_STATE_SCHEMA, PublishOptions, PublisherState, SIGNER_SECRET_FILE, key_backup_bytes,
    lock_publisher, parse_key_backup, publisher_dir, read_instance_publish, read_publisher,
    write_instance_publish, write_publisher, write_signer_secret,
};
use super::{PUBLISHER_DIR, SignedSyncError};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 清单纪元与序号在公开格式中的上界（`2^53 - 1`，确保前端 `number` 精确表示）。
const MAX_RELEASE_INT: u64 = 9_007_199_254_740_991;

impl Petalfall {
    /// 经实例的 `.petalfall/publish.json` 找到 `pack_id`，再读取本机对应的发布者状态。
    pub async fn get_publisher_for_instance(&self, id: &str) -> Result<Option<PublisherState>> {
        let Some(options) = self.saved_publish_options(id).await? else {
            return Ok(None);
        };
        read_publisher(self.data_dir(), &options.pack_id).await
    }

    /// 实例上次保存的发布选项；没生成过密钥、也没发布过时返回 `None`。
    pub async fn saved_publish_options(&self, id: &str) -> Result<Option<PublishOptions>> {
        let version_dir = self.existing_instance_dir(id).await?;
        Ok(read_instance_publish(&version_dir)
            .await?
            .map(|publish| publish.options))
    }

    /// 生成主钥与备用钥，先写出并读回核验 `.petalfall-keys` 备份文件，通过后再落本机 `signer.key` 与 `state.json`。
    ///
    /// 备份写出或读回核验失败时不留本机钥匙与状态。
    pub async fn create_publisher_key(
        &self,
        pack_id: &str,
        passphrase: &str,
        backup_destination: &Path,
    ) -> Result<PublisherState> {
        self.create_publisher_key_with_hook(pack_id, passphrase, backup_destination, |_| Ok(()))
            .await
    }

    /// 为实例生成发布密钥（同 [`Self::create_publisher_key`]，标识取 `options.pack_id`），成功后把这次的发布选项
    /// 写进实例的 `publish.json`。
    ///
    /// 发布预览与 [`Self::get_publisher_for_instance`] 都经 `publish.json` 认发布者：只在发布成功时才写的话，
    /// 生成密钥后没发布就关掉弹窗，再打开时认不出这把密钥，同一标识又不能重新生成。实例目录先核对，
    /// 实例不在时不生成密钥。
    pub async fn create_publisher_key_for_instance(
        &self,
        id: &str,
        options: &PublishOptions,
        passphrase: &str,
        backup_destination: &Path,
    ) -> Result<PublisherState> {
        let version_dir = self.existing_instance_dir(id).await?;
        let state = self
            .create_publisher_key(&options.pack_id, passphrase, backup_destination)
            .await?;
        write_instance_publish(
            &version_dir,
            &InstancePublish {
                schema: INSTANCE_PUBLISH_SCHEMA,
                options: options.clone(),
            },
        )
        .await?;
        Ok(state)
    }

    /// 从 `.petalfall-keys` 备份文件恢复主钥：按订阅链接拉回当前清单并核对必须由备份中的主钥签名，
    /// 之后按清单的纪元与序号建立本机 `state.json`，且只把主钥写入本机 `signer.key`。
    pub async fn import_publisher_backup(
        &self,
        path: &Path,
        passphrase: &str,
        link: &str,
    ) -> Result<PublisherState> {
        let parsed_link = parse_subscription_link(link)?;

        if path.as_os_str().is_empty() {
            return Err(SignedSyncError::BackupPathMissing.into());
        }
        let backup_bytes =
            tokio::fs::read(path)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: path.to_path_buf(),
                    source,
                })?;
        let backup = parse_key_backup(&backup_bytes)?;

        let signer_secret = EncryptedSecretKey(backup.signer.clone());
        let backup_secret = EncryptedSecretKey(backup.backup.clone());
        let (signer_pub, backup_pub) =
            decrypt_key_pair(signer_secret.clone(), backup_secret, passphrase).await?;

        if signer_pub != parsed_link.signer {
            return Err(SignedSyncError::KeyMismatch.into());
        }

        let allow_lan = url_is_lan(&parsed_link.manifest_url).await;
        let policy = host_policy_for(&parsed_link.manifest_url, &[], allow_lan);
        let incoming = self.data_dir().join(PUBLISHER_DIR).join(".incoming");
        let fetched = self
            .fetch_signed_manifest_to(&incoming, &parsed_link.manifest_url, policy, None)
            .await?;

        let signed = match open_signed_manifest(
            &fetched.bytes,
            &fetched.signature,
            &signer_pub,
            &parsed_link.manifest_url,
        ) {
            Ok(signed) => signed,
            Err(SyncManifestError::Signature(
                SignatureError::KeyMismatch | SignatureError::Invalid,
            )) => return Err(SignedSyncError::KeyMismatch.into()),
            Err(err) => return Err(SignedSyncError::Manifest(err).into()),
        };

        if signed.manifest.pack.id != backup.pack_id {
            return Err(SignedSyncError::KeyMismatch.into());
        }

        let backup_keys = if signed.manifest.backup_keys.is_empty() {
            vec![backup_pub.as_base64().to_owned()]
        } else {
            signed
                .manifest
                .backup_keys
                .iter()
                .map(|key| key.as_base64().to_owned())
                .collect()
        };
        let published_files: BTreeSet<String> = signed
            .manifest
            .files
            .iter()
            .filter(|file| file.downloads.is_empty())
            .map(|file| file.sha256.clone())
            .collect();

        let now_secs = current_unix_secs()?;
        let state = PublisherState {
            schema: PUBLISHER_STATE_SCHEMA,
            pack_id: backup.pack_id,
            signer: signer_pub.as_base64().to_owned(),
            backup_keys,
            epoch: signed.manifest.release.stamp.epoch,
            serial: signed.manifest.release.stamp.serial,
            manifest_url: Some(parsed_link.manifest_url.as_str().to_owned()),
            files_base: signed
                .manifest
                .files_base
                .as_ref()
                .map(|url| url.as_str().to_owned()),
            published_files,
            backup_exported_at: now_secs,
        };

        let _pub_lock = lock_publisher(self.data_dir(), &state.pack_id).await?;
        commit_publisher_local(self.data_dir(), &state, &signer_secret, false).await?;
        Ok(state)
    }

    /// 为实例从备份文件恢复发布密钥（同 [`Self::import_publisher_backup`]），成功后把这次的发布选项写进实例的
    /// `publish.json`，标识换成备份里的 `pack_id`。
    ///
    /// 发布预览与 [`Self::get_publisher_for_instance`] 都经 `publish.json` 认发布者：恢复后没发布就关掉弹窗，
    /// 再打开时要认得出这把密钥。恢复前界面不知道备份的标识，所以以备份为准覆盖 `options.pack_id`。
    /// 实例目录先核对，实例不在时不恢复、不联网。
    pub async fn import_publisher_backup_for_instance(
        &self,
        id: &str,
        options: &PublishOptions,
        path: &Path,
        passphrase: &str,
        link: &str,
    ) -> Result<PublisherState> {
        let version_dir = self.existing_instance_dir(id).await?;
        let state = self.import_publisher_backup(path, passphrase, link).await?;
        write_instance_publish(
            &version_dir,
            &InstancePublish {
                schema: INSTANCE_PUBLISH_SCHEMA,
                options: PublishOptions {
                    pack_id: state.pack_id.clone(),
                    ..options.clone()
                },
            },
        )
        .await?;
        Ok(state)
    }

    /// 用备份文件中的备用钥执行换钥：确认备用钥已登记在当前 `state.backup_keys` 中，生成新的备用钥并先写出、
    /// 读回核验新的备份文件（新主钥为原备用钥、新备用钥为新生成钥匙），再更新本机 `signer.key` 与 `state.json`
    /// （纪元加一、序号归零、旧主钥不再保留）。
    pub async fn rotate_publisher_key(
        &self,
        pack_id: &str,
        backup_path: &Path,
        passphrase: &str,
        new_backup_destination: &Path,
    ) -> Result<PublisherState> {
        self.rotate_publisher_key_with_hook(
            pack_id,
            backup_path,
            passphrase,
            new_backup_destination,
            |_| Ok(()),
        )
        .await
    }

    async fn create_publisher_key_with_hook<F>(
        &self,
        pack_id: &str,
        passphrase: &str,
        backup_destination: &Path,
        after_backup_write: F,
    ) -> Result<PublisherState>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
        if passphrase.is_empty() {
            return Err(SignedSyncError::PassphraseWrong.into());
        }
        if backup_destination.as_os_str().is_empty() {
            return Err(SignedSyncError::BackupPathMissing.into());
        }

        let _pub_lock = lock_publisher(self.data_dir(), pack_id).await?;

        if publisher_exists(self.data_dir(), pack_id).await? {
            return Err(SignedSyncError::PublisherExists(pack_id.to_owned()).into());
        }

        let pass = passphrase.to_owned();
        let (signer, backup) = tokio::task::spawn_blocking(move || {
            let signer = generate_key(&pass)?;
            let backup = generate_key(&pass)?;
            Ok::<_, SigningError>((signer, backup))
        })
        .await?
        .map_err(map_signing_error)?;

        let now_secs = current_unix_secs()?;
        let backup_file = KeyBackupFile {
            format: KEY_BACKUP_FORMAT.to_owned(),
            version: KEY_BACKUP_VERSION,
            pack_id: pack_id.to_owned(),
            created_at: format_rfc3339_utc(now_secs)?,
            signer: signer.secret.0.clone(),
            backup: backup.secret.0.clone(),
        };

        write_and_verify_backup(
            backup_destination,
            &backup_file,
            passphrase,
            &signer.public,
            &backup.public,
            after_backup_write,
        )
        .await?;

        let state = PublisherState {
            schema: PUBLISHER_STATE_SCHEMA,
            pack_id: pack_id.to_owned(),
            signer: signer.public.as_base64().to_owned(),
            backup_keys: vec![backup.public.as_base64().to_owned()],
            epoch: 1,
            serial: 0,
            manifest_url: None,
            files_base: None,
            published_files: BTreeSet::new(),
            backup_exported_at: now_secs,
        };

        commit_publisher_local(self.data_dir(), &state, &signer.secret, true).await?;
        Ok(state)
    }

    async fn rotate_publisher_key_with_hook<F>(
        &self,
        pack_id: &str,
        backup_path: &Path,
        passphrase: &str,
        new_backup_destination: &Path,
        after_backup_write: F,
    ) -> Result<PublisherState>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
        if passphrase.is_empty() {
            return Err(SignedSyncError::PassphraseWrong.into());
        }
        if backup_path.as_os_str().is_empty() || new_backup_destination.as_os_str().is_empty() {
            return Err(SignedSyncError::BackupPathMissing.into());
        }

        let _pub_lock = lock_publisher(self.data_dir(), pack_id).await?;

        let Some(mut state) = read_publisher(self.data_dir(), pack_id).await? else {
            return Err(SignedSyncError::BackupRequired.into());
        };

        let next_epoch = state
            .epoch
            .checked_add(1)
            .filter(|&epoch| epoch <= MAX_RELEASE_INT)
            .ok_or(SignedSyncError::EpochExhausted)?;

        let backup_bytes =
            tokio::fs::read(backup_path)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: backup_path.to_path_buf(),
                    source,
                })?;
        let old_backup = parse_key_backup(&backup_bytes)?;
        if old_backup.pack_id != pack_id {
            return Err(SignedSyncError::KeyMismatch.into());
        }

        let promoted_secret = EncryptedSecretKey(old_backup.backup);
        let registered_backups: Vec<SignerKey> = state
            .backup_keys
            .iter()
            .filter_map(|raw| SignerKey::from_base64(raw).ok())
            .collect();

        let promoted_pub = decrypt_single_key(promoted_secret.clone(), passphrase).await?;
        if !registered_backups.iter().any(|key| key == &promoted_pub) {
            return Err(SignedSyncError::KeyMismatch.into());
        }

        let pass = passphrase.to_owned();
        let new_backup = tokio::task::spawn_blocking(move || generate_key(&pass))
            .await?
            .map_err(map_signing_error)?;

        let now_secs = current_unix_secs()?;
        let new_backup_file = KeyBackupFile {
            format: KEY_BACKUP_FORMAT.to_owned(),
            version: KEY_BACKUP_VERSION,
            pack_id: pack_id.to_owned(),
            created_at: format_rfc3339_utc(now_secs)?,
            signer: promoted_secret.0.clone(),
            backup: new_backup.secret.0.clone(),
        };

        write_and_verify_backup(
            new_backup_destination,
            &new_backup_file,
            passphrase,
            &promoted_pub,
            &new_backup.public,
            after_backup_write,
        )
        .await?;

        state.signer = promoted_pub.as_base64().to_owned();
        state.backup_keys = vec![new_backup.public.as_base64().to_owned()];
        state.epoch = next_epoch;
        state.serial = 0;
        state.backup_exported_at = now_secs;

        commit_publisher_local(self.data_dir(), &state, &promoted_secret, false).await?;
        Ok(state)
    }
}

async fn publisher_exists(data_dir: &Path, pack_id: &str) -> Result<bool> {
    if read_publisher(data_dir, pack_id).await?.is_some() {
        return Ok(true);
    }
    let secret_path = publisher_dir(data_dir, pack_id).join(SIGNER_SECRET_FILE);
    tokio::fs::try_exists(&secret_path).await.map_err(|source| {
        petalfall_base::Error::Io {
            path: secret_path,
            source,
        }
        .into()
    })
}

async fn decrypt_single_key(secret: EncryptedSecretKey, passphrase: &str) -> Result<SignerKey> {
    let pass = passphrase.to_owned();
    tokio::task::spawn_blocking(move || public_key_of(&secret, &pass))
        .await?
        .map_err(map_signing_error)
}

async fn decrypt_key_pair(
    signer: EncryptedSecretKey,
    backup: EncryptedSecretKey,
    passphrase: &str,
) -> Result<(SignerKey, SignerKey)> {
    let pass = passphrase.to_owned();
    tokio::task::spawn_blocking(move || {
        let signer_pub = public_key_of(&signer, &pass)?;
        let backup_pub = public_key_of(&backup, &pass)?;
        Ok::<_, SigningError>((signer_pub, backup_pub))
    })
    .await?
    .map_err(map_signing_error)
}

async fn write_and_verify_backup<F>(
    destination: &Path,
    backup_file: &KeyBackupFile,
    passphrase: &str,
    expected_signer: &SignerKey,
    expected_backup: &SignerKey,
    after_backup_write: F,
) -> Result<()>
where
    F: FnOnce(&Path) -> Result<()>,
{
    let bytes = key_backup_bytes(backup_file);
    petalfall_base::fs::atomic_write(destination, &bytes).await?;

    after_backup_write(destination)?;

    let read_back =
        tokio::fs::read(destination)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: destination.to_path_buf(),
                source,
            })?;
    let parsed = parse_key_backup(&read_back)?;
    if parsed.pack_id != backup_file.pack_id {
        return Err(SignedSyncError::BackupInvalid("读回的备份文件整合包标识不一致".into()).into());
    }

    let (read_signer, read_backup) = decrypt_key_pair(
        EncryptedSecretKey(parsed.signer),
        EncryptedSecretKey(parsed.backup),
        passphrase,
    )
    .await?;

    if &read_signer != expected_signer || &read_backup != expected_backup {
        return Err(SignedSyncError::BackupInvalid("读回的备份文件公钥核对不一致".into()).into());
    }
    Ok(())
}

/// 写入本机 `signer.key` 与 `state.json`；写 `state.json` 失败时尽力回滚 `signer.key`。
///
/// 免密发版授权里存着换下来的那把主钥，先删掉：换钥往往正因为旧钥不可信，不能在本机另留一份。
async fn commit_publisher_local(
    data_dir: &Path,
    state: &PublisherState,
    signer_secret: &EncryptedSecretKey,
    remove_dir_on_rollback: bool,
) -> Result<()> {
    remove_publish_grant(data_dir, &state.pack_id).await?;
    let dir = publisher_dir(data_dir, &state.pack_id);
    let secret_path = dir.join(SIGNER_SECRET_FILE);
    let previous_secret = match tokio::fs::read(&secret_path).await {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: secret_path,
                source,
            }
            .into());
        }
    };

    write_signer_secret(data_dir, &state.pack_id, signer_secret).await?;
    if let Err(err) = write_publisher(data_dir, state).await {
        if let Some(prev) = previous_secret {
            let _ = petalfall_base::fs::atomic_write(&secret_path, &prev).await;
        } else {
            let _ = tokio::fs::remove_file(&secret_path).await;
            if remove_dir_on_rollback {
                let _ = tokio::fs::remove_dir(&dir).await;
            }
        }
        return Err(err);
    }
    Ok(())
}

/// 这里解开的私钥都来自备份文件，私钥文本不合法才算备份文件无效；运算失败与文件无关，归成单独的一类。
fn map_signing_error(err: SigningError) -> CoreError {
    match err {
        SigningError::WrongPassphrase => SignedSyncError::PassphraseWrong.into(),
        SigningError::Malformed(msg) => SignedSyncError::BackupInvalid(msg).into(),
        SigningError::Failed(msg) => SignedSyncError::KeyOperationFailed(msg).into(),
    }
}

fn current_unix_secs() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(CoreError::SystemClock)?
        .as_secs())
}

fn format_rfc3339_utc(unix_secs: u64) -> Result<String> {
    let secs = i64::try_from(unix_secs).map_err(|_| SignedSyncError::ClockOutOfRange)?;
    let dt = DateTime::from_timestamp(secs, 0).ok_or(SignedSyncError::ClockOutOfRange)?;
    Ok(dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

async fn url_is_lan(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return is_lan_ip(ip);
    }
    let port = url.port_or_known_default().unwrap_or(443);
    match tokio::net::lookup_host((host, port)).await {
        Ok(addrs) => addrs.into_iter().any(|addr| is_lan_ip(addr.ip())),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use petalfall_base::minisign::{sign_detached, verify_detached};
    use petalfall_modpack::sync_manifest::{parse_sync_manifest, trusted_comment_for};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::pack_signed::link::subscription_link;
    use crate::pack_signed::publisher_grant::PUBLISH_GRANT_DIR;
    use crate::pack_signed::publisher_store::{
        INSTANCE_PUBLISH_SCHEMA, InstancePublish, PublishOptions, read_signer_secret,
        write_instance_publish,
    };

    fn test_facade(root: &Path) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("game"),
        )
    }

    fn create_instance_dir(facade: &Petalfall, id: &str) -> std::path::PathBuf {
        let dir = facade.game_dir().join("versions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_options(pack_id: &str) -> PublishOptions {
        PublishOptions {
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
    async fn create_publisher_key_exports_verified_backup_and_round_trips_signature() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let backup_path = tmp.path().join("lotus-survival.petalfall-keys");
        let pass = "secret-passphrase-123";

        let state = facade
            .create_publisher_key("lotus-survival", pass, &backup_path)
            .await
            .unwrap();
        assert_eq!(state.schema, PUBLISHER_STATE_SCHEMA);
        assert_eq!(state.pack_id, "lotus-survival");
        assert_eq!(state.epoch, 1);
        assert_eq!(state.serial, 0);
        assert_eq!(state.backup_keys.len(), 1);
        assert_ne!(state.signer, state.backup_keys[0]);
        assert!(state.backup_exported_at > 0);
        assert!(backup_path.is_file());

        // 用本机保存的主私钥签名，再用 state.signer 公钥 verify_detached 往返通过。
        let secret = read_signer_secret(facade.data_dir(), "lotus-survival")
            .await
            .unwrap();
        let signer_pub = SignerKey::from_base64(&state.signer).unwrap();
        let payload = b"manifest payload bytes";
        let comment = "format:petalfall-sync\tpack:lotus-survival\tepoch:1\tserial:1";
        let sig = sign_detached(&secret, pass, payload, comment).unwrap();
        let verified = verify_detached(payload, &sig, &signer_pub).unwrap();
        assert_eq!(verified.signer, signer_pub);
        assert_eq!(verified.trusted_comment, comment);

        // 已有同名发布者再次创建应被拒，且归为发布者已存在而不是备份文件无效。
        let second_backup = tmp.path().join("second.petalfall-keys");
        let err = facade
            .create_publisher_key("lotus-survival", pass, &second_backup)
            .await
            .unwrap_err();
        assert!(matches!(
            &err,
            CoreError::SignedSync(SignedSyncError::PublisherExists(id)) if id == "lotus-survival"
        ));
        assert!(!second_backup.exists());

        let err = facade
            .create_publisher_key("lotus-other", pass, Path::new(""))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::BackupPathMissing)
        ));
    }

    #[tokio::test]
    async fn rotate_publisher_key_refuses_when_epoch_reaches_public_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let backup = tmp.path().join("v1.petalfall-keys");
        let mut state = facade
            .create_publisher_key("lotus-survival", "pass-123", &backup)
            .await
            .unwrap();
        state.epoch = MAX_RELEASE_INT;
        write_publisher(facade.data_dir(), &state).await.unwrap();

        let next = tmp.path().join("v2.petalfall-keys");
        let err = facade
            .rotate_publisher_key("lotus-survival", &backup, "pass-123", &next)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::EpochExhausted)
        ));
        assert!(!next.exists());
    }

    #[test]
    fn key_operation_failure_is_not_reported_as_invalid_backup() {
        assert!(matches!(
            map_signing_error(SigningError::Failed("随机数源不可用".into())),
            CoreError::SignedSync(SignedSyncError::KeyOperationFailed(msg)) if msg == "随机数源不可用"
        ));
        assert!(matches!(
            map_signing_error(SigningError::Malformed("缺少私钥数据行".into())),
            CoreError::SignedSync(SignedSyncError::BackupInvalid(_))
        ));
        assert!(matches!(
            map_signing_error(SigningError::WrongPassphrase),
            CoreError::SignedSync(SignedSyncError::PassphraseWrong)
        ));
    }

    #[test]
    fn rfc3339_formatting_reports_clock_out_of_range() {
        assert_eq!(format_rfc3339_utc(0).unwrap(), "1970-01-01T00:00:00Z");
        assert!(matches!(
            format_rfc3339_utc(u64::MAX),
            Err(CoreError::SignedSync(SignedSyncError::ClockOutOfRange))
        ));
    }

    #[tokio::test]
    async fn create_publisher_key_leaves_nothing_locally_when_backup_readback_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let backup_path = tmp.path().join("corrupt.petalfall-keys");

        // 模拟备份写盘后读回损坏：校验失败且本机 sync-publisher/<pack_id> 下不留任何钥匙或状态。
        let err = facade
            .create_publisher_key_with_hook("lotus-survival", "pass-123", &backup_path, |dest| {
                std::fs::write(dest, b"{corrupted").unwrap();
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::BackupInvalid(_))
        ));
        assert!(
            read_publisher(facade.data_dir(), "lotus-survival")
                .await
                .unwrap()
                .is_none()
        );
        assert!(!publisher_dir(facade.data_dir(), "lotus-survival").exists());

        // 目标路径本身是目录导致备份写不进去：同样不留本机钥匙。
        let dir_dest = tmp.path().join("existing-dir");
        std::fs::create_dir_all(&dir_dest).unwrap();
        assert!(
            facade
                .create_publisher_key("lotus-survival", "pass-123", &dir_dest)
                .await
                .is_err()
        );
        assert!(!publisher_dir(facade.data_dir(), "lotus-survival").exists());
    }

    #[tokio::test]
    async fn rotate_publisher_key_bumps_epoch_resets_serial_and_drops_old_signer() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let backup_v1 = tmp.path().join("v1.petalfall-keys");
        let backup_v2 = tmp.path().join("v2.petalfall-keys");
        let pass = "rotate-secret";

        let mut initial = facade
            .create_publisher_key("lotus-survival", pass, &backup_v1)
            .await
            .unwrap();
        initial.serial = 7;
        write_publisher(facade.data_dir(), &initial).await.unwrap();

        let old_signer = initial.signer.clone();
        let old_backup = initial.backup_keys[0].clone();

        // 口令错必须报 PassphraseWrong，且不泄露口令原文、不动原状态。
        let wrong_pass = "wrong-secret-never-leak";
        let err = facade
            .rotate_publisher_key("lotus-survival", &backup_v1, wrong_pass, &backup_v2)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::PassphraseWrong)
        ));
        assert!(!err.to_string().contains(wrong_pass));
        assert!(!backup_v2.exists());

        // 新备份读回校验失败时不改动既有状态与本机私钥。
        let failed_backup = tmp.path().join("v2-bad.petalfall-keys");
        let err = facade
            .rotate_publisher_key_with_hook(
                "lotus-survival",
                &backup_v1,
                pass,
                &failed_backup,
                |dest| {
                    std::fs::write(dest, b"broken").unwrap();
                    Ok(())
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::BackupInvalid(_))
        ));
        let unchanged = read_publisher(facade.data_dir(), "lotus-survival")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.epoch, 1);
        assert_eq!(unchanged.serial, 7);
        assert_eq!(unchanged.signer, old_signer);

        // 正常换钥：原备用钥晋升为主钥，纪元加一，序号归零，旧主钥不再出现在 state 或新备份中。
        let rotated = facade
            .rotate_publisher_key("lotus-survival", &backup_v1, pass, &backup_v2)
            .await
            .unwrap();
        assert_eq!(rotated.epoch, 2);
        assert_eq!(rotated.serial, 0);
        assert_eq!(rotated.signer, old_backup);
        assert_ne!(rotated.signer, old_signer);
        assert_eq!(rotated.backup_keys.len(), 1);
        assert_ne!(rotated.backup_keys[0], old_signer);
        assert_ne!(rotated.backup_keys[0], old_backup);

        // 本机新 signer.key 解开后就是原备用钥，且可正常签发新纪元内容。
        let rotated_secret = read_signer_secret(facade.data_dir(), "lotus-survival")
            .await
            .unwrap();
        let promoted_pub = public_key_of(&rotated_secret, pass).unwrap();
        assert_eq!(promoted_pub.as_base64(), old_backup);

        // 未登记在当前 backup_keys 中的旧备份再拿来换钥应报 KeyMismatch。
        let backup_v3 = tmp.path().join("v3.petalfall-keys");
        let err = facade
            .rotate_publisher_key("lotus-survival", &backup_v1, pass, &backup_v3)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::KeyMismatch)
        ));
        assert!(!backup_v3.exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn import_publisher_backup_restores_state_from_live_manifest_and_rejects_mismatch() {
        let server = MockServer::start().await;
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let source = test_facade(source_dir.path());
        let target = test_facade(target_dir.path());

        let pass = "import-passphrase";
        let backup_path = source_dir.path().join("lotus-survival.petalfall-keys");
        let created = source
            .create_publisher_key("lotus-survival", pass, &backup_path)
            .await
            .unwrap();
        let signer_secret = read_signer_secret(source.data_dir(), "lotus-survival")
            .await
            .unwrap();
        let signer_pub = SignerKey::from_base64(&created.signer).unwrap();

        let manifest_url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let files_base = format!("{}/files/", server.uri());
        let manifest_raw = format!(
            r#"{{
  "format": "petalfall-sync",
  "requires": ["sync@1"],
  "pack": {{
    "id": "lotus-survival",
    "name": "Lotus Survival"
  }},
  "release": {{
    "epoch": 3,
    "serial": 12
  }},
  "game": {{
    "minecraft": "1.21.1"
  }},
  "files_base": "{files_base}",
  "backup_keys": ["{}"],
  "files": [
    {{
      "path": "config/demo.toml",
      "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "size": 10
    }}
  ]
}}"#,
            created.backup_keys[0]
        );
        let parsed = parse_sync_manifest(manifest_raw.as_bytes(), &manifest_url).unwrap();
        let comment = trusted_comment_for(&parsed);
        let sig = sign_detached(&signer_secret, pass, manifest_raw.as_bytes(), &comment).unwrap();

        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(manifest_raw.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .mount(&server)
            .await;

        let link = subscription_link(&manifest_url, &signer_pub);

        // 口令错报 PassphraseWrong。
        let err = target
            .import_publisher_backup(&backup_path, "bad-pass", &link)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::PassphraseWrong)
        ));

        // 链接公钥与备份主钥不匹配报 KeyMismatch。
        let other_key = generate_key("other").unwrap();
        let wrong_link = subscription_link(&manifest_url, &other_key.public);
        let err = target
            .import_publisher_backup(&backup_path, pass, &wrong_link)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::KeyMismatch)
        ));

        // 为实例恢复时实例不在：不恢复、不留发布者状态。
        let err = target
            .import_publisher_backup_for_instance(
                "不存在的实例",
                &sample_options("lotus-draft"),
                &backup_path,
                pass,
                &link,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            &err,
            CoreError::VersionNotInstalled { id } if id == "不存在的实例"
        ));
        assert_eq!(
            read_publisher(target.data_dir(), "lotus-survival")
                .await
                .unwrap(),
            None
        );

        // 正常恢复：拿回清单纪元 3、序号 12，且本机仅存 signer.key 与 state.json（无 backup 私钥文件）。
        let version_dir = create_instance_dir(&target, "LotusPack");
        let draft = PublishOptions {
            name: "莲华生存草稿".into(),
            manifest_url: "https://draft.lotus.example.org/manifest.json".into(),
            ..sample_options("lotus-draft")
        };
        let restored = target
            .import_publisher_backup_for_instance("LotusPack", &draft, &backup_path, pass, &link)
            .await
            .unwrap();
        assert_eq!(restored.pack_id, "lotus-survival");
        assert_eq!(restored.signer, created.signer);
        assert_eq!(restored.backup_keys, created.backup_keys);
        assert_eq!(restored.epoch, 3);
        assert_eq!(restored.serial, 12);
        assert_eq!(
            restored.manifest_url.as_deref(),
            Some(manifest_url.as_str())
        );
        assert_eq!(restored.files_base.as_deref(), Some(files_base.as_str()));
        assert!(
            restored
                .published_files
                .contains("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(restored.backup_exported_at > 0);

        let local_entries: BTreeSet<String> =
            std::fs::read_dir(publisher_dir(target.data_dir(), "lotus-survival"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
        assert_eq!(
            local_entries,
            BTreeSet::from(["signer.key".to_owned(), "state.json".to_owned()])
        );

        // 实例记下这次的发布选项，标识换成备份里的；再打开发布弹窗时按实例认得出这把密钥。
        let saved = read_instance_publish(&version_dir).await.unwrap().unwrap();
        assert_eq!(saved.options.pack_id, "lotus-survival");
        assert_eq!(saved.options.name, draft.name);
        assert_eq!(saved.options.manifest_url, draft.manifest_url);
        assert_eq!(
            target
                .get_publisher_for_instance("LotusPack")
                .await
                .unwrap(),
            Some(restored)
        );
    }

    #[tokio::test]
    async fn get_publisher_for_instance_resolves_via_publish_json() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let version_dir = create_instance_dir(&facade, "LotusPack");

        assert_eq!(
            facade
                .get_publisher_for_instance("LotusPack")
                .await
                .unwrap(),
            None
        );

        let backup_path = tmp.path().join("lotus-survival.petalfall-keys");
        let state = facade
            .create_publisher_key("lotus-survival", "pass-123", &backup_path)
            .await
            .unwrap();

        let publish = InstancePublish {
            schema: INSTANCE_PUBLISH_SCHEMA,
            options: sample_options("lotus-survival"),
        };
        write_instance_publish(&version_dir, &publish)
            .await
            .unwrap();

        assert_eq!(
            facade
                .get_publisher_for_instance("LotusPack")
                .await
                .unwrap(),
            Some(state)
        );
    }

    /// 授权里存着旧主钥：换钥时一并删掉；从别处找回旧授权文件也不再认。
    #[tokio::test]
    async fn rotating_drops_the_publish_grant_and_an_old_one_is_not_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let facade = test_facade(tmp.path());
        let backup_v1 = tmp.path().join("v1.petalfall-keys");
        let backup_v2 = tmp.path().join("v2.petalfall-keys");
        facade
            .create_publisher_key("lotus-survival", "grant-pass", &backup_v1)
            .await
            .unwrap();
        facade
            .grant_publish("lotus-survival", "grant-pass")
            .await
            .unwrap();
        let grant_file = facade
            .data_dir()
            .join(PUBLISH_GRANT_DIR)
            .join("lotus-survival.bin");
        let old_grant = std::fs::read(&grant_file).unwrap();

        facade
            .rotate_publisher_key("lotus-survival", &backup_v1, "grant-pass", &backup_v2)
            .await
            .unwrap();
        assert!(!grant_file.exists());

        std::fs::write(&grant_file, old_grant).unwrap();
        assert!(
            facade
                .publish_grant("lotus-survival")
                .await
                .unwrap()
                .is_none()
        );
    }
}
