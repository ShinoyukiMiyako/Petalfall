//! 自托管签名整合包（订阅端绑定、运行态缓存、订阅链接与服主发布存储）。
//!
//! 签名档实例不写入 `modpack.json`（不往 `PackFormat` 加枚举值，避免触动数据格式号），改以实例元数据
//! 目录下的 [`BINDING_FILE`]（`pack-sync-signed.json`）是否存在作为识别标记。
//!
//! 子模块均在此处一次性预声明，后续各功能块独占各自子模块实现。

pub(crate) mod classify;
pub(crate) mod fetch;
pub(crate) mod identity;
pub mod link;
pub mod publish;
pub(crate) mod publish_curseforge;
mod publish_notes;
pub mod publisher_grant;
pub mod publisher_keys;
pub(crate) mod publisher_store;
pub(crate) mod source;
pub mod subscribe;

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use petalfall_base::PathLocks;
use petalfall_base::minisign::SignerKey;
use petalfall_instance::PETALFALL_META_DIR;
use petalfall_modpack::sync_manifest::{SignedManifest, open_signed_manifest};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

use crate::error::{CoreError, Result};

pub use classify::FileSource;
pub use petalfall_modpack::sync_manifest::{ReleaseStamp, SyncManifestError, SyncPolicy};
pub use publisher_store::{
    InstancePublish, KEY_BACKUP_FORMAT, KEY_BACKUP_VERSION, KeyBackupFile, PublishGroup,
    PublishOptions, PublishServer, PublisherState,
};

/// 实例绑定文件名（位于 `versions/<id>/.petalfall/` 下）。
pub const BINDING_FILE: &str = "pack-sync-signed.json";
/// 签名档运行态目录名（位于 `versions/<id>/.petalfall/` 下，含 `seen.json`、`seen.json.minisig`、`incoming/`）。
pub const SIGNED_DIR: &str = "pack-sync-signed";
/// 服主发布状态根目录名（位于数据目录下：`<pack_id>/state.json`、`<pack_id>/signer.key`）。
pub const PUBLISHER_DIR: &str = "sync-publisher";
/// 实例上次发布选项文件名（位于 `versions/<id>/.petalfall/` 下）。
pub const INSTANCE_PUBLISH_FILE: &str = "publish.json";
/// 订阅绑定的格式版本号。
pub const BINDING_SCHEMA: u32 = 1;

/// 见过的最高版本清单文件名（位于 `SIGNED_DIR` 下）。
pub(crate) const SEEN_MANIFEST_FILE: &str = "seen.json";
/// 见过的最高版本签名文件名（位于 `SIGNED_DIR` 下）。
pub(crate) const SEEN_SIGNATURE_FILE: &str = "seen.json.minisig";

/// 签名档实例的例行更新模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedMode {
    Auto,
    Ask,
}

/// 订阅绑定。`signer`、`next_key`、`backup_keys` 存 minisign 公钥标准 base64 写法。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBinding {
    pub schema: u32,
    pub manifest_url: String,
    pub signer: String,
    pub epoch: u64,
    #[serde(default)]
    pub next_key: Option<String>,
    #[serde(default)]
    pub backup_keys: Vec<String>,
    pub mode: SignedMode,
    /// 玩家选中的可选组。
    #[serde(default)]
    pub groups: Vec<String>,
    /// 见过的组，用于判断新出现的组。
    #[serde(default)]
    pub known_groups: Vec<String>,
    pub confirmed_hosts: Vec<String>,
    pub allow_lan: bool,
    /// 回到上一版后暂停自动更新。
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub applied: Option<ReleaseStamp>,
    /// 取自已应用的那份清单。
    #[serde(default)]
    pub recommended_memory_mb: Option<u32>,
    #[serde(default)]
    pub java_major: Option<u32>,
    /// 订阅时刻（Unix 秒）。
    pub subscribed_at: u64,
    /// 最近一次检查时整合包服务器有回应的时刻（Unix 毫秒），只供整合包卡显示；订阅后还没检查过为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at_ms: Option<u64>,
}

/// 自托管签名整合包订阅与发布过程中的错误。
#[derive(Debug, thiserror::Error)]
pub enum SignedSyncError {
    #[error("订阅链接无效：{0}")]
    LinkInvalid(String),
    #[error("无法获取清单 {url}：{reason}")]
    Unreachable { url: String, reason: String },
    #[error(transparent)]
    Manifest(#[from] SyncManifestError),
    /// 服主要发布的内容写不进清单。
    #[error("整合包清单不合规：{0}")]
    Publish(publish::PublishRefusal),
    #[error("{}", unknown_signer_message(key_id.as_deref()))]
    UnknownSigner { key_id: Option<String> },
    #[error("该整合包的签名密钥已被吊销")]
    SignerRevoked,
    #[error("订阅预览已过期，请重新确认")]
    PreviewStale,
    #[error("主机不被允许：{0}")]
    HostRefused(String),
    #[error("私钥口令不正确")]
    PassphraseWrong,
    #[error("尚未导出发布密钥备份文件，无法发布")]
    BackupRequired,
    #[error("发布密钥备份文件无效：{0}")]
    BackupInvalid(String),
    #[error("备份文件路径不能为空")]
    BackupPathMissing,
    #[error("本机已存在整合包标识为 {0} 的发布密钥")]
    PublisherExists(String),
    #[error("发布纪元已达上限，无法继续更换发布密钥")]
    EpochExhausted,
    #[error("系统时间超出可表示范围")]
    ClockOutOfRange,
    /// 密钥运算本身出错：生成时的随机数与 scrypt、签名，或解开私钥时口令与格式之外的失败。与所选文件无关。
    #[error("发布密钥运算失败：{0}")]
    KeyOperationFailed(String),
    /// 本机 `sync-publisher/<pack_id>/signer.key` 读出来不是合法的加密私钥。
    #[error("本机保存的发布私钥已损坏：{0}")]
    SignerCorrupt(String),
    #[error("发布目标文件夹不为空：{}", .0.display())]
    DestinationNotEmpty(PathBuf),
    #[error("备份文件中的主钥与当前清单签名者不匹配")]
    KeyMismatch,
    #[error("实例「{0}」未订阅自托管签名整合包")]
    NotSubscribed(String),
    #[error("签名整合包要求开启版本隔离")]
    IsolationOff,
    #[error(
        "此整合包有 {count} 个文件的作者不允许启动器直接下载，同步依赖「自动下载受限的 CurseForge 文件」。请在「设置 · 下载」中开启后重试。"
    )]
    RestrictedFilesDisabled { count: u64 },
    /// HTTPS 清单绝不降级为明文下载，所选内容里只给了 http 地址的文件一条地址都用不了。
    #[error(
        "整合包清单使用 HTTPS，但文件「{path}」只提供不加密的 http 下载地址。HTTPS 订阅不会以不加密的方式下载文件，请联系服主改用 HTTPS 地址。"
    )]
    HttpOnlyDownloads { path: String },
}

fn unknown_signer_message(key_id: Option<&str>) -> String {
    match key_id {
        Some(id) => format!("未知的签名者（密钥号 {id}）"),
        None => "未知的签名者".to_owned(),
    }
}

/// 按实例目录分桶的进程内锁，串行化同一签名整合包实例的绑定与 `seen` 读写。
static SIGNED_INSTANCE_LOCKS: PathLocks = PathLocks::new();

/// 获取指定实例目录的签名整合包互斥锁，用于串行化门禁、订阅态变更、更新结算与退订清理。
pub async fn lock_signed_instance(version_dir: &Path) -> OwnedMutexGuard<()> {
    SIGNED_INSTANCE_LOCKS.slot(version_dir).lock_owned().await
}

pub(crate) fn binding_path(version_dir: &Path) -> PathBuf {
    version_dir.join(PETALFALL_META_DIR).join(BINDING_FILE)
}

fn signed_dir(version_dir: &Path) -> PathBuf {
    version_dir.join(PETALFALL_META_DIR).join(SIGNED_DIR)
}

/// 读取实例的签名整合包绑定；不存在返回 `Ok(None)`，读不懂报错，不假装不存在。
pub async fn read_binding(version_dir: &Path) -> Result<Option<SignedBinding>> {
    let path = binding_path(version_dir);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| CoreError::JsonFileInvalid { path, source })
}

/// 原子写入实例的签名整合包绑定。
pub(crate) async fn write_binding(version_dir: &Path, binding: &SignedBinding) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(binding).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(binding_path(version_dir), &bytes).await?;
    Ok(())
}

/// 持实例锁原地更新签名整合包绑定；若磁盘上绑定已不存在（例如已并发退订）则不写回并返回 `Ok(None)`。
pub(crate) async fn update_binding_in_place<F>(
    version_dir: &Path,
    mutate: F,
) -> Result<Option<SignedBinding>>
where
    F: FnOnce(&mut SignedBinding) -> bool,
{
    let _guard = lock_signed_instance(version_dir).await;
    let Some(mut current) = read_binding(version_dir).await? else {
        return Ok(None);
    };
    if mutate(&mut current) {
        write_binding(version_dir, &current).await?;
    }
    Ok(Some(current))
}

/// 读取见过的最高版本清单：用 `signer` 重验，验不过或文件不完整时记一条 `warn` 并当作未见过
/// （本机篡改只能把已见记录降级为无，不能伪造更高版本）。
#[cfg(test)]
pub(crate) async fn read_seen(
    version_dir: &Path,
    signer: &SignerKey,
    manifest_url: &Url,
) -> Result<Option<SignedManifest>> {
    read_seen_with_fallback(version_dir, signer, manifest_url, &[]).await
}

/// 读取见过的最高版本清单，并在迁址切换 `manifest_url` 后允许以 `fallback_hosts`（即已确认的历史主机）
/// 作为该旧 `seen.json` 签发时的来源主机完成重验（签名与可信注释仍须通过当前 `signer` 完整校验）。
pub(crate) async fn read_seen_with_fallback(
    version_dir: &Path,
    signer: &SignerKey,
    manifest_url: &Url,
    fallback_hosts: &[String],
) -> Result<Option<SignedManifest>> {
    let dir = signed_dir(version_dir);
    let manifest_path = dir.join(SEEN_MANIFEST_FILE);
    let sig_path = dir.join(SEEN_SIGNATURE_FILE);

    let bytes = match tokio::fs::read(&manifest_path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: manifest_path,
                source,
            }
            .into());
        }
    };

    let sig_bytes = match tokio::fs::read(&sig_path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(
                path = %sig_path.display(),
                "已缓存的签名清单缺少对应签名文件，忽略并按未见过处理"
            );
            return Ok(None);
        }
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: sig_path,
                source,
            }
            .into());
        }
    };

    let signature_text = match String::from_utf8(sig_bytes) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(
                path = %sig_path.display(),
                error = %err,
                "已缓存的签名文件不是合法 UTF-8，忽略并按未见过处理"
            );
            return Ok(None);
        }
    };

    match open_signed_manifest(&bytes, &signature_text, signer, manifest_url) {
        Ok(signed) => Ok(Some(signed)),
        Err(SyncManifestError::Invalid(first_err)) => {
            // 迁址后 binding.manifest_url 已指向新址，旧 seen.json 可能仍以旧清单主机为 files_base，
            // 在确认签名有效的前提下仅尝试已确认主机列表，直到新址拉回更高序号覆盖 seen.json。
            for host in fallback_hosts {
                let Some(fallback_url) = synthetic_manifest_url(manifest_url.scheme(), host) else {
                    continue;
                };
                if let Ok(signed) =
                    open_signed_manifest(&bytes, &signature_text, signer, &fallback_url)
                {
                    return Ok(Some(signed));
                }
            }
            tracing::warn!(
                path = %manifest_path.display(),
                error = %first_err,
                "已缓存的签名清单验签或校验未通过，忽略并按未见过处理"
            );
            Ok(None)
        }
        Err(err) => {
            tracing::warn!(
                path = %manifest_path.display(),
                error = %err,
                "已缓存的签名清单验签或校验未通过，忽略并按未见过处理"
            );
            Ok(None)
        }
    }
}

fn synthetic_manifest_url(scheme: &str, host: &str) -> Option<Url> {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return None;
    }
    let formatted = match trimmed.parse::<IpAddr>() {
        Ok(IpAddr::V6(v6)) => format!("[{v6}]"),
        _ => trimmed.to_owned(),
    };
    Url::parse(&format!("{scheme}://{formatted}/manifest.json")).ok()
}

/// 原子写入见过的最高版本清单与对应签名。
pub(crate) async fn write_seen(version_dir: &Path, seen: &SignedManifest) -> Result<()> {
    let dir = signed_dir(version_dir);
    petalfall_base::fs::atomic_write(dir.join(SEEN_MANIFEST_FILE), &seen.bytes).await?;
    petalfall_base::fs::atomic_write(dir.join(SEEN_SIGNATURE_FILE), seen.signature.as_bytes())
        .await?;
    Ok(())
}

/// 删除实例的 `SIGNED_DIR` 目录与签名整合包绑定文件；不存在时幂等成功。
///
/// 必须先删缓存目录，最后一步再删 `pack-sync-signed.json` 作为提交点，
/// 防止中间步骤因句柄占用失败时先解除绑定（例如导致签名吊销拦截失效）。
pub(crate) async fn remove_signed_state(version_dir: &Path) -> Result<()> {
    let dir = signed_dir(version_dir);
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
    }

    let binding = binding_path(version_dir);
    match tokio::fs::remove_file(&binding).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: binding,
                source,
            }
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use petalfall_base::minisign::{generate_key, sign_detached};
    use petalfall_modpack::sync_manifest::{parse_sync_manifest, trusted_comment_for};

    use super::*;

    fn sample_binding() -> SignedBinding {
        SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.lotus.example.org/manifest.json".into(),
            signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
            epoch: 1,
            next_key: None,
            backup_keys: vec![],
            mode: SignedMode::Auto,
            groups: vec!["shaders".into()],
            known_groups: vec!["shaders".into()],
            confirmed_hosts: vec!["cdn.lotus.example.org".into()],
            allow_lan: false,
            paused: false,
            applied: Some(ReleaseStamp {
                epoch: 1,
                serial: 3,
            }),
            recommended_memory_mb: Some(6144),
            java_major: Some(21),
            subscribed_at: 1_767_225_600,
            checked_at_ms: None,
        }
    }

    fn signed_manifest_fixture() -> (Url, SignerKey, SignedManifest) {
        let url = Url::parse("https://pack.lotus.example.org/manifest.json").unwrap();
        let generated = generate_key("test-passphrase").unwrap();
        let raw = br#"{
  "format": "petalfall-sync",
  "requires": ["sync@1"],
  "pack": {
    "id": "lotus-survival",
    "name": "Lotus Survival"
  },
  "release": {
    "epoch": 1,
    "serial": 3
  },
  "game": {
    "minecraft": "1.21.1"
  },
  "files": []
}"#;
        let parsed = parse_sync_manifest(raw, &url).unwrap();
        let comment = trusted_comment_for(&parsed);
        let sig = sign_detached(&generated.secret, "test-passphrase", raw, &comment).unwrap();
        let signed = open_signed_manifest(raw, &sig, &generated.public, &url).unwrap();
        (url, generated.public, signed)
    }

    #[tokio::test]
    async fn binding_round_trips_and_rejects_corrupt_json() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_binding(dir.path()).await.unwrap(), None);

        let binding = sample_binding();
        write_binding(dir.path(), &binding).await.unwrap();
        assert_eq!(read_binding(dir.path()).await.unwrap(), Some(binding));

        std::fs::write(binding_path(dir.path()), b"{not valid json").unwrap();
        let err = read_binding(dir.path()).await.unwrap_err();
        assert!(matches!(err, CoreError::JsonFileInvalid { .. }));
    }

    #[tokio::test]
    async fn seen_round_trips_and_treats_tampered_data_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let (url, signer, signed) = signed_manifest_fixture();

        assert!(
            read_seen(dir.path(), &signer, &url)
                .await
                .unwrap()
                .is_none()
        );

        write_seen(dir.path(), &signed).await.unwrap();
        let loaded = read_seen(dir.path(), &signer, &url)
            .await
            .unwrap()
            .expect("未篡改的已见清单应通过重验");
        assert_eq!(loaded.bytes, signed.bytes);
        assert_eq!(loaded.signature, signed.signature);
        assert_eq!(loaded.signer, signer);
        assert_eq!(loaded.manifest.pack.id, "lotus-survival");

        // 篡改清单字节：验签不通过，按未见过处理。
        let manifest_path = signed_dir(dir.path()).join(SEEN_MANIFEST_FILE);
        let mut tampered = signed.bytes.clone();
        let last = tampered.len() - 1;
        tampered[last] = b' ';
        std::fs::write(&manifest_path, &tampered).unwrap();
        assert!(
            read_seen(dir.path(), &signer, &url)
                .await
                .unwrap()
                .is_none()
        );

        // 恢复清单但篡改签名：同样按未见过处理。
        write_seen(dir.path(), &signed).await.unwrap();
        let sig_path = signed_dir(dir.path()).join(SEEN_SIGNATURE_FILE);
        std::fs::write(&sig_path, b"not a minisign signature").unwrap();
        assert!(
            read_seen(dir.path(), &signer, &url)
                .await
                .unwrap()
                .is_none()
        );

        // 签名文件为非法 UTF-8：同样按未见过处理。
        std::fs::write(&sig_path, [0xff, 0xfe, 0xfd]).unwrap();
        assert!(
            read_seen(dir.path(), &signer, &url)
                .await
                .unwrap()
                .is_none()
        );

        // 删除签名文件只留清单：同样按未见过处理。
        std::fs::remove_file(&sig_path).unwrap();
        assert!(
            read_seen(dir.path(), &signer, &url)
                .await
                .unwrap()
                .is_none()
        );

        // 换一把公钥读：不认，按未见过处理。
        write_seen(dir.path(), &signed).await.unwrap();
        let other =
            SignerKey::from_base64("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
                .unwrap();
        assert!(read_seen(dir.path(), &other, &url).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn remove_signed_state_cleans_binding_and_dir_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let (_url, _signer, signed) = signed_manifest_fixture();
        write_binding(dir.path(), &sample_binding()).await.unwrap();
        write_seen(dir.path(), &signed).await.unwrap();

        assert!(binding_path(dir.path()).is_file());
        assert!(signed_dir(dir.path()).is_dir());

        remove_signed_state(dir.path()).await.unwrap();
        assert!(!binding_path(dir.path()).exists());
        assert!(!signed_dir(dir.path()).exists());

        // 再次删除保持幂等。
        remove_signed_state(dir.path()).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn remove_signed_state_keeps_binding_when_dir_removal_fails() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let (_url, _signer, signed) = signed_manifest_fixture();
        write_binding(dir.path(), &sample_binding()).await.unwrap();
        write_seen(dir.path(), &signed).await.unwrap();

        // Windows 上以 share_mode(0) 独占打开缓存文件，令删除 pack-sync-signed/ 确定性失败。
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(signed_dir(dir.path()).join(SEEN_MANIFEST_FILE))
            .unwrap();
        let err = remove_signed_state(dir.path()).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::Base(petalfall_base::Error::Io { .. })
        ));
        assert!(
            binding_path(dir.path()).is_file(),
            "删 pack-sync-signed/ 失败时不得先删掉 pack-sync-signed.json"
        );
    }
}
