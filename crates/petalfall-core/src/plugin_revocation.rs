//! 维护者吊销列表：一份由维护者签名的 JSON，顶层是格式名、单调递增的编号、签发时刻与条目数组。
//!
//! ```json
//! { "format": "petalfall-revocations", "serial": 3, "issued_at": "2026-12-20T08:00:00Z",
//!   "entries": [ { "kind": "plugin_version", "action": "malicious", "id": "…", "versions": ["1.3.0"] } ] }
//! ```
//!
//! 条目是「种类加动作」。不认识的种类整条跳过并记日志、不整份拒收：以后还要往里加种类，整份拒收会让先发出去的版本
//! 从此收不到任何吊销。认识的种类里不认识的动作按最严处理。现在认的是插件的四个种类，它们的字段、匹配与处置在
//! `petalfall_plugin::revocations`。顶层不合规则整份不用，按没取到处理。
//!
//! 签名走 `petalfall_base::sign`（minisign 预哈希），签名文件放在同名地址加 `.minisig` 处，可信注释必须带 `serial`
//! 且与正文一致，编进程序的公钥任一把验过即可。本机原样存着见过的最高编号的那一份与签名，读时重验，验不过当作没有；
//! 取到的编号低于存着的不用（防回放），相等的只刷新取得时刻（取文件的修改时刻）。取不到用缓存，从不因为取不到而拦什么。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petalfall_base::sign::{self, SignError};
use petalfall_plugin::revocations::{PluginListEntry, PluginRevocation, PluginSwitch, parse_entry};
use reqwest::Url;
use serde_json::Value;

use crate::error::Result;
use crate::facade::Petalfall;

/// 顶层 `format` 必须等于它。
pub const REVOCATION_FORMAT: &str = concat!(petalfall_base::app_slug!(), "-revocations");
/// 分发地址上的文件名。
pub const REVOCATION_FILE_NAME: &str = "revocations.json";
/// 正文的读取上限。
pub const REVOCATION_MAX_BYTES: u64 = 1024 * 1024;
/// 签名的读取上限。
pub const REVOCATION_SIGNATURE_MAX_BYTES: u64 = 4096;
/// 本机缓存的目录，相对数据目录。
pub const REVOCATION_DIR: &str = "revocations";
/// 签名放在同名地址加这个后缀处。
pub const SIGNATURE_SUFFIX: &str = ".minisig";
/// 吊销列表的公钥（minisign 公钥的 base64 那一行），任一把验过即可：多编一把就是给备用钥留的位置。
/// 由项目主人生成吊销钥后填进来；空着时不联网、不读缓存，没有任何吊销生效。
pub const REVOCATION_PUBLIC_KEYS: &[&str] = &[];

const LIST_FILE: &str = "list.json";
const LIST_SIGNATURE_FILE: &str = "list.json.minisig";

/// 吊销列表的分发地址，与自更新清单同几处，按顺序问。发出后不改。
pub fn revocation_urls() -> Vec<Url> {
    [
        concat!(
            "https://",
            petalfall_base::app_slug!(),
            ".org/updates/revocations/revocations.json"
        )
        .to_owned(),
        concat!(
            "https://",
            petalfall_base::app_slug!(),
            "-dl-cn.oss-cn-hangzhou.aliyuncs.com/revocations/revocations.json"
        )
        .to_owned(),
        format!(
            "{}/releases/download/revocations/{REVOCATION_FILE_NAME}",
            petalfall_base::brand::REPO_URL
        ),
    ]
    .iter()
    .map(|url| Url::parse(url).expect("吊销列表的分发地址都是合法网址"))
    .collect()
}

/// 验过签、读懂了的吊销列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationList {
    pub serial: u64,
    /// 给人看的签发时刻，原样保留。
    pub issued_at: String,
    pub plugin_revocations: Vec<PluginRevocation>,
    pub plugin_switches: Vec<PluginSwitch>,
}

/// [`RevocationSource::refresh`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationRefresh {
    pub list: RevocationList,
    /// 这次取到了编号更高的列表，或者本机之前没有可用的缓存。只有标为缺陷的条目看它：它们在新列表到来时处置一次。
    pub newer: bool,
}

/// 整份不用的原因。
#[derive(Debug, thiserror::Error)]
pub enum RevocationRejected {
    #[error("吊销列表有 {size} 字节，超过上限")]
    TooLarge { size: usize },
    #[error("吊销列表不是合法的 JSON")]
    NotJson(#[source] serde_json::Error),
    #[error("吊销列表的格式名是 {found}")]
    WrongFormat { found: String },
    #[error("吊销列表缺少 {0}")]
    MissingField(&'static str),
    #[error("吊销列表的签名验不过")]
    Signature(#[from] SignError),
    #[error("吊销列表可信注释里的 serial 是 {signed}，正文里是 {body}")]
    SerialMismatch { signed: String, body: u64 },
}

/// 读正文。签名另由 [`open_revocation_list`] 验。
pub fn parse_revocation_list(
    bytes: &[u8],
) -> std::result::Result<RevocationList, RevocationRejected> {
    if bytes.len() as u64 > REVOCATION_MAX_BYTES {
        return Err(RevocationRejected::TooLarge { size: bytes.len() });
    }
    let value: Value = serde_json::from_slice(bytes).map_err(RevocationRejected::NotJson)?;
    let format = value
        .get("format")
        .and_then(Value::as_str)
        .ok_or(RevocationRejected::MissingField("format"))?;
    if format != REVOCATION_FORMAT {
        return Err(RevocationRejected::WrongFormat {
            found: format.to_owned(),
        });
    }
    let serial = value
        .get("serial")
        .and_then(Value::as_u64)
        .filter(|serial| *serial > 0)
        .ok_or(RevocationRejected::MissingField("serial"))?;
    let issued_at = value
        .get("issued_at")
        .and_then(Value::as_str)
        .ok_or(RevocationRejected::MissingField("issued_at"))?;
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .ok_or(RevocationRejected::MissingField("entries"))?;
    let mut list = RevocationList {
        serial,
        issued_at: issued_at.to_owned(),
        plugin_revocations: Vec::new(),
        plugin_switches: Vec::new(),
    };
    for (position, entry) in entries.iter().enumerate() {
        let Some(entry) = entry.as_object() else {
            tracing::warn!(serial, position, "吊销列表的条目不是对象，跳过");
            continue;
        };
        let kind = entry
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match parse_entry(entry) {
            Some(Ok(PluginListEntry::Revocation(revocation))) => {
                list.plugin_revocations.push(revocation);
            }
            Some(Ok(PluginListEntry::Switch(switch))) => list.plugin_switches.push(switch),
            Some(Err(reason)) => {
                tracing::error!(
                    serial,
                    position,
                    kind,
                    reason,
                    "吊销列表的条目写法不对，跳过"
                );
            }
            None => {
                tracing::warn!(
                    serial,
                    position,
                    kind,
                    "吊销列表里有这一版不认识的种类，跳过"
                );
            }
        }
    }
    Ok(list)
}

/// 验签、核对可信注释里的编号、读正文。
pub fn open_revocation_list(
    public_keys: &[String],
    bytes: &[u8],
    signature: &str,
) -> std::result::Result<RevocationList, RevocationRejected> {
    let mut failure = SignError::Mismatch;
    let mut comment = None;
    for key in public_keys {
        match sign::verify(key, signature, bytes) {
            Ok(verified) => {
                comment = Some(verified);
                break;
            }
            Err(err) => failure = err,
        }
    }
    let comment = comment.ok_or(failure)?;
    let signed = sign::trusted_fields(&comment, &["serial"])?["serial"];
    let list = parse_revocation_list(bytes)?;
    if signed.parse::<u64>().ok() != Some(list.serial) {
        return Err(RevocationRejected::SerialMismatch {
            signed: signed.to_owned(),
            body: list.serial,
        });
    }
    Ok(list)
}

/// 吊销列表从哪取、用哪几把钥验、缓存在哪。生产用 [`Petalfall::revocation_source`]；测试换成本地地址与测试钥。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationSource {
    pub urls: Vec<Url>,
    pub public_keys: Vec<String>,
    pub dir: PathBuf,
}

impl RevocationSource {
    /// 缓存不超过 `max_age` 就直接用缓存，否则逐个地址去取；取到、验过、编号不低于缓存的就存下。都取不到时用缓存。
    /// 没有编进公钥、也没有可用的缓存时为 None。网络与验签的失败只记日志；读写缓存失败照样报错。
    pub async fn refresh(
        &self,
        http: &reqwest::Client,
        max_age: Duration,
    ) -> Result<Option<RevocationRefresh>> {
        if self.public_keys.is_empty() {
            tracing::debug!("此构建没有编进吊销列表的公钥，不取吊销列表");
            return Ok(None);
        }
        let cached = self.load_cache().await?;
        let now = unix_ms(SystemTime::now());
        if let Some((list, fetched_at)) = &cached
            && is_fresh(*fetched_at, now, max_age)
        {
            return Ok(Some(RevocationRefresh {
                list: list.clone(),
                newer: false,
            }));
        }
        let floor = cached.as_ref().map(|(list, _)| list.serial);
        for url in &self.urls {
            let (bytes, signature, list) = match self.fetch(http, url).await {
                Ok(fetched) => fetched,
                Err(reason) => {
                    tracing::warn!(%url, reason, "这一处取不到吊销列表");
                    continue;
                }
            };
            if let Some(floor) = floor
                && list.serial < floor
            {
                tracing::warn!(%url, serial = list.serial, floor, "取到的吊销列表编号低于本机已有的，不用");
                continue;
            }
            self.write_cache(&bytes, &signature).await?;
            let newer = floor.is_none_or(|floor| list.serial > floor);
            tracing::info!(%url, serial = list.serial, newer, "已取到吊销列表");
            return Ok(Some(RevocationRefresh { list, newer }));
        }
        if let Some((list, _)) = &cached {
            tracing::warn!(serial = list.serial, "各处都没取到可用的吊销列表，沿用缓存");
        }
        Ok(cached.map(|(list, _)| RevocationRefresh { list, newer: false }))
    }

    /// 只读本机缓存并重验，不联网、不看缓存新旧。远程开关只记在内存里，重启后要靠它先恢复，不必等到第一次拉取。
    /// 没有编进公钥、缓存不在或验不过时为 None。
    pub async fn cached(&self) -> Result<Option<RevocationList>> {
        if self.public_keys.is_empty() {
            return Ok(None);
        }
        Ok(self.load_cache().await?.map(|(list, _)| list))
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        url: &Url,
    ) -> std::result::Result<(Vec<u8>, String, RevocationList), String> {
        let bytes = get_capped(http, url, REVOCATION_MAX_BYTES).await?;
        let signature_url = Url::parse(&format!("{url}{SIGNATURE_SUFFIX}"))
            .map_err(|err| format!("签名地址无法拼出：{err}"))?;
        let signature = get_capped(http, &signature_url, REVOCATION_SIGNATURE_MAX_BYTES).await?;
        let signature =
            String::from_utf8(signature).map_err(|_| "签名不是 UTF-8 文本".to_owned())?;
        let list = open_revocation_list(&self.public_keys, &bytes, &signature)
            .map_err(|err| petalfall_base::error_with_causes(&err))?;
        Ok((bytes, signature, list))
    }

    /// 读缓存并重验，连同取得时刻。缓存不在、缺签名、验不过都为 None（后两种记日志），下次取到的会覆盖它。
    async fn load_cache(&self) -> Result<Option<(RevocationList, u64)>> {
        let list_path = self.dir.join(LIST_FILE);
        let Some(bytes) = read_if_exists(&list_path).await? else {
            return Ok(None);
        };
        let Some(signature) = read_if_exists(&self.dir.join(LIST_SIGNATURE_FILE)).await? else {
            tracing::warn!(path = %list_path.display(), "吊销列表的缓存缺签名，当作没有缓存");
            return Ok(None);
        };
        let fetched_at = modified_ms(&list_path).await?;
        let opened = String::from_utf8(signature)
            .map_err(|_| "签名不是 UTF-8 文本".to_owned())
            .and_then(|signature| {
                open_revocation_list(&self.public_keys, &bytes, &signature)
                    .map_err(|err| petalfall_base::error_with_causes(&err))
            });
        match opened {
            Ok(list) => Ok(Some((list, fetched_at))),
            Err(reason) => {
                tracing::warn!(path = %list_path.display(), reason, "吊销列表的缓存验不过，当作没有缓存");
                Ok(None)
            }
        }
    }

    /// 先写签名、后写正文：正文的修改时刻就是这次的取得时刻。两步之间断掉，两份对不上，下次读时验不过、重新去取。
    async fn write_cache(&self, bytes: &[u8], signature: &str) -> Result<()> {
        petalfall_base::fs::atomic_write(self.dir.join(LIST_SIGNATURE_FILE), signature.as_bytes())
            .await?;
        petalfall_base::fs::atomic_write(self.dir.join(LIST_FILE), bytes).await?;
        Ok(())
    }
}

impl Petalfall {
    /// 编进程序的分发地址与公钥，缓存在数据目录的 `revocations/` 下。
    pub fn revocation_source(&self) -> RevocationSource {
        RevocationSource {
            urls: revocation_urls(),
            public_keys: REVOCATION_PUBLIC_KEYS
                .iter()
                .map(|key| (*key).to_owned())
                .collect(),
            dir: self.data_dir().join(REVOCATION_DIR),
        }
    }

    /// 见 [`RevocationSource::refresh`]。用自更新的客户端：跳转只跟到 https，GitHub 上的那一处要跳到它的对象存储。
    pub async fn refresh_revocations(
        &self,
        max_age: Duration,
    ) -> Result<Option<RevocationRefresh>> {
        self.revocation_source()
            .refresh(&self.http_update(), max_age)
            .await
    }

    /// 见 [`RevocationSource::cached`]。
    pub async fn cached_revocations(&self) -> Result<Option<RevocationList>> {
        self.revocation_source().cached().await
    }
}

async fn get_capped(
    http: &reqwest::Client,
    url: &Url,
    limit: u64,
) -> std::result::Result<Vec<u8>, String> {
    let response = http
        .get(url.clone())
        .send()
        .await
        .map_err(|err| petalfall_base::error_with_causes(&err))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{url} 返回 {status}"));
    }
    petalfall_base::http::read_body_capped(response, limit)
        .await
        .map_err(|err| petalfall_base::error_with_causes(&err))
}

async fn read_if_exists(path: &Path) -> Result<Option<Vec<u8>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

async fn modified_ms(path: &Path) -> Result<u64> {
    let io = |source| petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    };
    let modified = tokio::fs::metadata(path)
        .await
        .map_err(io)?
        .modified()
        .map_err(io)?;
    Ok(unix_ms(modified))
}

/// 早于 1970 年的时刻记成 0：缓存因此显得很旧、会重新去取，偏向安全的一边。
fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// 时钟被往回拨过（现在早于取得时刻）时不算新鲜：宁可多取一次，也不让缓存一直冒充新的。
fn is_fresh(fetched_at: u64, now: u64, max_age: Duration) -> bool {
    let max_age = u64::try_from(max_age.as_millis()).unwrap_or(u64::MAX);
    now.checked_sub(fetched_at).is_some_and(|age| age < max_age)
}

#[cfg(test)]
mod tests {
    use petalfall_plugin::revocations::{RevocationTarget, Severity};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    // 与 petalfall-base sign.rs 测试同一对钥；签名由一次性脚本按 minisign 的格式生成（预哈希）。
    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const KEY_B: &str = "RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X";
    const REV_A3: &str = r#"{"format":"petalfall-revocations","serial":3,"issued_at":"2026-12-20T08:00:00Z","entries":[{"kind":"plugin_version","action":"malicious","id":"org.example.notice-board","versions":["1.4.0"]},{"kind":"plugin_package","action":"defect","sha256":"EFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEF"},{"kind":"plugin_switch","action":"off","launcher_versions":{"from":"1.1.0-dev.1","to":"1.1.0-dev.5"}},{"kind":"project","action":"block","platform":"modrinth","project_id":"AANobbMI"}]}"#;
    const REV_A3_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCKSBBvoW7kQ4+dZWqecVzqePaLS78ghiJCrw78FH7PF/IEd93qZTCOMx1WlX5WHcOeAjxw0cA/+4tjlLmFzUVwQ=\ntrusted comment: timestamp:1766217600\tserial:3\nntmGIBKV2+LlDWloCz2bcCzTgzblL9Xlel6OVJ8x5lWrcMInpDeGs1LqWJmzko7KP+9c1prsnOwEkn8NYB8xAA==\n";
    const REV_A2: &str = r#"{"format":"petalfall-revocations","serial":2,"issued_at":"2026-12-10T08:00:00Z","entries":[]}"#;
    const REV_A2_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCE8RgbPWiKreF6eR9DaTC2dmKF1H6LEoV8eR2Rfyx74L1O3Kb8RvUaMADm6IC1nEE2CKssMIyFaj/MN0y+jhMAw=\ntrusted comment: serial:2\njZxiDywI0bp3zQB0pYRoorlmSsbgQZg8DbVhBH/RVI6SO+MWb/GAhtr0s4zWW6/dSW+4lEUOzplcbYVTUzJaBQ==\n";

    const LIST_PATH: &str = "/revocations/revocations.json";
    const SIG_PATH: &str = "/revocations/revocations.json.minisig";

    async fn serve(server: &MockServer, body: &str, signature: &str) {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path(LIST_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(SIG_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_string(signature))
            .mount(server)
            .await;
    }

    fn source(server: &MockServer, dir: &Path, keys: &[&str]) -> RevocationSource {
        RevocationSource {
            urls: vec![
                Url::parse(&format!("{}/missing/revocations.json", server.uri())).unwrap(),
                Url::parse(&format!("{}{LIST_PATH}", server.uri())).unwrap(),
            ],
            public_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            dir: dir.to_owned(),
        }
    }

    fn http() -> reqwest::Client {
        petalfall_base::http::build_client().unwrap()
    }

    #[test]
    fn plugin_kinds_are_read_and_unknown_kinds_skipped() {
        let list = parse_revocation_list(REV_A3.as_bytes()).unwrap();
        assert_eq!(list.serial, 3);
        assert_eq!(list.issued_at, "2026-12-20T08:00:00Z");
        let [malicious, defect] = list.plugin_revocations.as_slice() else {
            panic!("应认出两条撤回：{:?}", list.plugin_revocations);
        };
        assert_eq!(malicious.severity, Severity::Malicious);
        let RevocationTarget::Version { id, versions } = &malicious.target else {
            panic!("第一条应按版本撤回：{malicious:?}");
        };
        assert_eq!(id, "org.example.notice-board");
        assert_eq!(
            versions.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["1.4.0"]
        );
        assert_eq!(
            *defect,
            PluginRevocation {
                severity: Severity::Defect,
                target: RevocationTarget::Package {
                    sha256: "ef".repeat(32),
                },
            }
        );
        let [switch] = list.plugin_switches.as_slice() else {
            panic!("应认出一个开关：{:?}", list.plugin_switches);
        };
        assert_eq!(
            (
                switch.from.as_ref().map(ToString::to_string),
                switch.to.as_ref().map(ToString::to_string)
            ),
            (
                Some("1.1.0-dev.1".to_owned()),
                Some("1.1.0-dev.5".to_owned())
            )
        );
    }

    #[test]
    fn malformed_entries_are_skipped_but_a_bad_envelope_is_refused() {
        let list = parse_revocation_list(
            br#"{"format":"petalfall-revocations","serial":9,"issued_at":"x","extra":1,"entries":[
                "not an object",
                {"kind":"plugin_package","sha256":"short"},
                {"kind":"plugin_publisher","action":"unheard-of","publisher_key_sha256":"56475aa75463474c0285df5dbf2bcab73da651358839e9b77481b2eab107708c"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            list.plugin_revocations,
            [PluginRevocation {
                severity: Severity::Malicious,
                target: RevocationTarget::Publisher {
                    key_sha256: "56475aa75463474c0285df5dbf2bcab73da651358839e9b77481b2eab107708c"
                        .into(),
                },
            }]
        );

        for (bytes, expected) in [
            (
                br#"{"format":"other","serial":1,"issued_at":"x","entries":[]}"#.as_slice(),
                "format",
            ),
            (
                br#"{"format":"petalfall-revocations","serial":0,"issued_at":"x","entries":[]}"#,
                "serial",
            ),
            (
                br#"{"format":"petalfall-revocations","serial":1,"issued_at":"x"}"#,
                "entries",
            ),
            (b"[]", "format"),
        ] {
            let err = parse_revocation_list(bytes).unwrap_err();
            assert!(
                matches!(
                    (&err, expected),
                    (RevocationRejected::WrongFormat { .. }, "format")
                        | (RevocationRejected::MissingField("format"), "format")
                        | (RevocationRejected::MissingField("serial"), "serial")
                        | (RevocationRejected::MissingField("entries"), "entries")
                ),
                "{err:?}"
            );
        }
        assert!(matches!(
            parse_revocation_list(&vec![b' '; REVOCATION_MAX_BYTES as usize + 1]),
            Err(RevocationRejected::TooLarge { .. })
        ));
    }

    #[test]
    fn signature_must_verify_and_carry_the_same_serial() {
        let keys = [KEY_A.to_owned()];
        assert_eq!(
            open_revocation_list(&keys, REV_A3.as_bytes(), REV_A3_SIG)
                .unwrap()
                .serial,
            3
        );
        assert!(matches!(
            open_revocation_list(&[KEY_B.to_owned()], REV_A3.as_bytes(), REV_A3_SIG),
            Err(RevocationRejected::Signature(SignError::Mismatch))
        ));
        assert!(matches!(
            open_revocation_list(&keys, REV_A3.as_bytes(), REV_A2_SIG),
            Err(RevocationRejected::Signature(SignError::Mismatch))
        ));
        // 换钥时两把都编进去，任一把验过即可。
        assert!(
            open_revocation_list(
                &[KEY_B.to_owned(), KEY_A.to_owned()],
                REV_A2.as_bytes(),
                REV_A2_SIG
            )
            .is_ok()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fetched_list_is_cached_replays_are_refused_and_tampering_drops_the_cache() {
        let server = MockServer::start().await;
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join(REVOCATION_DIR);
        let revocations = source(&server, &dir, &[KEY_A]);

        serve(&server, REV_A3, REV_A3_SIG).await;
        let first = revocations
            .refresh(&http(), Duration::ZERO)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((first.list.serial, first.newer), (3, true));
        assert_eq!(
            std::fs::read(dir.join(LIST_FILE)).unwrap(),
            REV_A3.as_bytes()
        );
        // 只读缓存的那条路同样重验，没有编进公钥时不读。
        assert_eq!(
            revocations.cached().await.unwrap(),
            Some(first.list.clone())
        );
        assert_eq!(source(&server, &dir, &[]).cached().await.unwrap(), None);
        assert_eq!(
            source(&server, &dir, &[KEY_B]).cached().await.unwrap(),
            None
        );

        // 缓存新鲜时不联网。
        server.reset().await;
        let cached = revocations
            .refresh(&http(), Duration::MAX)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((cached.list.serial, cached.newer), (3, false));
        assert!(server.received_requests().await.unwrap().is_empty());

        // 同一份再取一次：不算更新的。
        serve(&server, REV_A3, REV_A3_SIG).await;
        let same = revocations
            .refresh(&http(), Duration::ZERO)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((same.list.serial, same.newer), (3, false));

        // 编号更低的回放不用，沿用缓存。
        serve(&server, REV_A2, REV_A2_SIG).await;
        let replayed = revocations
            .refresh(&http(), Duration::ZERO)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((replayed.list.serial, replayed.newer), (3, false));
        assert_eq!(
            std::fs::read(dir.join(LIST_FILE)).unwrap(),
            REV_A3.as_bytes()
        );

        // 缓存被改一个字节：当作没有，于是编号更低的那份也能用，并且算新的。
        let mut tampered = std::fs::read(dir.join(LIST_FILE)).unwrap();
        tampered[20] ^= 1;
        std::fs::write(dir.join(LIST_FILE), tampered).unwrap();
        let after_tamper = revocations
            .refresh(&http(), Duration::MAX)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((after_tamper.list.serial, after_tamper.newer), (2, true));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreachable_or_unverifiable_lists_change_nothing() {
        let server = MockServer::start().await;
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join(REVOCATION_DIR);

        // 没有缓存、各处都取不到或验不过：没有列表，不报错。
        assert_eq!(
            source(&server, &dir, &[KEY_A])
                .refresh(&http(), Duration::ZERO)
                .await
                .unwrap(),
            None
        );
        serve(&server, REV_A3, REV_A2_SIG).await;
        assert_eq!(
            source(&server, &dir, &[KEY_A])
                .refresh(&http(), Duration::ZERO)
                .await
                .unwrap(),
            None
        );
        assert!(!dir.join(LIST_FILE).exists());

        // 没有编进公钥时连请求都不发。
        server.reset().await;
        serve(&server, REV_A3, REV_A3_SIG).await;
        assert_eq!(
            source(&server, &dir, &[])
                .refresh(&http(), Duration::ZERO)
                .await
                .unwrap(),
            None
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn official_addresses_sit_next_to_the_update_manifests() {
        assert_eq!(REVOCATION_FORMAT, "petalfall-revocations");
        assert_eq!(
            revocation_urls()
                .iter()
                .map(Url::as_str)
                .collect::<Vec<_>>(),
            [
                "https://petalfall.org/updates/revocations/revocations.json",
                "https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/revocations/revocations.json",
                "https://github.com/ShinoyukiMiyako/Petalfall/releases/download/revocations/revocations.json",
            ]
        );
    }
}
