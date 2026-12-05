//! 服主发布侧状态、实例上次发布选项与钥匙备份文件（`.petalfall-keys`）的落盘与解析。
//!
//! 磁盘布局：
//! - 数据目录 `sync-publisher/<pack_id>/state.json`：发布状态（纪元、序号、已托管文件表、备份导出时刻）。
//! - 数据目录 `sync-publisher/<pack_id>/signer.key`：口令加密的主签名私钥（minisign 原生格式）。
//! - 实例元数据目录 `versions/<id>/.petalfall/publish.json`：该实例最近一次保存的发布配置项（为实例生成发布密钥
//!   或发布成功时写入）。
//! - 备份文件 `*.petalfall-keys`：UTF-8 JSON，保存同一口令加密的主钥与备用钥。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::DateTime;
use petalfall_base::PathLocks;
use petalfall_base::minisign::EncryptedSecretKey;
use petalfall_instance::PETALFALL_META_DIR;
use petalfall_modpack::sync_manifest::{SyncPolicy, validate_pack_id};
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

use crate::error::{CoreError, Result};
use crate::pack_signed::{INSTANCE_PUBLISH_FILE, PUBLISHER_DIR, SignedSyncError};

/// 按 `(data_dir, pack_id)` 分桶的进程内发布者锁，串行化同一整合包的发布、建钥、导入与换钥。
static PUBLISHER_LOCKS: PathLocks = PathLocks::new();

/// 发布状态文件的格式版本号。
pub(crate) const PUBLISHER_STATE_SCHEMA: u32 = 1;
/// 实例发布选项文件的格式版本号。
pub(crate) const INSTANCE_PUBLISH_SCHEMA: u32 = 1;
/// 发布状态文件名（位于 `sync-publisher/<pack_id>/` 下）。
pub(crate) const PUBLISHER_STATE_FILE: &str = "state.json";
/// 本机加密主私钥文件名（位于 `sync-publisher/<pack_id>/` 下）。
pub(crate) const SIGNER_SECRET_FILE: &str = "signer.key";
/// 备份文件的 `format` 固定值。
pub const KEY_BACKUP_FORMAT: &str = "petalfall-sync-keys";
/// 当前支持的备份文件版本号。
pub const KEY_BACKUP_VERSION: u32 = 1;

/// 备份文件读入内存时的安全上限（64 KiB），防止误选大文件占满内存。
const MAX_KEY_BACKUP_BYTES: usize = 64 * 1024;

/// 服主在数据目录 `sync-publisher/<pack_id>/state.json` 中保存的发布状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublisherState {
    pub schema: u32,
    pub pack_id: String,
    pub signer: String,
    pub backup_keys: Vec<String>,
    pub epoch: u64,
    /// 上一次发布的序号；首次发布前为 0。
    pub serial: u64,
    pub manifest_url: Option<String>,
    pub files_base: Option<String>,
    /// 已托管过的 sha256，只输出新增的。
    pub published_files: BTreeSet<String>,
    pub backup_exported_at: u64,
}

/// 发布选项中的可选组定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishGroup {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    #[serde(default)]
    pub default: bool,
}

/// 发布选项中的固定服务器条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishServer {
    pub name: String,
    pub address: String,
}

/// 发布弹窗配置与实例持久化的发布选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishOptions {
    pub pack_id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<String>,
    pub manifest_url: String,
    pub files_base: Option<String>,
    /// `SYNC_ROOT_DIRS` 与 `SYNC_ROOT_FILES` 的子集。
    pub include: Vec<String>,
    /// 键是 `include` 里的项。
    pub policies: BTreeMap<String, SyncPolicy>,
    pub groups: Vec<PublishGroup>,
    /// 相对路径到可选组 id 的映射。
    pub file_groups: BTreeMap<String, String>,
    pub servers: Vec<PublishServer>,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub valid_days: Option<u32>,
    pub retired: bool,
    pub moved_to: Option<String>,
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
    /// 为真时不向 Modrinth 与 CurseForge 认文件，所有文件都按内容哈希输出，由服主自己托管。
    #[serde(default)]
    pub self_host_all: bool,
}

/// 实例 `.petalfall/publish.json` 的落盘结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstancePublish {
    pub schema: u32,
    pub options: PublishOptions,
}

/// `.petalfall-keys` 备份文件的公开 JSON 结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBackupFile {
    pub format: String,
    pub version: u32,
    pub pack_id: String,
    pub created_at: String,
    pub signer: String,
    pub backup: String,
}

/// 某 `pack_id` 在数据目录下的发布状态目录。
pub(crate) fn publisher_dir(data_dir: &Path, pack_id: &str) -> PathBuf {
    data_dir.join(PUBLISHER_DIR).join(pack_id)
}

/// 获取 `(data_dir, pack_id)` 对应的进程内异步互斥锁，避免并发读写覆盖 `state.json` 与 `signer.key`。
pub(crate) async fn lock_publisher(data_dir: &Path, pack_id: &str) -> Result<OwnedMutexGuard<()>> {
    validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
    let dir = publisher_dir(data_dir, pack_id);
    Ok(PUBLISHER_LOCKS.slot(&dir).lock_owned().await)
}

/// 读取 `pack_id` 对应的发布状态；不存在返回 `Ok(None)`。
pub(crate) async fn read_publisher(
    data_dir: &Path,
    pack_id: &str,
) -> Result<Option<PublisherState>> {
    validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
    let path = publisher_dir(data_dir, pack_id).join(PUBLISHER_STATE_FILE);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| CoreError::JsonFileInvalid { path, source })
}

/// 原子写入发布状态。
pub(crate) async fn write_publisher(data_dir: &Path, state: &PublisherState) -> Result<()> {
    validate_pack_id(&state.pack_id).map_err(SignedSyncError::from)?;
    let path = publisher_dir(data_dir, &state.pack_id).join(PUBLISHER_STATE_FILE);
    let bytes = serde_json::to_vec_pretty(state).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(&path, &bytes).await?;
    Ok(())
}

/// 读取本机保存的口令加密主签名私钥。
pub(crate) async fn read_signer_secret(
    data_dir: &Path,
    pack_id: &str,
) -> Result<EncryptedSecretKey> {
    validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
    let path = publisher_dir(data_dir, pack_id).join(SIGNER_SECRET_FILE);
    let text = tokio::fs::read_to_string(&path)
        .await
        .map_err(|source| petalfall_base::Error::Io { path, source })?;
    Ok(EncryptedSecretKey(text))
}

/// 原子写入本机保存的口令加密主签名私钥。
pub(crate) async fn write_signer_secret(
    data_dir: &Path,
    pack_id: &str,
    secret: &EncryptedSecretKey,
) -> Result<()> {
    validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
    let path = publisher_dir(data_dir, pack_id).join(SIGNER_SECRET_FILE);
    petalfall_base::fs::atomic_write(&path, secret.0.as_bytes()).await?;
    Ok(())
}

/// 读取实例的发布选项；不存在返回 `Ok(None)`。
pub(crate) async fn read_instance_publish(version_dir: &Path) -> Result<Option<InstancePublish>> {
    let path = version_dir
        .join(PETALFALL_META_DIR)
        .join(INSTANCE_PUBLISH_FILE);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| CoreError::JsonFileInvalid { path, source })
}

/// 原子写入实例的发布选项。
pub(crate) async fn write_instance_publish(
    version_dir: &Path,
    publish: &InstancePublish,
) -> Result<()> {
    let path = version_dir
        .join(PETALFALL_META_DIR)
        .join(INSTANCE_PUBLISH_FILE);
    let bytes = serde_json::to_vec_pretty(publish).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(&path, &bytes).await?;
    Ok(())
}

/// 解析并校验 `.petalfall-keys` 备份文件。版本号不认识时拒绝并提示更新落樱。
pub(crate) fn parse_key_backup(bytes: &[u8]) -> Result<KeyBackupFile> {
    if bytes.len() > MAX_KEY_BACKUP_BYTES {
        return Err(SignedSyncError::BackupInvalid(format!(
            "备份文件有 {} 字节，超过上限 {MAX_KEY_BACKUP_BYTES} 字节",
            bytes.len()
        ))
        .into());
    }
    let file: KeyBackupFile = serde_json::from_slice(bytes)
        .map_err(|err| SignedSyncError::BackupInvalid(format!("备份文件不是合法的 JSON：{err}")))?;
    if file.format != KEY_BACKUP_FORMAT {
        return Err(SignedSyncError::BackupInvalid(format!(
            "备份文件格式不受支持：{}",
            file.format
        ))
        .into());
    }
    if file.version != KEY_BACKUP_VERSION {
        return Err(SignedSyncError::BackupInvalid(format!(
            "不支持的备份文件版本 {}，请更新落樱后重试",
            file.version
        ))
        .into());
    }
    validate_pack_id(&file.pack_id).map_err(|err| {
        SignedSyncError::BackupInvalid(format!("备份文件中的整合包标识无效：{err}"))
    })?;
    DateTime::parse_from_rfc3339(&file.created_at).map_err(|err| {
        SignedSyncError::BackupInvalid(format!("备份文件的创建时间格式不对：{err}"))
    })?;
    if file.signer.trim().is_empty() || file.backup.trim().is_empty() {
        return Err(SignedSyncError::BackupInvalid("备份文件缺少加密私钥内容".into()).into());
    }
    Ok(file)
}

/// 将 `.petalfall-keys` 备份结构序列化为美化 JSON 字节。
pub(crate) fn key_backup_bytes(file: &KeyBackupFile) -> Vec<u8> {
    serde_json::to_vec_pretty(file).expect("KeyBackupFile 序列化不应失败")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_publisher_state() -> PublisherState {
        PublisherState {
            schema: PUBLISHER_STATE_SCHEMA,
            pack_id: "lotus-survival".into(),
            signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
            backup_keys: vec!["RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into()],
            epoch: 1,
            serial: 4,
            manifest_url: Some("https://pack.lotus.example.org/manifest.json".into()),
            files_base: Some("https://files.lotus.example.org/files/".into()),
            published_files: BTreeSet::from([
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            ]),
            backup_exported_at: 1_767_225_600,
        }
    }

    fn sample_instance_publish() -> InstancePublish {
        InstancePublish {
            schema: INSTANCE_PUBLISH_SCHEMA,
            options: PublishOptions {
                pack_id: "lotus-survival".into(),
                name: "莲华生存".into(),
                summary: Some("面向好友的轻量化生存包".into()),
                homepage: Some("https://pack.lotus.example.org".into()),
                manifest_url: "https://pack.lotus.example.org/manifest.json".into(),
                files_base: Some("https://files.lotus.example.org/files/".into()),
                include: vec!["mods".into(), "config".into(), "options.txt".into()],
                policies: BTreeMap::from([
                    ("config".into(), SyncPolicy::Soft),
                    ("mods".into(), SyncPolicy::Managed),
                    ("options.txt".into(), SyncPolicy::Seed),
                ]),
                groups: vec![PublishGroup {
                    id: "shaders".into(),
                    name: "推荐光影".into(),
                    summary: Some("默认不开启，按显卡性能自行勾选".into()),
                    default: false,
                }],
                file_groups: BTreeMap::from([(
                    "shaderpacks/complementary.zip".into(),
                    "shaders".into(),
                )]),
                servers: vec![PublishServer {
                    name: "莲华主服".into(),
                    address: "mc.lotus.example.org:25565".into(),
                }],
                version: Some("1.4.0".into()),
                notes: Some("更新性能优化模组".into()),
                valid_days: Some(90),
                retired: false,
                moved_to: None,
                memory_mb: Some(6144),
                java_major: Some(21),
                self_host_all: false,
            },
        }
    }

    fn sample_backup() -> KeyBackupFile {
        KeyBackupFile {
            format: KEY_BACKUP_FORMAT.into(),
            version: KEY_BACKUP_VERSION,
            pack_id: "lotus-survival".into(),
            created_at: "2026-12-02T08:00:00Z".into(),
            signer: "untrusted comment: petalfall-sync secret key\nAAAA".into(),
            backup: "untrusted comment: petalfall-sync secret key\nBBBB".into(),
        }
    }

    #[tokio::test]
    async fn publisher_state_and_secret_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            read_publisher(dir.path(), "lotus-survival").await.unwrap(),
            None
        );

        let state = sample_publisher_state();
        write_publisher(dir.path(), &state).await.unwrap();
        assert_eq!(
            read_publisher(dir.path(), "lotus-survival").await.unwrap(),
            Some(state)
        );

        let secret =
            EncryptedSecretKey("untrusted comment: petalfall-sync secret key\nDATA".into());
        write_signer_secret(dir.path(), "lotus-survival", &secret)
            .await
            .unwrap();
        let read_back = read_signer_secret(dir.path(), "lotus-survival")
            .await
            .unwrap();
        assert_eq!(read_back.0, secret.0);

        // 非法 pack_id 必须在拼路径前被拒。
        assert!(matches!(
            read_publisher(dir.path(), "../escape").await,
            Err(CoreError::SignedSync(SignedSyncError::Manifest(_)))
        ));
    }

    #[tokio::test]
    async fn instance_publish_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_instance_publish(dir.path()).await.unwrap(), None);

        let publish = sample_instance_publish();
        write_instance_publish(dir.path(), &publish).await.unwrap();
        assert_eq!(
            read_instance_publish(dir.path()).await.unwrap(),
            Some(publish)
        );
    }

    #[test]
    fn key_backup_round_trips_and_validates_fields() {
        let backup = sample_backup();
        let bytes = key_backup_bytes(&backup);
        assert_eq!(parse_key_backup(&bytes).unwrap(), backup);

        let mut wrong_format = backup.clone();
        wrong_format.format = "other".into();
        assert!(matches!(
            parse_key_backup(&key_backup_bytes(&wrong_format)),
            Err(CoreError::SignedSync(SignedSyncError::BackupInvalid(_)))
        ));

        let mut future_version = backup.clone();
        future_version.version = 2;
        let err = parse_key_backup(&key_backup_bytes(&future_version)).unwrap_err();
        assert!(matches!(
            err,
            CoreError::SignedSync(SignedSyncError::BackupInvalid(_))
        ));
        assert!(err.to_string().contains("请更新落樱"));

        let mut bad_pack_id = backup.clone();
        bad_pack_id.pack_id = "BAD_ID".into();
        assert!(matches!(
            parse_key_backup(&key_backup_bytes(&bad_pack_id)),
            Err(CoreError::SignedSync(SignedSyncError::BackupInvalid(_)))
        ));

        let mut bad_time = backup.clone();
        bad_time.created_at = "not-a-timestamp".into();
        assert!(matches!(
            parse_key_backup(&key_backup_bytes(&bad_time)),
            Err(CoreError::SignedSync(SignedSyncError::BackupInvalid(_)))
        ));

        let mut empty_secret = backup;
        empty_secret.backup = "   ".into();
        assert!(matches!(
            parse_key_backup(&key_backup_bytes(&empty_secret)),
            Err(CoreError::SignedSync(SignedSyncError::BackupInvalid(_)))
        ));
    }

    #[tokio::test]
    async fn lock_publisher_serializes_same_pack_and_allows_distinct_packs() {
        let dir = tempfile::tempdir().unwrap();
        let guard_a = lock_publisher(dir.path(), "lotus-pack").await.unwrap();
        // 不同 pack_id 不互相阻塞。
        let _guard_b = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            lock_publisher(dir.path(), "other-pack"),
        )
        .await
        .expect("不同 pack_id 不应等待")
        .unwrap();

        let data_dir = dir.path().to_path_buf();
        let acquired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&acquired);
        let waiter = tokio::spawn(async move {
            let _g = lock_publisher(&data_dir, "lotus-pack").await.unwrap();
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !acquired.load(std::sync::atomic::Ordering::SeqCst),
            "同 pack_id 锁未释放前等待方不应进入临界区"
        );
        drop(guard_a);
        waiter.await.unwrap();
        assert!(acquired.load(std::sync::atomic::Ordering::SeqCst));
    }
}
