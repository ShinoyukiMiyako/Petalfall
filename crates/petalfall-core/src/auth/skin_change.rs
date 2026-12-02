//! 换皮肤（一期：上传与恢复默认）：与续期排同一把闸，写请求只发一次，读回确认后写回账户记录的皮肤。

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use petalfall_auth::{Account, AuthError, SkinModel, SkinRef, UploadableTextures};

use crate::error::Result;
use crate::facade::Petalfall;

/// 服务器没给 Retry-After 时，429 之后这个账户多久不再发写请求。
pub const SKIN_COOLDOWN_DEFAULT: Duration = Duration::from_secs(120);

/// 换皮肤的请求。
#[derive(Clone)]
pub enum SkinChange {
    /// 上传一张 PNG：外壳从材质服务的草稿表或「上一张」里取出的字节，门面不读本机文件。
    Upload { png: Arc<Vec<u8>>, model: SkinModel },
    /// 恢复默认：正版删掉启用的皮肤，外置清除皮肤。
    Reset,
}

// 手写：图片字节动辄几 KB，打进日志既没用又刷屏，只写种类、体型与字节数。
impl fmt::Debug for SkinChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkinChange::Upload { png, model } => f
                .debug_struct("Upload")
                .field("model", model)
                .field("png_bytes", &png.len())
                .finish(),
            SkinChange::Reset => f.write_str("Reset"),
        }
    }
}

/// 换完的结局。
#[derive(Debug, Clone, PartialEq)]
pub struct SkinChangeOutcome {
    /// 写回之后的账户；等回音期间账户被删时为 None（服务器上已经生效，只是没处写回）。
    pub account: Option<Account>,
    /// 换之前档案里的皮肤（进闸并确保令牌之后库里的那份）；之前没有皮肤为 None。
    pub previous: Option<SkinRef>,
    /// 服务器接受了，但读回的档案还不是新皮肤（地址没变且像素不同，或读不回来）。
    pub stale: bool,
}

impl Petalfall {
    /// 这个账户能从落樱传哪几种材质：正版一期恒为 skin = true、cape = false，不联网；外置读一次会话档案，
    /// 角色不存在为两项都 false。离线账户、已失效账户报 SkinChangeRefused；账户不存在报 AccountNotFound。
    pub async fn skin_upload_options(&self, uuid: &str) -> Result<UploadableTextures> {
        let _ = uuid;
        Err(AuthError::Response {
            context: "查询可上传的材质",
            detail: "skin-upload 占位：查询可上传的材质尚未实现".into(),
        }
        .into())
    }

    /// 换皮肤。冷却期内直接报 RateLimited、不发请求；否则在独立任务里（同 renew_detached）排这个账户的续期闸、
    /// 读库、确保令牌、发写请求、读回、写回。
    pub async fn change_skin(&self, uuid: &str, change: SkinChange) -> Result<SkinChangeOutcome> {
        let _ = (uuid, change);
        Err(AuthError::Response {
            context: "更换皮肤",
            detail: "skin-upload 占位：更换皮肤流程尚未实现".into(),
        }
        .into())
    }
}
