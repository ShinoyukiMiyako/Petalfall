//! 维护者吊销列表的外壳拉取、验签与缓存状态。
//!
//! 列表正文为 UTF-8 JSON（上限 1 MiB），签名文件在同名路径末尾加 `.sig`（两层 base64 包装的
//! minisign 签名，上限 4 KiB）。验签沿用测试版与正式版共用的发布公钥，接受 `Ed` 与 `ED` 两种算法标记；
//! 可信注释按 tab 分隔的 `键:值` 解析，不认识的键忽略，要求 `file` 恰好出现一次且等于
//! `revocations.json`，并拒绝携带 `version:` 字段的签名以与自更新安装包签名双向隔离。

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use petalfall_core::release::order::Channel;
use petalfall_core::revocation::{
    REVOCATION_FILE_NAME, REVOCATION_MAX_BYTES, REVOCATION_SIGNATURE_MAX_BYTES,
};
use petalfall_core::{parse_revocation_list, Petalfall, RevocationList, RevocationParseError};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::commands::update_channels::channel_pubkey;
use crate::facade::Facade;

/// 维护者吊销列表的三处分发地址，按顺序依次请求，任一处取到并验签通过即止。
/// 签名文件在同名路径末尾加 `.sig`。发出后不再变更。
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
pub(crate) const REVOCATION_REFRESH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// 启动前检查补取吊销列表时的整体时长上限；超时继续沿用本机缓存。
#[allow(dead_code)]
pub(crate) const REVOCATION_FETCH_BUDGET: Duration = Duration::from_secs(3);

/// 吊销列表验签公钥：复用正式版与测试版共用的发布公钥，所有通道的构建统一使用同一把公钥。
pub(crate) fn revocation_public_key() -> &'static str {
    channel_pubkey(Channel::Stable)
}

/// 吊销列表验签与解析失败原因。
#[derive(Debug)]
pub(crate) enum RevocationVerifyError {
    TooLarge,
    SignatureTooLong,
    PublicKey(String),
    Signature(String),
    Invalid,
    FileField { found: Option<String> },
    UnexpectedVersionField,
    Parse(RevocationParseError),
}

impl fmt::Display for RevocationVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "吊销列表正文超过 {REVOCATION_MAX_BYTES} 字节上限"),
            Self::SignatureTooLong => {
                write!(
                    f,
                    "吊销列表签名超过 {REVOCATION_SIGNATURE_MAX_BYTES} 字节上限"
                )
            }
            Self::PublicKey(msg) => write!(f, "无法解析吊销列表公钥：{msg}"),
            Self::Signature(msg) => write!(f, "无法解析吊销列表签名：{msg}"),
            Self::Invalid => f.write_str("吊销列表签名验证未通过"),
            Self::FileField { found: Some(val) } => {
                write!(f, "签名可信注释的 file 字段不符（实际：{val}）")
            }
            Self::FileField { found: None } => f.write_str("签名可信注释缺少 file 字段"),
            Self::UnexpectedVersionField => f.write_str("签名可信注释包含不应出现的 version 字段"),
            Self::Parse(err) => write!(f, "解析吊销列表正文失败：{err}"),
        }
    }
}

/// 校验吊销列表签名与正文内容，通过后返回解析结果。
///
/// 先校验正文与签名长度上限，再解外层 base64 并调用 `minisign_verify::PublicKey::verify`
/// 同时校验文件签名与全局签名（兼容 `Ed` 与 `ED`）。验签通过后再核对可信注释：`file` 键必须恰好出现一次且为
/// `revocations.json`，不允许出现 `version:` 键，其余不认识的键忽略；最后解析 JSON 正文。
pub(crate) fn verify_revocations(
    list: &[u8],
    signature_text: &str,
    public_key_text: &str,
) -> Result<RevocationList, RevocationVerifyError> {
    if list.len() > REVOCATION_MAX_BYTES {
        return Err(RevocationVerifyError::TooLarge);
    }
    if signature_text.len() > REVOCATION_SIGNATURE_MAX_BYTES {
        return Err(RevocationVerifyError::SignatureTooLong);
    }

    let pubkey_lines =
        unwrap_outer(public_key_text.trim()).map_err(RevocationVerifyError::PublicKey)?;
    let public_key = minisign_verify::PublicKey::decode(&pubkey_lines)
        .map_err(|err| RevocationVerifyError::PublicKey(err.to_string()))?;

    let sig_lines =
        unwrap_outer(signature_text.trim()).map_err(RevocationVerifyError::Signature)?;
    let signature = minisign_verify::Signature::decode(&sig_lines)
        .map_err(|err| RevocationVerifyError::Signature(err.to_string()))?;

    // allow_legacy = true：同时接受 Ed（直接签）与 ED（BLAKE2b-512 预哈希），与更新插件一致。
    public_key
        .verify(list, &signature, true)
        .map_err(|_| RevocationVerifyError::Invalid)?;

    // 只有签名验过之后才读取可信注释。
    verify_trusted_comment(signature.trusted_comment())?;

    parse_revocation_list(list).map_err(RevocationVerifyError::Parse)
}

/// 外层 base64 解码：与更新清单验签一致，使用标准带填充字母表，结果须为 UTF-8 文本。
fn unwrap_outer(text: &str) -> Result<String, String> {
    let bytes = STANDARD
        .decode(text)
        .map_err(|err| format!("外层 base64 解码失败：{err}"))?;
    String::from_utf8(bytes).map_err(|_| "外层解码内容不是 UTF-8 文本".to_owned())
}

/// 核对可信注释：`file` 键恰好出现一次且等于 `revocations.json`；拒绝带 `version:` 键的自更新签名；
/// 其余不认识的键忽略。
fn verify_trusted_comment(comment: &str) -> Result<(), RevocationVerifyError> {
    let mut files: Vec<&str> = Vec::new();
    for field in comment.split('\t') {
        let Some((key, value)) = field.split_once(':') else {
            continue;
        };
        match key {
            "file" => files.push(value),
            "version" => return Err(RevocationVerifyError::UnexpectedVersionField),
            _ => {}
        }
    }
    match files.as_slice() {
        [only] if *only == REVOCATION_FILE_NAME => Ok(()),
        [] => Err(RevocationVerifyError::FileField { found: None }),
        [only] => Err(RevocationVerifyError::FileField {
            found: Some((*only).to_owned()),
        }),
        many => Err(RevocationVerifyError::FileField {
            found: Some(many.join(",")),
        }),
    }
}

/// 吊销列表状态 DTO，供设置关于页展示最近更新日期。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevocationStatusDto {
    pub serial: Option<u64>,
    pub issued_at: Option<String>,
    pub fetched_at_ms: Option<u64>,
}

/// 一次刷新吊销列表的结果。`NotPublished` 是每一处地址都回 404：维护者还没有发布过吊销列表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum RefreshOutcome {
    Fresh,
    Updated { serial: u64 },
    Unchanged,
    Replayed { offered: u64, held: u64 },
    NotPublished,
    Failed,
}

#[derive(Default)]
struct RevocationInner {
    loaded: bool,
    list: Option<Arc<RevocationList>>,
    fetched_at_ms: Option<u64>,
    /// 上一次每处地址都回 404 的时刻。没有列表可存，只记在内存里：本机还没有列表时，
    /// 24 小时内不再请求，免得每次启动整合包都白跑三处地址。
    not_published_at_ms: Option<u64>,
}

/// 拉取一处地址失败的原因。
enum FetchFailure {
    /// 回 404：这一处没有发布吊销列表。
    NotFound(String),
    Other(String),
}

impl FetchFailure {
    /// 签名文件缺失不算「没有发布」：列表在、签名不在是发布出了错。
    fn into_other(self) -> Self {
        match self {
            Self::NotFound(reason) => Self::Other(reason),
            other => other,
        }
    }
}

/// 进程内共享的吊销列表缓存状态。
pub struct RevocationState {
    inner: Mutex<RevocationInner>,
    public_key: String,
    endpoints: Vec<String>,
}

impl Default for RevocationState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(RevocationInner::default()),
            public_key: revocation_public_key().to_owned(),
            endpoints: REVOCATION_ENDPOINTS
                .iter()
                .map(|url| (*url).to_owned())
                .collect(),
        }
    }
}

impl RevocationState {
    /// 取当前内存里已验签的吊销列表；首次访问时从盘上读入并重验，验不过当作没有。
    #[allow(dead_code)]
    pub(crate) async fn current(&self, facade: &Facade) -> Option<Arc<RevocationList>> {
        let petalfall = facade.snapshot().await;
        let mut guard = self.inner.lock().await;
        self.ensure_loaded_locked(&mut guard, &petalfall).await;
        guard.list.clone()
    }

    /// 缓存超过 24 小时或尚未拉取时，在 `budget` 内按序轮询三处地址拉取并验签；
    /// 验过且编号不低于存着的才落盘，超时或失败沿用本机缓存。
    #[allow(dead_code)]
    pub(crate) async fn refresh_if_stale(
        &self,
        facade: &Facade,
        budget: Duration,
    ) -> RefreshOutcome {
        self.refresh_if_stale_at(facade, budget, current_unix_ms())
            .await
    }

    /// 指定当前时刻（Unix 毫秒）执行刷新判定，供单测确定性覆盖 24 小时有效期。
    pub(crate) async fn refresh_if_stale_at(
        &self,
        facade: &Facade,
        budget: Duration,
        now_ms: u64,
    ) -> RefreshOutcome {
        let petalfall = facade.snapshot().await;
        let is_fresh = {
            let mut guard = self.inner.lock().await;
            self.ensure_loaded_locked(&mut guard, &petalfall).await;
            let within_day = |at: u64| {
                now_ms >= at
                    && now_ms.saturating_sub(at) < REVOCATION_REFRESH_AFTER.as_millis() as u64
            };
            match guard.list {
                Some(_) => guard.fetched_at_ms.is_some_and(within_day),
                None => guard.not_published_at_ms.is_some_and(within_day),
            }
        };
        if is_fresh {
            return RefreshOutcome::Fresh;
        }

        let http_config = petalfall_base::http::HttpConfig {
            proxy: petalfall.config().proxy_setting(),
            connect_timeout: budget,
            read_timeout: budget,
            total_timeout: Some(budget),
            ..petalfall_base::http::HttpConfig::for_app_version(bundled_app_version())
        };
        let client = match petalfall_base::http::build_https_redirect_client_with(&http_config) {
            Ok(client) => client,
            Err(err) => {
                tracing::warn!(error = %err, "构造吊销列表 HTTP 客户端失败，沿用本机缓存");
                return RefreshOutcome::Failed;
            }
        };

        let fetch_one = |url: String, limit: u64| {
            let client = client.clone();
            async move {
                let response = client
                    .get(&url)
                    .send()
                    .await
                    .map_err(|err| FetchFailure::Other(format!("请求 {url} 失败：{err}")))?;
                let status = response.status();
                if status.as_u16() == 404 {
                    return Err(FetchFailure::NotFound(format!("HTTP 状态码 404：{url}")));
                }
                if !status.is_success() {
                    return Err(FetchFailure::Other(format!(
                        "HTTP 状态码 {}：{url}",
                        status.as_u16()
                    )));
                }
                petalfall_base::http::read_body_capped(response, limit)
                    .await
                    .map_err(|err| FetchFailure::Other(format!("读取 {url} 失败：{err}")))
            }
        };

        let deadline = tokio::time::Instant::now() + budget;
        let mut replayed: Option<(u64, u64)> = None;
        let mut not_published = 0usize;

        for endpoint in &self.endpoints {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                tracing::warn!("吊销列表拉取达到时间预算上限，沿用本机缓存");
                break;
            }

            let fetched = match tokio::time::timeout(remaining, async {
                let list_bytes = fetch_one(endpoint.clone(), REVOCATION_MAX_BYTES as u64).await?;
                let sig_url = format!("{endpoint}.sig");
                let sig_bytes = fetch_one(sig_url, REVOCATION_SIGNATURE_MAX_BYTES as u64)
                    .await
                    .map_err(FetchFailure::into_other)?;
                let sig_text = String::from_utf8(sig_bytes)
                    .map_err(|_| FetchFailure::Other("吊销列表签名不是合法 UTF-8".to_owned()))?;
                Ok::<(Vec<u8>, String), FetchFailure>((list_bytes, sig_text))
            })
            .await
            {
                Ok(Ok(pair)) => pair,
                Ok(Err(FetchFailure::NotFound(reason))) => {
                    not_published += 1;
                    tracing::info!(endpoint, reason, "这一处没有发布吊销列表，尝试下一个地址");
                    continue;
                }
                Ok(Err(FetchFailure::Other(reason))) => {
                    tracing::warn!(endpoint, reason, "拉取吊销列表失败，尝试下一个地址");
                    continue;
                }
                Err(_) => {
                    tracing::warn!(endpoint, "拉取吊销列表超时，沿用本机缓存");
                    break;
                }
            };

            let (list_bytes, sig_text) = fetched;
            let parsed = match verify_revocations(&list_bytes, &sig_text, &self.public_key) {
                Ok(parsed) => parsed,
                Err(err) => {
                    tracing::warn!(endpoint, error = %err, "远端吊销列表未通过验签，尝试下一个地址");
                    continue;
                }
            };

            let mut guard = self.inner.lock().await;
            let held = guard.list.as_ref().map(|item| item.serial);
            if let Some(held_serial) = held {
                if parsed.serial < held_serial {
                    tracing::warn!(
                        endpoint,
                        offered = parsed.serial,
                        held = held_serial,
                        "远端吊销列表编号低于本机记录，疑似回放，已忽略"
                    );
                    replayed = Some((parsed.serial, held_serial));
                    continue;
                }
                if parsed.serial == held_serial {
                    if let Err(err) = petalfall.touch_revocations(now_ms).await {
                        tracing::warn!(error = %err, "更新吊销列表拉取时刻失败");
                    }
                    guard.fetched_at_ms = Some(now_ms);
                    return RefreshOutcome::Unchanged;
                }
            }

            let serial = parsed.serial;
            if let Err(err) = petalfall
                .store_revocations(&list_bytes, &sig_text, now_ms)
                .await
            {
                tracing::warn!(serial, error = %err, "落盘吊销列表失败，仅在本次会话内存中生效");
            }
            guard.list = Some(Arc::new(parsed));
            guard.fetched_at_ms = Some(now_ms);
            return RefreshOutcome::Updated { serial };
        }

        if let Some((offered, held)) = replayed {
            RefreshOutcome::Replayed { offered, held }
        } else if not_published == self.endpoints.len() {
            self.inner.lock().await.not_published_at_ms = Some(now_ms);
            tracing::info!("每一处地址都没有发布吊销列表，24 小时内不再请求");
            RefreshOutcome::NotPublished
        } else {
            RefreshOutcome::Failed
        }
    }

    /// 返回当前已验签吊销列表的摘要状态；首次访问时先从盘上加载并重验。
    pub(crate) async fn status(&self, facade: &Facade) -> RevocationStatusDto {
        let petalfall = facade.snapshot().await;
        let mut guard = self.inner.lock().await;
        self.ensure_loaded_locked(&mut guard, &petalfall).await;
        RevocationStatusDto {
            serial: guard.list.as_ref().map(|item| item.serial),
            issued_at: guard.list.as_ref().map(|item| item.issued_at.clone()),
            fetched_at_ms: guard.fetched_at_ms,
        }
    }

    async fn ensure_loaded_locked(&self, guard: &mut RevocationInner, petalfall: &Petalfall) {
        if guard.loaded {
            return;
        }
        guard.loaded = true;
        match petalfall.stored_revocations().await {
            Ok(Some(stored)) => {
                match verify_revocations(&stored.list, &stored.signature, &self.public_key) {
                    Ok(parsed) => {
                        guard.list = Some(Arc::new(parsed));
                        guard.fetched_at_ms = stored.fetched_at_ms;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "本机缓存的吊销列表未通过验签，已忽略");
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(error = %err, "读取本机吊销列表缓存失败，暂按无缓存处理");
            }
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
                not_published_at_ms: None,
            }),
            ..Self::default()
        }
    }

    /// 测试辅助：注入测试公钥与本地 mock 地址列表。
    #[cfg(test)]
    pub(crate) fn for_test(public_key: String, endpoints: Vec<String>) -> Self {
        Self {
            inner: Mutex::new(RevocationInner::default()),
            public_key,
            endpoints,
        }
    }
}

/// 应用发版版本号：以 `tauri.conf.json` 的 `version` 为准（与 `app.package_info().version` 一致），
/// 避免读 `Cargo.toml` 恒定 `0.1.0`。
fn bundled_app_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            serde_json::from_str::<serde_json::Value>(include_str!("../tauri.conf.json"))
                .ok()
                .and_then(|conf| {
                    conf.get("version")?
                        .as_str()
                        .map(str::trim)
                        .map(str::to_owned)
                })
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
        })
        .as_str()
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use petalfall_core::PetalfallConfig;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const RELEASE_KEY_NUMBER: &str = "aeeab33bdc36d624";

    /// 测试用 Ed25519 密钥对，支持按 minisign 格式生成 `Ed`（直接签）与 `ED`（BLAKE2b-512 预哈希）签名。
    pub(crate) struct TestSigner {
        pair: Ed25519KeyPair,
        key_id: [u8; 8],
    }

    impl TestSigner {
        pub(crate) fn from_seed(seed: [u8; 32], key_id: [u8; 8]) -> Self {
            let pair = Ed25519KeyPair::from_seed_unchecked(&seed).expect("合法 32 字节种子");
            Self { pair, key_id }
        }

        /// 生成与 `.pub` 文件一致的两层 base64 公钥文本。
        pub(crate) fn public_key_text(&self) -> String {
            let mut raw = Vec::with_capacity(42);
            raw.extend_from_slice(b"Ed");
            raw.extend_from_slice(&self.key_id);
            raw.extend_from_slice(self.pair.public_key().as_ref());
            let inner = format!(
                "untrusted comment: test minisign public key\n{}\n",
                STANDARD.encode(&raw)
            );
            STANDARD.encode(inner.as_bytes())
        }

        /// 生成 `Ed`（非预哈希）签名。
        pub(crate) fn sign_ed(&self, data: &[u8], trusted_comment: &str) -> String {
            self.sign_with_alg(b"Ed", data, data, trusted_comment)
        }

        /// 生成 `ED`（BLAKE2b-512 预哈希）签名。
        pub(crate) fn sign_ed_prehashed(&self, data: &[u8], trusted_comment: &str) -> String {
            let digest = blake2b_512(data);
            self.sign_with_alg(b"ED", &digest, data, trusted_comment)
        }

        fn sign_with_alg(
            &self,
            alg: &[u8; 2],
            file_msg: &[u8],
            _original: &[u8],
            trusted_comment: &str,
        ) -> String {
            let file_sig = self.pair.sign(file_msg);
            let mut line2 = Vec::with_capacity(74);
            line2.extend_from_slice(alg);
            line2.extend_from_slice(&self.key_id);
            line2.extend_from_slice(file_sig.as_ref());

            let mut global_msg = Vec::with_capacity(64 + trusted_comment.len());
            global_msg.extend_from_slice(file_sig.as_ref());
            global_msg.extend_from_slice(trusted_comment.as_bytes());
            let global_sig = self.pair.sign(&global_msg);

            let inner = format!(
                "untrusted comment: signature from test signer\n{}\ntrusted comment: {trusted_comment}\n{}\n",
                STANDARD.encode(&line2),
                STANDARD.encode(global_sig.as_ref()),
            );
            STANDARD.encode(inner.as_bytes())
        }
    }

    /// RFC 7693 BLAKE2b-512（仅测试用，用于构造 `ED` 预哈希签名并由 `minisign-verify` 交叉验证）。
    fn blake2b_512(input: &[u8]) -> [u8; 64] {
        const IV: [u64; 8] = [
            0x6a09_e667_f3bc_c908,
            0xbb67_ae85_84ca_a73b,
            0x3c6e_f372_fe94_f82b,
            0xa54f_f53a_5f1d_36f1,
            0x510e_527f_ade6_82d1,
            0x9b05_688c_2b3e_6c1f,
            0x1f83_d9ab_fb41_bd6b,
            0x5be0_cd19_137e_2179,
        ];
        const SIGMA: [[usize; 16]; 12] = [
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
            [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
            [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
            [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
            [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
            [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
            [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
            [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
            [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        ];
        fn mix(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
            v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
            v[d] = (v[d] ^ v[a]).rotate_right(32);
            v[c] = v[c].wrapping_add(v[d]);
            v[b] = (v[b] ^ v[c]).rotate_right(24);
            v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
            v[d] = (v[d] ^ v[a]).rotate_right(16);
            v[c] = v[c].wrapping_add(v[d]);
            v[b] = (v[b] ^ v[c]).rotate_right(63);
        }
        fn compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
            let mut m = [0u64; 16];
            for i in 0..16 {
                m[i] = u64::from_le_bytes(block[i * 8..(i + 1) * 8].try_into().unwrap());
            }
            let mut v = [0u64; 16];
            v[..8].copy_from_slice(h);
            v[8..].copy_from_slice(&IV);
            v[12] ^= t as u64;
            v[13] ^= (t >> 64) as u64;
            if last {
                v[14] = !v[14];
            }
            for s in &SIGMA {
                mix(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
                mix(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
                mix(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
                mix(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
                mix(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
                mix(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
                mix(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
                mix(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
            }
            for i in 0..8 {
                h[i] ^= v[i] ^ v[i + 8];
            }
        }

        let mut h = IV;
        h[0] ^= 0x0101_0040;
        let mut offset = 0usize;
        let mut t: u128 = 0;
        while input.len().saturating_sub(offset) > 128 {
            let mut block = [0u8; 128];
            block.copy_from_slice(&input[offset..offset + 128]);
            offset += 128;
            t += 128;
            compress(&mut h, &block, t, false);
        }
        let mut last_block = [0u8; 128];
        let rem = &input[offset..];
        last_block[..rem.len()].copy_from_slice(rem);
        t += rem.len() as u128;
        compress(&mut h, &last_block, t, true);

        let mut out = [0u8; 64];
        for i in 0..8 {
            out[i * 8..(i + 1) * 8].copy_from_slice(&h[i].to_le_bytes());
        }
        out
    }

    pub(crate) fn sample_list_bytes(serial: u64) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "format": "petalfall-revocations",
            "serial": serial,
            "issued_at": format!("2026-12-20T08:00:{serial:02}Z"),
            "entries": [
                {
                    "kind": "project",
                    "action": "block",
                    "platform": "modrinth",
                    "project_id": "badpack1"
                }
            ]
        }))
        .unwrap()
    }

    pub(crate) fn facade_in(root: &std::path::Path) -> Facade {
        let data_dir = root.join("data");
        let game_dir = root.join(".minecraft");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();
        let config = PetalfallConfig {
            game_directory: Some(game_dir),
            ..PetalfallConfig::default()
        };
        let config_path = data_dir.join("config.json");
        let petalfall = Petalfall::open(config, data_dir, config_path).unwrap();
        Facade::new(petalfall)
    }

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

    #[test]
    fn verify_revocations_accepts_ed_and_prehashed_ed_signatures() {
        let signer = TestSigner::from_seed([7u8; 32], [1, 2, 3, 4, 5, 6, 7, 8]);
        let pubkey = signer.public_key_text();
        let body = sample_list_bytes(3);
        let comment = "timestamp:1700000000\tfile:revocations.json\tunknown_key:ignored";

        let sig_ed = format!("{}\n", signer.sign_ed(&body, comment));
        let parsed_ed = verify_revocations(&body, &sig_ed, &pubkey).expect("Ed 签名应验过");
        assert_eq!(parsed_ed.serial, 3);
        assert_eq!(parsed_ed.projects.len(), 1);

        let sig_prehashed = signer.sign_ed_prehashed(&body, comment);
        let parsed_prehashed =
            verify_revocations(&body, &sig_prehashed, &pubkey).expect("ED 预哈希签名应验过");
        assert_eq!(parsed_prehashed.serial, 3);
    }

    #[test]
    fn verify_revocations_rejects_tampering_wrong_key_and_size_limits() {
        let signer = TestSigner::from_seed([9u8; 32], [11, 22, 33, 44, 55, 66, 77, 88]);
        let other = TestSigner::from_seed([10u8; 32], [11, 22, 33, 44, 55, 66, 77, 88]);
        let pubkey = signer.public_key_text();
        let body = sample_list_bytes(2);
        let comment = "timestamp:1700000000\tfile:revocations.json";
        let sig = signer.sign_ed(&body, comment);

        // 篡改正文
        let mut tampered_body = body.clone();
        tampered_body[0] ^= 0x01;
        assert!(matches!(
            verify_revocations(&tampered_body, &sig, &pubkey),
            Err(RevocationVerifyError::Invalid)
        ));

        // 篡改可信注释
        let mut decoded = String::from_utf8(STANDARD.decode(&sig).unwrap()).unwrap();
        decoded = decoded.replace("1700000000", "1700000001");
        let tampered_sig = STANDARD.encode(decoded.as_bytes());
        assert!(matches!(
            verify_revocations(&body, &tampered_sig, &pubkey),
            Err(RevocationVerifyError::Invalid)
        ));

        // 密钥号相同但私钥不对
        let wrong_key_sig = other.sign_ed(&body, comment);
        assert!(matches!(
            verify_revocations(&body, &wrong_key_sig, &pubkey),
            Err(RevocationVerifyError::Invalid)
        ));

        // 大小上限先判
        let oversized_body = vec![b' '; REVOCATION_MAX_BYTES + 1];
        assert!(matches!(
            verify_revocations(&oversized_body, &sig, &pubkey),
            Err(RevocationVerifyError::TooLarge)
        ));
        let oversized_sig = "A".repeat(REVOCATION_SIGNATURE_MAX_BYTES + 1);
        assert!(matches!(
            verify_revocations(&body, &oversized_sig, &pubkey),
            Err(RevocationVerifyError::SignatureTooLong)
        ));
    }

    #[test]
    fn verify_revocations_enforces_unique_file_field_and_rejects_version_field() {
        let signer = TestSigner::from_seed([3u8; 32], [0xaa; 8]);
        let pubkey = signer.public_key_text();
        let body = sample_list_bytes(1);

        // 缺少 file 键
        let missing = signer.sign_ed(&body, "timestamp:1700000000");
        assert!(matches!(
            verify_revocations(&body, &missing, &pubkey),
            Err(RevocationVerifyError::FileField { found: None })
        ));

        // file 键不是 revocations.json
        let wrong_file = signer.sign_ed(&body, "timestamp:1700000000\tfile:latest.json");
        assert!(matches!(
            verify_revocations(&body, &wrong_file, &pubkey),
            Err(RevocationVerifyError::FileField {
                found: Some(ref f)
            }) if f == "latest.json"
        ));

        // file 键重复出现
        let dup_file = signer.sign_ed(
            &body,
            "timestamp:1700000000\tfile:revocations.json\tfile:revocations.json",
        );
        assert!(matches!(
            verify_revocations(&body, &dup_file, &pubkey),
            Err(RevocationVerifyError::FileField { found: Some(_) })
        ));

        // 带 version: 键（自更新安装包签名）必须拒收
        let updater_sig = signer.sign_ed(
            &body,
            "timestamp:1700000000\tfile:revocations.json\tversion:1.0.0",
        );
        assert!(matches!(
            verify_revocations(&body, &updater_sig, &pubkey),
            Err(RevocationVerifyError::UnexpectedVersionField)
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn state_loads_and_revalidates_cached_revocations_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let signer = TestSigner::from_seed([5u8; 32], [5u8; 8]);
        let pubkey = signer.public_key_text();
        let body = sample_list_bytes(4);
        let sig = signer.sign_ed(&body, "timestamp:1700000000\tfile:revocations.json");

        facade
            .snapshot()
            .await
            .store_revocations(&body, &sig, 1_700_000_000_000)
            .await
            .unwrap();

        let state = RevocationState::for_test(pubkey.clone(), vec![]);
        let loaded = state.current(&facade).await.expect("应从盘上加载并验过");
        assert_eq!(loaded.serial, 4);
        assert_eq!(
            state.status(&facade).await,
            RevocationStatusDto {
                serial: Some(4),
                issued_at: Some("2026-12-20T08:00:04Z".into()),
                fetched_at_ms: Some(1_700_000_000_000),
            }
        );

        // 盘上文件被篡改后，新实例首次读盘重验失败，按无缓存处理
        let mut corrupted = body;
        corrupted[1] ^= 0x20;
        facade
            .snapshot()
            .await
            .store_revocations(&corrupted, &sig, 1_700_000_000_001)
            .await
            .unwrap();
        let fresh_state = RevocationState::for_test(pubkey, vec![]);
        assert!(fresh_state.current(&facade).await.is_none());
        assert_eq!(
            fresh_state.status(&facade).await,
            RevocationStatusDto {
                serial: None,
                issued_at: None,
                fetched_at_ms: None,
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_falls_back_across_endpoints_and_prevents_replay() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let signer = TestSigner::from_seed([12u8; 32], [12u8; 8]);
        let pubkey = signer.public_key_text();
        let body_v2 = sample_list_bytes(2);
        let sig_v2 = signer.sign_ed(&body_v2, "timestamp:1700000002\tfile:revocations.json");
        let body_v1 = sample_list_bytes(1);
        let sig_v1 = signer.sign_ed(&body_v1, "timestamp:1700000001\tfile:revocations.json");

        let server1 = MockServer::start().await;
        let server2 = MockServer::start().await;
        let server3 = MockServer::start().await;

        // 1 号源返回 500，2 号源返回篡改签名，3 号源返回合法编号 2
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server1)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body_v2.clone()))
            .expect(1)
            .mount(&server2)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json.sig"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not-valid-base64!!!"))
            .expect(1)
            .mount(&server2)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body_v2.clone()))
            .expect(1)
            .mount(&server3)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json.sig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig_v2.clone()))
            .expect(1)
            .mount(&server3)
            .await;

        let endpoints = vec![
            format!("{}/revocations.json", server1.uri()),
            format!("{}/revocations.json", server2.uri()),
            format!("{}/revocations.json", server3.uri()),
        ];
        let state = RevocationState::for_test(pubkey.clone(), endpoints);
        let t0 = 1_700_000_000_000u64;
        let outcome = state
            .refresh_if_stale_at(&facade, Duration::from_secs(3), t0)
            .await;
        assert_eq!(outcome, RefreshOutcome::Updated { serial: 2 });
        assert_eq!(state.current(&facade).await.unwrap().serial, 2);

        // 24 小时内再次刷新直接返回 Fresh，不发请求
        let within_day = t0 + 1_000;
        assert_eq!(
            state
                .refresh_if_stale_at(&facade, Duration::from_secs(3), within_day)
                .await,
            RefreshOutcome::Fresh
        );

        // 24 小时后指向只返回旧编号 1 的源：判 Replayed，保留本机编号 2
        let replay_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body_v1))
            .expect(1)
            .mount(&replay_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json.sig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig_v1))
            .expect(1)
            .mount(&replay_server)
            .await;

        let replay_state = RevocationState::for_test(
            pubkey.clone(),
            vec![format!("{}/revocations.json", replay_server.uri())],
        );
        let after_day = t0 + REVOCATION_REFRESH_AFTER.as_millis() as u64;
        assert_eq!(
            replay_state
                .refresh_if_stale_at(&facade, Duration::from_secs(3), after_day)
                .await,
            RefreshOutcome::Replayed {
                offered: 1,
                held: 2,
            }
        );
        assert_eq!(replay_state.current(&facade).await.unwrap().serial, 2);

        // 24 小时后返回相同编号 2：判 Unchanged 并刷新拉取时刻
        let same_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body_v2))
            .expect(1)
            .mount(&same_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json.sig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig_v2))
            .expect(1)
            .mount(&same_server)
            .await;
        let same_state = RevocationState::for_test(
            pubkey,
            vec![format!("{}/revocations.json", same_server.uri())],
        );
        let t2 = after_day + 5_000;
        assert_eq!(
            same_state
                .refresh_if_stale_at(&facade, Duration::from_secs(3), t2)
                .await,
            RefreshOutcome::Unchanged
        );
        assert_eq!(same_state.status(&facade).await.fetched_at_ms, Some(t2));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_keeps_cache_when_unreachable_or_timed_out() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let signer = TestSigner::from_seed([21u8; 32], [21u8; 8]);
        let pubkey = signer.public_key_text();
        let body = sample_list_bytes(6);
        let sig = signer.sign_ed(&body, "timestamp:1700000006\tfile:revocations.json");
        let t0 = 1_700_000_000_000u64;

        facade
            .snapshot()
            .await
            .store_revocations(&body, &sig, t0)
            .await
            .unwrap();

        let slow_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(sample_list_bytes(7))
                    .set_delay(Duration::from_millis(400)),
            )
            .mount(&slow_server)
            .await;

        let state = RevocationState::for_test(
            pubkey,
            vec![format!("{}/revocations.json", slow_server.uri())],
        );
        let after_day = t0 + REVOCATION_REFRESH_AFTER.as_millis() as u64;
        let outcome = state
            .refresh_if_stale_at(&facade, Duration::from_millis(120), after_day)
            .await;
        assert_eq!(outcome, RefreshOutcome::Failed);
        // 既有本机缓存不受超时影响
        let cached = state.current(&facade).await.expect("应保留旧缓存");
        assert_eq!(cached.serial, 6);

        // 远端返回超过 1 MiB 的正文时按超限拒收，同样保留旧缓存
        let huge_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(vec![b'x'; REVOCATION_MAX_BYTES + 1]),
            )
            .expect(1)
            .mount(&huge_server)
            .await;
        let huge_state = RevocationState::for_test(
            state.public_key.clone(),
            vec![format!("{}/revocations.json", huge_server.uri())],
        );
        assert_eq!(
            huge_state
                .refresh_if_stale_at(&facade, Duration::from_secs(3), after_day)
                .await,
            RefreshOutcome::Failed
        );
        assert_eq!(huge_state.current(&facade).await.unwrap().serial, 6);
    }

    /// 维护者还没发布过列表时，每处地址都回 404：记下这一刻，24 小时内的启动前检查不再白跑三处地址，
    /// 过了 24 小时再问一次。只有部分地址回 404 时算拉取失败，下一次照常再试。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_backs_off_for_a_day_when_no_endpoint_has_published_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let pubkey = TestSigner::from_seed([41u8; 32], [41u8; 8]).public_key_text();
        let t0 = 1_700_000_000_000u64;
        let after_day = t0 + REVOCATION_REFRESH_AFTER.as_millis() as u64;

        let mut servers = Vec::new();
        for _ in 0..3 {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/revocations.json"))
                .respond_with(ResponseTemplate::new(404))
                .expect(2)
                .mount(&server)
                .await;
            servers.push(server);
        }
        let state = RevocationState::for_test(
            pubkey.clone(),
            servers
                .iter()
                .map(|server| format!("{}/revocations.json", server.uri()))
                .collect(),
        );
        let refresh = |now_ms| state.refresh_if_stale_at(&facade, Duration::from_secs(3), now_ms);
        assert_eq!(refresh(t0).await, RefreshOutcome::NotPublished);
        assert_eq!(refresh(t0 + 60_000).await, RefreshOutcome::Fresh);
        assert_eq!(refresh(after_day).await, RefreshOutcome::NotPublished);
        assert!(state.current(&facade).await.is_none());
        assert_eq!(state.status(&facade).await.fetched_at_ms, None);
        drop(servers);

        let missing = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(404))
            .expect(2)
            .mount(&missing)
            .await;
        let broken = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .respond_with(ResponseTemplate::new(500))
            .expect(2)
            .mount(&broken)
            .await;
        let partly = RevocationState::for_test(
            pubkey,
            vec![
                format!("{}/revocations.json", missing.uri()),
                format!("{}/revocations.json", broken.uri()),
            ],
        );
        for now_ms in [t0, t0 + 60_000] {
            assert_eq!(
                partly
                    .refresh_if_stale_at(&facade, Duration::from_secs(3), now_ms)
                    .await,
                RefreshOutcome::Failed
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_sends_tauri_config_version_in_user_agent() {
        use wiremock::matchers::header;

        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let expected_version = conf["version"].as_str().unwrap();
        assert_eq!(bundled_app_version(), expected_version);
        assert_ne!(
            expected_version,
            env!("CARGO_PKG_VERSION"),
            "tauri.conf.json 的发版号应与 Cargo.toml 占位版本区分开"
        );
        let expected_ua = format!(
            "{}/{expected_version} ({})",
            petalfall_base::brand::APP_NAME_EN,
            petalfall_base::brand::REPO_URL
        );

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let signer = TestSigner::from_seed([31u8; 32], [31u8; 8]);
        let pubkey = signer.public_key_text();
        let body = sample_list_bytes(1);
        let sig = signer.sign_ed(&body, "timestamp:1700000010\tfile:revocations.json");

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/revocations.json"))
            .and(header("user-agent", expected_ua.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/revocations.json.sig"))
            .and(header("user-agent", expected_ua.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig))
            .expect(1)
            .mount(&server)
            .await;

        let state =
            RevocationState::for_test(pubkey, vec![format!("{}/revocations.json", server.uri())]);
        let outcome = state
            .refresh_if_stale_at(&facade, Duration::from_secs(3), 1_700_000_000_000)
            .await;
        assert_eq!(outcome, RefreshOutcome::Updated { serial: 1 });
    }
}
