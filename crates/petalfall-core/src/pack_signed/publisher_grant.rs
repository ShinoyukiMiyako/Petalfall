//! 免密发版授权：服主输一次私钥口令，之后在这台电脑的同一个 Windows 用户下用命令行发版不再要口令。
//!
//! 存的是用口令解开后的主私钥，整份交给 DPAPI(CurrentUser) 加密，写在数据目录 `publish-grants/<pack_id>.bin`。
//! 不存口令：备份文件里的备用钥用的是同一个口令，存了它，拿到授权的程序就能换钥。只存主私钥时，授权被滥用
//! 最多签出新的发布，服主仍能用备用钥换钥收回。
//!
//! 不放进 `sync-publisher/`：那里卸载时保留，而授权重做一次只是再输一遍口令，卸载时该跟着数据一起删。

use std::path::{Path, PathBuf};

use petalfall_base::minisign::{UnlockedSecretKey, unlock_secret_key};
use petalfall_modpack::sync_manifest::validate_pack_id;

use super::SignedSyncError;
use super::publish::{local_signer_key, map_local_signing_error, read_local_signer};
use super::publisher_store::{lock_publisher, read_publisher};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 免密发版授权所在的目录名（位于数据目录下）。
pub const PUBLISH_GRANT_DIR: &str = "publish-grants";

/// 读出来的一份免密发版授权，交给 [`Petalfall::publish_pack_with_grant`]。
#[derive(Debug)]
pub struct PublishGrant(pub(super) UnlockedSecretKey);

impl Petalfall {
    /// 用口令解开本机主私钥，存成免密发版授权；已有授权时覆盖。
    pub async fn grant_publish(&self, pack_id: &str, passphrase: &str) -> Result<()> {
        let _pub_lock = lock_publisher(self.data_dir(), pack_id).await?;
        let (_, secret) = read_local_signer(self.data_dir(), pack_id).await?;
        let path = grant_path(self.data_dir(), pack_id);
        let passphrase = passphrase.to_owned();
        tokio::task::spawn_blocking(move || {
            let key = unlock_secret_key(&secret, &passphrase).map_err(map_local_signing_error)?;
            vault::save(&path, &key.to_bytes())
        })
        .await?
    }

    /// 读免密发版授权。没授权过、授权的不是现在这把主钥，或授权是别的电脑、别的 Windows 用户存的（便携版连数据
    /// 一起拷走时会这样），都返回 `None`：重新授权一次即可。
    pub async fn publish_grant(&self, pack_id: &str) -> Result<Option<PublishGrant>> {
        let Some(state) = read_publisher(self.data_dir(), pack_id).await? else {
            return Ok(None);
        };
        let path = grant_path(self.data_dir(), pack_id);
        let bytes = match tokio::task::spawn_blocking(move || vault::load(&path)).await? {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(CoreError::Auth(err)) if err.is_unreadable_credentials() => {
                tracing::warn!(pack_id, error = %err, "免密发版授权在这台电脑上解不开，按没有授权处理");
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        let key = UnlockedSecretKey::from_bytes(&bytes).map_err(map_local_signing_error)?;
        let granted = key.public_key().map_err(map_local_signing_error)?;
        Ok((granted == local_signer_key(&state)?).then_some(PublishGrant(key)))
    }

    /// 撤销免密发版授权，返回原来有没有。
    pub async fn revoke_publish_grant(&self, pack_id: &str) -> Result<bool> {
        validate_pack_id(pack_id).map_err(SignedSyncError::from)?;
        remove_publish_grant(self.data_dir(), pack_id).await
    }
}

fn grant_path(data_dir: &Path, pack_id: &str) -> PathBuf {
    data_dir
        .join(PUBLISH_GRANT_DIR)
        .join(format!("{pack_id}.bin"))
}

/// 删掉授权文件，返回原来有没有。
pub(super) async fn remove_publish_grant(data_dir: &Path, pack_id: &str) -> Result<bool> {
    let path = grant_path(data_dir, pack_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io { path, source }.into()),
    }
}

#[cfg(windows)]
mod vault {
    use std::path::Path;

    use petalfall_auth::{CredentialStore as _, DpapiCredentialStore};

    use crate::error::Result;

    pub(super) fn load(path: &Path) -> Result<Option<Vec<u8>>> {
        Ok(DpapiCredentialStore::at(path).load()?)
    }

    pub(super) fn save(path: &Path, plaintext: &[u8]) -> Result<()> {
        Ok(DpapiCredentialStore::at(path).save(plaintext)?)
    }
}

/// 其他平台没有 DPAPI：读如实回答没有授权，存报不支持，与账户凭据一致。
#[cfg(all(not(windows), not(test)))]
mod vault {
    use std::path::Path;

    use crate::error::{CoreError, Result};

    pub(super) fn load(_path: &Path) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    pub(super) fn save(_path: &Path, _plaintext: &[u8]) -> Result<()> {
        Err(CoreError::PlatformUnsupported)
    }
}

/// 其他平台上的测试按原样存取，授权的其余逻辑才测得到；DPAPI 本身由 `petalfall-auth` 的用例覆盖。
#[cfg(all(not(windows), test))]
mod vault {
    use std::path::Path;

    use crate::error::Result;

    pub(super) fn load(path: &Path) -> Result<Option<Vec<u8>>> {
        Ok(path.exists().then(|| std::fs::read(path).unwrap()))
    }

    pub(super) fn save(path: &Path, plaintext: &[u8]) -> Result<()> {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, plaintext).unwrap();
        Ok(())
    }
}
