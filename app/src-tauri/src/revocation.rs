//! 维护者吊销列表的外壳拉取、验签与缓存状态。
//!
//! 列表正文为 UTF-8 JSON，签名文件在同名路径末尾加 `.sig`（两层 base64 包装的 minisign 签名）。
//! 验签沿用测试版与正式版共用的发布公钥，签名可信注释不带 `--app-version` 字段，与自更新清单签名相互隔离。

use std::sync::Arc;
use std::time::Duration;

use petalfall_core::release::order::Channel;
use petalfall_core::{RevocationList, RevocationParseError};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::commands::update_channels::channel_pubkey;
use crate::facade::Facade;

/// 维护者吊销列表的三处分发地址，按顺序依次请求，任一处取到并验签通过即止。
/// 签名文件在同名路径末尾加 `.sig`。发出后不再变更。
#[allow(dead_code)]
pub(crate) const REVOCATION_ENDPOINTS: [&str; 3] = [
    concat!(
        "https://",
        petalfall_base::app_slug!(),
        ".org/updates/revocations/revocations.json"
    ),
    concat!(
        "https://",
        petalfall_base::app_slug!(),
        "-dl-cn.oss-cn-hangzhou.aliyuncs.com/revocations/revocations.json"
    ),
    concat!(
        "https://github.com/ShinoyukiMiyako/",
        petalfall_base::app_name_en!(),
        "/releases/download/revocations/revocations.json"
    ),
];

/// 本地缓存超过这段时间才在后台或启动前检查时补取远端吊销列表。
#[allow(dead_code)]
pub(crate) const REVOCATION_REFRESH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// 启动前检查补取吊销列表时的整体时长上限；超时继续沿用本机缓存。
#[allow(dead_code)]
pub(crate) const REVOCATION_FETCH_BUDGET: Duration = Duration::from_secs(3);

/// 吊销列表验签公钥：复用正式版与测试版共用的发布公钥，所有通道的构建统一使用同一把公钥。
#[allow(dead_code)]
pub(crate) fn revocation_public_key() -> &'static str {
    channel_pubkey(Channel::Stable)
}

/// 吊销列表验签与解析失败原因。
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) enum RevocationVerifyError {
    TooLarge,
    SignatureTooLong,
    PublicKey(String),
    Signature(String),
    Invalid,
    FileField { found: Option<String> },
    Parse(RevocationParseError),
}

/// 校验吊销列表签名与正文内容，通过后返回解析结果。
#[allow(dead_code)]
pub(crate) fn verify_revocations(
    _list: &[u8],
    _signature_text: &str,
    _public_key_text: &str,
) -> Result<RevocationList, RevocationVerifyError> {
    Err(RevocationVerifyError::Invalid)
}

/// 吊销列表状态 DTO，供设置关于页展示最近更新日期。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevocationStatusDto {
    pub serial: Option<u64>,
    pub issued_at: Option<String>,
    pub fetched_at_ms: Option<u64>,
}

/// 一次刷新吊销列表的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum RefreshOutcome {
    Fresh,
    Updated { serial: u64 },
    Unchanged,
    Replayed { offered: u64, held: u64 },
    Failed,
}

#[derive(Default)]
struct RevocationInner {
    #[allow(dead_code)]
    loaded: bool,
    list: Option<Arc<RevocationList>>,
    fetched_at_ms: Option<u64>,
}

/// 进程内共享的吊销列表缓存状态。
#[derive(Default)]
pub struct RevocationState {
    inner: Mutex<RevocationInner>,
}

impl RevocationState {
    /// 取当前内存里已验签的吊销列表；首次访问时按盘上缓存重验。
    #[allow(dead_code)]
    pub(crate) async fn current(&self, _facade: &Facade) -> Option<Arc<RevocationList>> {
        self.inner.lock().await.list.clone()
    }

    /// 缓存过期时在 `budget` 内从远端补取并验签；失败或超时沿用旧缓存。
    #[allow(dead_code)]
    pub(crate) async fn refresh_if_stale(
        &self,
        _facade: &Facade,
        _budget: Duration,
    ) -> RefreshOutcome {
        RefreshOutcome::Failed
    }

    /// 返回当前已验签吊销列表的摘要状态。
    pub(crate) async fn status(&self, _facade: &Facade) -> RevocationStatusDto {
        let guard = self.inner.lock().await;
        RevocationStatusDto {
            serial: guard.list.as_ref().map(|item| item.serial),
            issued_at: guard.list.as_ref().map(|item| item.issued_at.clone()),
            fetched_at_ms: guard.fetched_at_ms,
        }
    }

    /// 测试辅助：构造预置了吊销列表的内存状态。
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn with_list(list: RevocationList, fetched_at_ms: Option<u64>) -> Self {
        Self {
            inner: Mutex::new(RevocationInner {
                loaded: true,
                list: Some(Arc::new(list)),
                fetched_at_ms,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;

    const RELEASE_KEY_NUMBER: &str = "aeeab33bdc36d624";

    fn key_number(pubkey: &str) -> String {
        let text = STANDARD.decode(pubkey).expect("公钥应是合法 base64");
        let text = String::from_utf8(text).expect("公钥应是 UTF-8 文本");
        let line = text.lines().nth(1).expect("公钥文件应有第二行");
        let bytes = STANDARD.decode(line).expect("公钥第二行应是 base64");
        assert_eq!(bytes.len(), 42);
        assert_eq!(&bytes[..2], b"Ed");
        bytes[2..10].iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn revocation_endpoints_match_frozen_urls_and_repo_url() {
        assert_eq!(
            REVOCATION_ENDPOINTS,
            [
                "https://petalfall.org/updates/revocations/revocations.json",
                "https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/revocations/revocations.json",
                "https://github.com/ShinoyukiMiyako/Petalfall/releases/download/revocations/revocations.json",
            ]
        );
        assert_eq!(
            REVOCATION_ENDPOINTS[2],
            format!(
                "{}/releases/download/revocations/revocations.json",
                petalfall_base::brand::REPO_URL
            )
        );
    }

    #[test]
    fn revocation_public_key_matches_release_key_number() {
        let key = revocation_public_key();
        assert_eq!(key, channel_pubkey(Channel::Stable));
        assert_eq!(key_number(key), RELEASE_KEY_NUMBER);
    }
}
