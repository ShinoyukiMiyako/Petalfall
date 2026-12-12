//! 插件索引：从编进程序的两处地址取 `index.json` 与同名 `.minisig`，任一处取到并验过即可。
//!
//! 验签用编进程序的索引公钥（任一把验过即可），可信注释必须带 `serial` 且与正文一致；编号低于本机缓存的不用，防有人
//! 拿旧索引回放。验过的原样缓存在 `plugins/cache/`，读时重验，验不过当作没有缓存；缓存的取得时刻取文件的修改时刻。
//! 正文里不认识的字段忽略，以后只往里加可选字段。包只从编进程序的主机白名单下、只收 https、不跟跳转，按索引给的
//! sha256 与大小核对，大小超过 8 MiB 的直接拒。
//!
//! 正文的形状（`index_version` 恒为 1）：
//! `{ "index_version": 1, "serial": <正整数>, "generated_at": <Unix 毫秒>, "plugins": [ { "id", "name", "description",
//! "publisher_key", "repository"?, "license", "versions": [ { "version", "api", "published_at": <Unix 毫秒>,
//! "sha256", "size", "urls": [...] } ] } ] }`。

use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petalfall_base::http::{
    BodyReadError, HttpConfig, build_manual_redirect_client_with, read_body_capped,
};
use petalfall_base::sign::{self, SignError};
use petalfall_release::order::compare_versions;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use url::Url;

use crate::launcher::{BoxFuture, LauncherServices};
use crate::manifest::PluginId;
use crate::model::{
    IndexEntry, IndexEntryView, IndexLatest, IndexSnapshot, IndexVersion, IndexView, PluginError,
};
use crate::paths::PluginPaths;
use crate::system::{PluginIndex, PluginSystem};

/// 索引的地址，按顺序问。发出后不改。
pub const INDEX_ENDPOINTS: [&str; 2] = [
    concat!(
        "https://",
        petalfall_base::app_slug!(),
        ".org/plugins/v1/index.json"
    ),
    concat!(
        "https://",
        petalfall_base::app_slug!(),
        "-dl-cn.oss-cn-hangzhou.aliyuncs.com/plugins/v1/index.json"
    ),
];

/// 索引公钥（minisign 公钥的 base64 那一行），任一把验过即可：多编一把就是给备用钥留的位置。
/// 空着时不联网，取索引一律报索引不可用。现在这一把的密钥号是 D4C1ECB472573FE1，与索引仓库的 `keys/index.pub` 是同一把：
/// 它编在每个已装的程序里，换掉之后旧版本就不认新索引，要换钥先把新钥加进来发一版、再撤旧钥。
pub const INDEX_PUBLIC_KEYS: &[&str] =
    &["RWThP1dytOzB1Bd+A0uIKXbxoD7Xt+jfWg+gjc4CR1kjWezt6J6WWPdc"];

/// 插件包只从这几个主机下载，与自更新的分发主机同一批。
pub const PACKAGE_HOSTS: [&str; 4] = [
    concat!(petalfall_base::app_slug!(), ".org"),
    concat!("dl.", petalfall_base::app_slug!(), ".org"),
    concat!(
        petalfall_base::app_slug!(),
        "-dl-cn.oss-cn-hangzhou.aliyuncs.com"
    ),
    concat!(
        petalfall_base::app_slug!(),
        "-dl.oss-cn-hongkong.aliyuncs.com"
    ),
];

/// 签名放在同名地址加这个后缀处。
pub const SIGNATURE_SUFFIX: &str = ".minisig";
/// 正文自带的格式版本，恒为 1：以后只加可选字段。
pub const INDEX_FORMAT_VERSION: u64 = 1;
/// 插件包的大小上限，与包本身的校验同一个数。
pub const PACKAGE_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// 「插件」分区浏览索引、不强制刷新时缓存的有效期。
pub const BROWSE_MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// 索引正文的读取上限：只防被劫持的线路回来一个超大响应，正常的索引只有几十 KB。
const INDEX_MAX_BYTES: u64 = 4 * 1024 * 1024;
const SIGNATURE_MAX_BYTES: u64 = 4096;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// 索引从哪取、包从哪下、用哪几把钥验。生产用 [`IndexSources::official`]；测试换成本地地址与测试钥。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSources {
    pub endpoints: Vec<Url>,
    pub public_keys: Vec<String>,
    /// 包下载允许的主机，精确匹配。
    pub package_hosts: Vec<String>,
    /// 包地址只收 https。生产恒为真；本地起的测试服务只有 http。
    pub https_only: bool,
}

impl IndexSources {
    pub fn official() -> Self {
        Self {
            endpoints: INDEX_ENDPOINTS
                .iter()
                .map(|endpoint| Url::parse(endpoint).expect("编进程序的索引地址都是合法网址"))
                .collect(),
            public_keys: INDEX_PUBLIC_KEYS
                .iter()
                .map(|key| (*key).to_owned())
                .collect(),
            package_hosts: PACKAGE_HOSTS
                .iter()
                .map(|host| (*host).to_owned())
                .collect(),
            https_only: true,
        }
    }
}

/// [`PluginIndex`] 的实现，外壳 setup 里经 `PluginSystem::install_index` 装上。
pub struct IndexClient {
    sources: IndexSources,
    paths: PluginPaths,
    app_version: String,
    launcher: Arc<dyn LauncherServices>,
    /// 最近一次验过的索引。
    snapshot: StdMutex<Option<IndexSnapshot>>,
    /// 同一时刻只刷新一次：后台定时与打开「插件」分区撞在一起时，后到的等前一次做完，多半直接用上它的结果。
    refreshing: Mutex<()>,
}

impl IndexClient {
    /// 不读盘、不联网：冷启动只读登记表，缓存留到第一次刷新时再读。
    pub fn new(
        sources: IndexSources,
        paths: PluginPaths,
        app_version: &semver::Version,
        launcher: Arc<dyn LauncherServices>,
    ) -> Self {
        Self {
            sources,
            paths,
            app_version: app_version.to_string(),
            launcher,
            snapshot: StdMutex::new(None),
            refreshing: Mutex::new(()),
        }
    }

    fn remembered(&self) -> Option<IndexSnapshot> {
        self.snapshot
            .lock()
            .expect("索引快照的锁里不会 panic")
            .clone()
    }

    fn remember(&self, snapshot: IndexSnapshot) {
        *self.snapshot.lock().expect("索引快照的锁里不会 panic") = Some(snapshot);
    }

    /// 每次联网现取一个客户端：代理设置随时可能被用户改掉。不跟跳转，3xx 当作这一处取不到。
    fn http_client(&self) -> Result<reqwest::Client, PluginError> {
        let config = HttpConfig {
            proxy: self.launcher.proxy_setting(),
            total_timeout: Some(REQUEST_TIMEOUT),
            ..HttpConfig::for_app_version(&self.app_version)
        };
        Ok(build_manual_redirect_client_with(&config)?)
    }

    async fn refresh_now(&self, max_age: Duration) -> Result<IndexSnapshot, PluginError> {
        if self.sources.public_keys.is_empty() {
            return Err(PluginError::IndexUnavailable {
                reason: "此构建没有编进插件索引的公钥".to_owned(),
            });
        }
        let _turn = self.refreshing.lock().await;
        if self.remembered().is_none()
            && let Some(cached) = self.load_cache().await?
        {
            self.remember(cached);
        }
        let current = self.remembered();
        let now = unix_ms(SystemTime::now());
        if let Some(snapshot) = &current
            && is_fresh(snapshot.fetched_at, now, max_age)
        {
            return Ok(snapshot.clone());
        }
        let floor = current.as_ref().map(|snapshot| snapshot.serial);
        let client = self.http_client()?;
        let mut failures = Vec::new();
        for endpoint in &self.sources.endpoints {
            let fetched = match self.fetch_from(&client, endpoint).await {
                Ok(fetched) => fetched,
                Err(reason) => {
                    tracing::warn!(%endpoint, reason, "这一处取不到插件索引");
                    failures.push(format!("{endpoint}：{reason}"));
                    continue;
                }
            };
            if let Some(floor) = floor
                && fetched.opened.serial < floor
            {
                tracing::warn!(%endpoint, serial = fetched.opened.serial, floor, "取到的插件索引编号低于本机已有的，不用");
                failures.push(format!(
                    "{endpoint}：编号 {} 低于本机已有的 {floor}",
                    fetched.opened.serial
                ));
                continue;
            }
            self.write_cache(&fetched.body, &fetched.signature).await?;
            let snapshot = fetched.opened.into_snapshot(now, false);
            tracing::info!(%endpoint, serial = snapshot.serial, plugins = snapshot.entries.len(), "已更新插件索引");
            self.remember(snapshot.clone());
            return Ok(snapshot);
        }
        match current {
            Some(cached) => {
                tracing::warn!(
                    serial = cached.serial,
                    "各处都没取到可用的插件索引，沿用缓存"
                );
                Ok(IndexSnapshot {
                    stale: true,
                    ..cached
                })
            }
            None => Err(PluginError::IndexUnavailable {
                reason: failures.join("；"),
            }),
        }
    }

    async fn fetch_from(
        &self,
        client: &reqwest::Client,
        endpoint: &Url,
    ) -> Result<Fetched, String> {
        let body = get_capped(client, endpoint, INDEX_MAX_BYTES).await?;
        let signature_url = Url::parse(&format!("{endpoint}{SIGNATURE_SUFFIX}"))
            .map_err(|err| format!("签名地址无法拼出：{err}"))?;
        let signature = get_capped(client, &signature_url, SIGNATURE_MAX_BYTES).await?;
        let signature =
            String::from_utf8(signature).map_err(|_| "签名不是 UTF-8 文本".to_owned())?;
        let opened = open_index(&self.sources.public_keys, &body, &signature)
            .map_err(|err| err.to_string())?;
        Ok(Fetched {
            opened,
            body,
            signature,
        })
    }

    /// 读缓存并重验。缓存不在为 None；验不过、读不懂也为 None（记日志），下次取到的会覆盖它。读盘本身失败照样报错。
    async fn load_cache(&self) -> Result<Option<IndexSnapshot>, PluginError> {
        let body_path = self.paths.index_cache();
        let Some(body) = read_if_exists(&body_path).await? else {
            return Ok(None);
        };
        let Some(signature) = read_if_exists(&self.paths.index_cache_sig()).await? else {
            tracing::warn!(path = %body_path.display(), "插件索引的缓存缺签名，当作没有缓存");
            return Ok(None);
        };
        let fetched_at = modified_ms(&body_path).await?;
        let opened = String::from_utf8(signature)
            .map_err(|_| "签名不是 UTF-8 文本".to_owned())
            .and_then(|signature| {
                open_index(&self.sources.public_keys, &body, &signature)
                    .map_err(|err| err.to_string())
            });
        match opened {
            Ok(opened) => Ok(Some(opened.into_snapshot(fetched_at, false))),
            Err(reason) => {
                tracing::warn!(path = %body_path.display(), reason, "插件索引的缓存验不过，当作没有缓存");
                Ok(None)
            }
        }
    }

    /// 先写签名、后写正文：正文的修改时刻就是这次的取得时刻。两步之间断掉，两份对不上，下次读时验不过、重新去取。
    async fn write_cache(&self, body: &[u8], signature: &str) -> Result<(), PluginError> {
        petalfall_base::fs::atomic_write(self.paths.index_cache_sig(), signature.as_bytes())
            .await?;
        petalfall_base::fs::atomic_write(self.paths.index_cache(), body).await?;
        Ok(())
    }

    async fn download_now(&self, version: &IndexVersion) -> Result<Vec<u8>, PluginError> {
        if version.size > PACKAGE_MAX_BYTES {
            return Err(PluginError::PackageInvalid {
                reason: format!(
                    "插件 {} {} 的包有 {} 字节，超过 {PACKAGE_MAX_BYTES} 字节的上限",
                    version.id, version.version, version.size
                ),
            });
        }
        let client = self.http_client()?;
        let mut failures = Vec::new();
        let mut refused = false;
        for raw in &version.urls {
            let attempt = match self.package_url(raw) {
                Ok(url) => fetch_package(&client, &url, version).await,
                Err(reason) => Err(PackageFailure::Refused(reason)),
            };
            match attempt {
                Ok(bytes) => return Ok(bytes),
                Err(failure) => {
                    let (reason, was_refused) = match failure {
                        PackageFailure::Network(reason) => (reason, false),
                        PackageFailure::Refused(reason) => (reason, true),
                    };
                    tracing::warn!(id = %version.id, version = %version.version, url = raw, reason, "这一处下不到插件包");
                    refused |= was_refused;
                    failures.push(format!("{raw}：{reason}"));
                }
            }
        }
        if failures.is_empty() {
            return Err(PluginError::PackageInvalid {
                reason: format!(
                    "索引没有给出插件 {} {} 的下载地址",
                    version.id, version.version
                ),
            });
        }
        let reason = failures.join("；");
        // 有一处给的东西对不上索引，就说成包无效：那不是网络的问题，换个时候再试也一样。
        Err(if refused {
            PluginError::PackageInvalid { reason }
        } else {
            PluginError::IndexUnavailable { reason }
        })
    }

    fn package_url(&self, raw: &str) -> Result<Url, String> {
        let url = Url::parse(raw).map_err(|err| format!("地址无法解析：{err}"))?;
        if self.sources.https_only && url.scheme() != "https" {
            return Err("只从 https 地址下载插件包".to_owned());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("地址不能带用户名与口令".to_owned());
        }
        let host = url.host_str().ok_or("地址没有主机")?;
        if !self
            .sources
            .package_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
        {
            return Err(format!("主机 {host} 不在插件包的下载白名单里"));
        }
        Ok(url)
    }
}

impl PluginIndex for IndexClient {
    fn refresh(&self, max_age: Duration) -> BoxFuture<'_, Result<IndexSnapshot, PluginError>> {
        Box::pin(self.refresh_now(max_age))
    }

    fn cached(&self) -> Option<IndexSnapshot> {
        self.remembered()
    }

    fn download<'a>(
        &'a self,
        version: &'a IndexVersion,
    ) -> BoxFuture<'a, Result<Vec<u8>, PluginError>> {
        Box::pin(self.download_now(version))
    }
}

impl PluginSystem {
    /// 「插件」分区的索引浏览：`refresh` 为真时强制去取，否则缓存不超过 10 分钟就直接用。取不到时用缓存并标 stale，
    /// 从没取到过才报索引不可用。
    pub async fn index_view(&self, refresh: bool) -> Result<IndexView, PluginError> {
        self.ensure_running().await?;
        let max_age = if refresh {
            Duration::ZERO
        } else {
            BROWSE_MAX_AGE
        };
        let snapshot = self.index().refresh(max_age).await?;
        let api_level = self.gate().api_level;
        let mut entries = Vec::with_capacity(snapshot.entries.len());
        for entry in &snapshot.entries {
            let installed_version = match self.entry(&entry.id).await {
                Ok(installed) => Some(installed.version),
                Err(PluginError::NotFound { .. }) => None,
                Err(err) => return Err(err),
            };
            entries.push(entry_view(entry, api_level, installed_version)?);
        }
        Ok(IndexView {
            updated_at: Some(snapshot.fetched_at),
            stale: snapshot.stale,
            entries,
        })
    }
}

/// `latest` 取本机够得着的最高版本；索引里最新的一版要更高的接口级别时标 `needs_newer_launcher`，够得着的旧版照样可装。
fn entry_view(
    entry: &IndexEntry,
    api_level: u32,
    installed_version: Option<String>,
) -> Result<IndexEntryView, PluginError> {
    let newest = entry
        .versions
        .iter()
        .max_by(|a, b| compare_versions(&a.version, &b.version));
    Ok(IndexEntryView {
        id: entry.id.clone(),
        name: entry.name.clone(),
        description: entry.description.clone(),
        license: entry.license.clone(),
        repository: entry.repository.clone(),
        publisher_fingerprint: sign::fingerprint(&entry.publisher_key)?,
        latest: entry.latest_reachable(api_level).map(|latest| IndexLatest {
            version: latest.version.to_string(),
            api: latest.api,
            published_at: latest.published_at,
            size: latest.size,
        }),
        needs_newer_launcher: newest.is_some_and(|newest| newest.api > api_level),
        installed_version,
    })
}

/// 验过的正文与它的原始字节，存缓存用。
struct Fetched {
    opened: Opened,
    body: Vec<u8>,
    signature: String,
}

struct Opened {
    serial: u64,
    generated_at: u64,
    entries: Vec<IndexEntry>,
}

impl Opened {
    fn into_snapshot(self, fetched_at: u64, stale: bool) -> IndexSnapshot {
        IndexSnapshot {
            serial: self.serial,
            generated_at: self.generated_at,
            fetched_at,
            stale,
            entries: self.entries,
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum IndexRejected {
    #[error("签名验不过：{0}")]
    Signature(#[from] SignError),
    #[error("可信注释里的 serial 不是整数：{0}")]
    SerialText(String),
    #[error("可信注释里的 serial 是 {signed}，正文里是 {body}")]
    SerialMismatch { signed: u64, body: u64 },
    #[error("正文无法解析：{0}")]
    Malformed(String),
    #[error("正文的格式版本 {0} 不受支持")]
    FormatVersion(u64),
}

#[derive(Deserialize)]
struct WireIndex {
    index_version: u64,
    serial: u64,
    generated_at: u64,
    plugins: Vec<WireEntry>,
}

#[derive(Deserialize)]
struct WireEntry {
    id: String,
    name: String,
    description: String,
    publisher_key: String,
    #[serde(default)]
    repository: Option<String>,
    license: String,
    versions: Vec<WireVersion>,
}

#[derive(Deserialize)]
struct WireVersion {
    version: String,
    api: u32,
    published_at: u64,
    sha256: String,
    size: u64,
    urls: Vec<String>,
}

/// 验签、核对可信注释里的编号、解析正文。索引由维护者签名、CI 生成，哪一条写坏了都整份不用，退回缓存。
fn open_index(keys: &[String], body: &[u8], signature: &str) -> Result<Opened, IndexRejected> {
    let comment = verify_any(keys, signature, body)?;
    let fields = sign::trusted_fields(&comment, &["serial"])?;
    let signed: u64 = fields["serial"]
        .parse()
        .map_err(|_| IndexRejected::SerialText(fields["serial"].to_owned()))?;
    let wire: WireIndex =
        serde_json::from_slice(body).map_err(|err| IndexRejected::Malformed(err.to_string()))?;
    if wire.index_version != INDEX_FORMAT_VERSION {
        return Err(IndexRejected::FormatVersion(wire.index_version));
    }
    if wire.serial != signed {
        return Err(IndexRejected::SerialMismatch {
            signed,
            body: wire.serial,
        });
    }
    let entries = wire
        .plugins
        .into_iter()
        .map(entry_from_wire)
        .collect::<Result<_, _>>()
        .map_err(IndexRejected::Malformed)?;
    Ok(Opened {
        serial: wire.serial,
        generated_at: wire.generated_at,
        entries,
    })
}

/// 任一把钥验过即可；都不过时交回最后一把的错误。
fn verify_any(keys: &[String], signature: &str, body: &[u8]) -> Result<String, SignError> {
    let mut last = SignError::Mismatch;
    for key in keys {
        match sign::verify(key, signature, body) {
            Ok(comment) => return Ok(comment),
            Err(err) => last = err,
        }
    }
    Err(last)
}

fn entry_from_wire(wire: WireEntry) -> Result<IndexEntry, String> {
    let WireEntry {
        id,
        name,
        description,
        publisher_key,
        repository,
        license,
        versions,
    } = wire;
    PluginId::parse(&id).map_err(|err| format!("插件 id {id} 不合规：{err}"))?;
    sign::key_sha256(&publisher_key)
        .map_err(|err| format!("插件 {id} 的发布者公钥无法解析：{err}"))?;
    let versions = versions
        .into_iter()
        .map(|version| version_from_wire(&id, version))
        .collect::<Result<_, _>>()?;
    Ok(IndexEntry {
        id,
        name,
        description,
        publisher_key,
        repository,
        license,
        versions,
    })
}

fn version_from_wire(id: &str, wire: WireVersion) -> Result<IndexVersion, String> {
    let version = semver::Version::parse(&wire.version)
        .map_err(|err| format!("插件 {id} 的版本号 {} 无法解析：{err}", wire.version))?;
    if !is_sha256_hex(&wire.sha256) {
        return Err(format!("插件 {id} {version} 的 sha256 不是 64 位十六进制"));
    }
    Ok(IndexVersion {
        id: id.to_owned(),
        version,
        api: wire.api,
        published_at: wire.published_at,
        sha256: wire.sha256.to_ascii_lowercase(),
        size: wire.size,
        urls: wire.urls,
    })
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

enum PackageFailure {
    /// 连不上、状态码不对：换个时候可能就好了。
    Network(String),
    /// 地址不在白名单里，或者下到的与索引对不上。
    Refused(String),
}

async fn fetch_package(
    client: &reqwest::Client,
    url: &Url,
    version: &IndexVersion,
) -> Result<Vec<u8>, PackageFailure> {
    let response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|err| PackageFailure::Network(petalfall_base::error_with_causes(&err)))?;
    let status = response.status();
    if !status.is_success() {
        return Err(PackageFailure::Network(format!("返回 {status}")));
    }
    let bytes = read_body_capped(response, version.size)
        .await
        .map_err(|err| match err {
            BodyReadError::TooLarge { .. } => {
                PackageFailure::Refused(format!("大小超过索引写的 {} 字节", version.size))
            }
            BodyReadError::Transport(err) => {
                PackageFailure::Network(petalfall_base::error_with_causes(&err))
            }
        })?;
    if bytes.len() as u64 != version.size {
        return Err(PackageFailure::Refused(format!(
            "大小是 {} 字节，索引写的是 {} 字节",
            bytes.len(),
            version.size
        )));
    }
    let actual = sha256_hex(&bytes);
    if actual != version.sha256 {
        return Err(PackageFailure::Refused(format!(
            "sha256 是 {actual}，索引写的是 {}",
            version.sha256
        )));
    }
    Ok(bytes)
}

async fn get_capped(client: &reqwest::Client, url: &Url, limit: u64) -> Result<Vec<u8>, String> {
    let response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|err| petalfall_base::error_with_causes(&err))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{url} 返回 {status}"));
    }
    read_body_capped(response, limit)
        .await
        .map_err(|err| petalfall_base::error_with_causes(&err))
}

async fn read_if_exists(path: &Path) -> Result<Option<Vec<u8>>, PluginError> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(PluginError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

async fn modified_ms(path: &Path) -> Result<u64, PluginError> {
    let io = |source| PluginError::Io {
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
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;

    use petalfall_base::proxy::ProxySetting;

    use super::*;
    use crate::host::{InstanceDetail, InstanceInfo};
    use crate::launcher::LauncherError;
    use crate::model::PluginEvent;
    use crate::registry::{Registry, RegistryEntry, source};
    use crate::system::PluginSystemConfig;

    // 与 petalfall-base sign.rs 测试同一对钥；签名由一次性脚本按 minisign 的格式生成（预哈希）。
    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const KEY_B: &str = "RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X";
    const INDEX_A5: &str = r#"{"index_version":1,"serial":5,"generated_at":1733000000000,"plugins":[{"id":"org.example.notice-board","name":"服务器公告板","description":"显示服务器公告。","publisher_key":"RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X","repository":"https://example.org/notice-board","license":"MIT","versions":[{"version":"1.4.0","api":1,"published_at":1732000000000,"sha256":"abababababababababababababababababababababababababababababababab","size":12,"urls":["https://petalfall.org/plugins/v1/packages/org.example.notice-board/1.4.0.pfplugin"]},{"version":"2.0.0","api":2,"published_at":1733000000000,"sha256":"cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd","size":10,"urls":[],"permissions":["notify"]}],"stars":5}],"mirrors":["x"]}"#;
    const INDEX_A5_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCOy0UsRcwJMVjqNPNTksK1hzminl1djXtaczU2UM5IB9PBdfLoKtN5n9BjMq4gext26iE3wWmYE2sgz8fCyIGQk=\ntrusted comment: timestamp:1733000000 serial:5\nP42bkBu20fSrMcFAXTloIXuWUTdjjHaig3mrfobUOlNvOJZraUft9VwtD6jbvOze6Q+bBpVyYLRs30WNMAKEAQ==\n";
    /// 同一份正文，钥 B 签的。
    const INDEX_B5_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQREhMUFRYXGPL77//9WCIlefEcsPdMlfnZj42WzIo4jtUXt4tw0KzgLd6Mq81mBq+ae1tm8CdGk5KGBC9uuLb0G2kNn6FVzAE=\ntrusted comment: serial:5\nEr7z2OvlArQvB6BEw5RyAQQVYn2/484Gqnmom1WYhB4ilU6GMmI7A1y3PUsTfsJNC54TUYUE+AFCnD3mfeYmDA==\n";
    const INDEX_A4: &str =
        r#"{"index_version":1,"serial":4,"generated_at":1732000000000,"plugins":[]}"#;
    const INDEX_A4_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCNfGiXj7q0EGvtz/0uJMmJwKZWb3teCAqQXhg8L0wNRrzhiSVyF7KxxXeV1fXeoqJRVca9Ox6U8m85/GfE8QBQQ=\ntrusted comment: serial:4\nx5Inw2q94cDuS9EyCkG5QBucG7CyH9m+IKkZ7jjBFbWxCl2V0o5wxIJE+JvfmBm/vYpWUVDnyYDftoPirVKbDA==\n";
    /// 正文的编号是 6，可信注释写的是 7。
    const INDEX_A6: &str =
        r#"{"index_version":1,"serial":6,"generated_at":1734000000000,"plugins":[]}"#;
    const INDEX_A6_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCPVu+SCxDtNEwfd/RFMaqaPJMs65KCk9HctUrF/GuR5wPzPAk8btoa7VlayyWE1o5CjEnGOAzfHs1yPDrbpy6Qk=\ntrusted comment: serial:7\nn+gLwwvfDrVGZ2F1yGWeOWK8o67O+mvM4o6MmLHClUvkCr4wLjNATPqufj4v1txef1XKaEEFFFwGoJLJ9cxUCg==\n";

    const INDEX_PATH: &str = "/plugins/v1/index.json";
    const SIG_PATH: &str = "/plugins/v1/index.json.minisig";

    struct FakeLauncher;

    impl LauncherServices for FakeLauncher {
        fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn instance_detail<'a>(
            &'a self,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
            Box::pin(async { Ok(None) })
        }
        fn instance_store_dir<'a>(
            &'a self,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
            Box::pin(async { Ok(None) })
        }
        fn emit(&self, _event: PluginEvent) {}
        fn proxy_setting(&self) -> ProxySetting {
            ProxySetting::Direct
        }
    }

    type Routes = Arc<StdMutex<HashMap<String, (u16, Vec<(String, String)>, Vec<u8>)>>>;

    /// 只会按路径回固定内容的 HTTP 服务，记下收到的每个请求路径。每次应答后关闭连接。
    struct TestServer {
        base: String,
        routes: Routes,
        hits: Arc<StdMutex<Vec<String>>>,
    }

    impl TestServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let routes: Routes = Arc::default();
            let hits: Arc<StdMutex<Vec<String>>> = Arc::default();
            let (served, seen) = (Arc::clone(&routes), Arc::clone(&hits));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        stream.read_exact(&mut byte).unwrap();
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let path = head.split_whitespace().nth(1).unwrap().to_owned();
                    seen.lock().unwrap().push(path.clone());
                    let (status, headers, body) = served
                        .lock()
                        .unwrap()
                        .get(&path)
                        .cloned()
                        .unwrap_or((404, Vec::new(), Vec::new()));
                    let mut reply = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (name, value) in headers {
                        reply.push_str(&format!("{name}: {value}\r\n"));
                    }
                    reply.push_str("\r\n");
                    stream.write_all(reply.as_bytes()).unwrap();
                    stream.write_all(&body).unwrap();
                }
            });
            Self { base, routes, hits }
        }

        fn serve(&self, path: &str, body: impl Into<Vec<u8>>) {
            self.routes
                .lock()
                .unwrap()
                .insert(path.to_owned(), (200, Vec::new(), body.into()));
        }

        fn redirect(&self, path: &str, location: &str) {
            self.routes.lock().unwrap().insert(
                path.to_owned(),
                (302, vec![("Location".into(), location.into())], Vec::new()),
            );
        }

        fn forget(&self, path: &str) {
            self.routes.lock().unwrap().remove(path);
        }

        fn serve_index(&self, body: &str, signature: &str) {
            self.serve(INDEX_PATH, body);
            self.serve(SIG_PATH, signature);
        }

        fn url(&self, path: &str) -> Url {
            Url::parse(&format!("{}{path}", self.base)).unwrap()
        }

        fn hits(&self) -> Vec<String> {
            self.hits.lock().unwrap().clone()
        }
    }

    fn sources(endpoints: Vec<Url>, keys: &[&str]) -> IndexSources {
        IndexSources {
            endpoints,
            public_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            package_hosts: vec!["127.0.0.1".to_owned()],
            https_only: false,
        }
    }

    fn client(data_dir: &Path, sources: IndexSources) -> IndexClient {
        IndexClient::new(
            sources,
            PluginPaths::new(data_dir),
            &semver::Version::parse("1.1.0-dev.3").unwrap(),
            Arc::new(FakeLauncher),
        )
    }

    fn unavailable(result: Result<IndexSnapshot, PluginError>) -> String {
        match result {
            Err(PluginError::IndexUnavailable { reason }) => reason,
            other => panic!("应报索引不可用：{other:?}"),
        }
    }

    #[test]
    fn official_sources_point_at_the_published_addresses() {
        let official = IndexSources::official();
        assert_eq!(
            official
                .endpoints
                .iter()
                .map(Url::as_str)
                .collect::<Vec<_>>(),
            [
                "https://petalfall.org/plugins/v1/index.json",
                "https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/plugins/v1/index.json",
            ]
        );
        assert_eq!(
            official.package_hosts,
            [
                "petalfall.org",
                "dl.petalfall.org",
                "petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com",
                "petalfall-dl.oss-cn-hongkong.aliyuncs.com",
            ]
        );
        assert!(official.https_only);
        assert_eq!(
            official.public_keys,
            ["RWThP1dytOzB1Bd+A0uIKXbxoD7Xt+jfWg+gjc4CR1kjWezt6J6WWPdc"]
        );
        for key in &official.public_keys {
            sign::key_sha256(key).expect("编进程序的索引公钥都是合法的 minisign 公钥");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn verified_index_is_cached_and_reread_without_the_network() {
        let server = TestServer::start();
        server.serve_index(INDEX_A5, INDEX_A5_SIG);
        let data = tempfile::tempdir().unwrap();
        // 第一处取不到，换第二处。
        let endpoints = vec![server.url("/missing/index.json"), server.url(INDEX_PATH)];

        let first = client(data.path(), sources(endpoints.clone(), &[KEY_A]));
        let snapshot = first.refresh(Duration::ZERO).await.unwrap();
        assert_eq!(snapshot.serial, 5);
        assert_eq!(snapshot.generated_at, 1_733_000_000_000);
        assert!(!snapshot.stale);
        let entry = &snapshot.entries[0];
        assert_eq!(
            (
                entry.id.as_str(),
                entry.name.as_str(),
                entry.publisher_key.as_str()
            ),
            ("org.example.notice-board", "服务器公告板", KEY_B)
        );
        assert_eq!(
            entry
                .versions
                .iter()
                .map(|version| (version.version.to_string(), version.api, version.size))
                .collect::<Vec<_>>(),
            [("1.4.0".to_owned(), 1, 12), ("2.0.0".to_owned(), 2, 10)]
        );
        assert_eq!(first.cached(), Some(snapshot.clone()));
        assert_eq!(
            std::fs::read(PluginPaths::new(data.path()).index_cache()).unwrap(),
            INDEX_A5.as_bytes()
        );
        let requests = server.hits().len();

        first.refresh(Duration::MAX).await.unwrap();
        let second = client(data.path(), sources(endpoints, &[KEY_A]));
        assert_eq!(second.cached(), None, "构造时不读盘");
        let reread = second.refresh(Duration::MAX).await.unwrap();
        assert_eq!(reread.serial, 5);
        assert_eq!(reread.entries, snapshot.entries);
        assert_eq!(server.hits().len(), requests, "缓存新鲜时不联网");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn older_serial_is_refused_and_the_cache_is_kept() {
        let server = TestServer::start();
        server.serve_index(INDEX_A5, INDEX_A5_SIG);
        let data = tempfile::tempdir().unwrap();
        let index = client(data.path(), sources(vec![server.url(INDEX_PATH)], &[KEY_A]));
        index.refresh(Duration::ZERO).await.unwrap();

        server.serve_index(INDEX_A4, INDEX_A4_SIG);
        let replayed = index.refresh(Duration::ZERO).await.unwrap();

        assert_eq!(replayed.serial, 5);
        assert!(replayed.stale);
        assert_eq!(
            std::fs::read(PluginPaths::new(data.path()).index_cache()).unwrap(),
            INDEX_A5.as_bytes()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn index_that_fails_verification_is_not_used() {
        let server = TestServer::start();
        let data = tempfile::tempdir().unwrap();
        let endpoints = vec![server.url(INDEX_PATH)];

        // 签名与正文对不上。
        server.serve_index(INDEX_A5, INDEX_A4_SIG);
        let reason = unavailable(
            client(data.path(), sources(endpoints.clone(), &[KEY_A]))
                .refresh(Duration::ZERO)
                .await,
        );
        assert!(reason.contains("签名验不过"), "{reason}");
        // 换了一把不认识的钥。
        server.serve_index(INDEX_A5, INDEX_B5_SIG);
        unavailable(
            client(data.path(), sources(endpoints.clone(), &[KEY_A]))
                .refresh(Duration::ZERO)
                .await,
        );
        // 可信注释的编号与正文不一致。
        server.serve_index(INDEX_A6, INDEX_A6_SIG);
        let reason = unavailable(
            client(data.path(), sources(endpoints.clone(), &[KEY_A]))
                .refresh(Duration::ZERO)
                .await,
        );
        assert!(reason.contains("serial 是 7"), "{reason}");
        assert!(!PluginPaths::new(data.path()).index_cache().exists());

        // 编进去的几把钥里任一把验过即可。
        server.serve_index(INDEX_A5, INDEX_B5_SIG);
        let snapshot = client(data.path(), sources(endpoints, &[KEY_A, KEY_B]))
            .refresh(Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(snapshot.serial, 5);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tampered_cache_counts_as_no_cache() {
        let server = TestServer::start();
        server.serve_index(INDEX_A5, INDEX_A5_SIG);
        let data = tempfile::tempdir().unwrap();
        let endpoints = vec![server.url(INDEX_PATH)];
        client(data.path(), sources(endpoints.clone(), &[KEY_A]))
            .refresh(Duration::ZERO)
            .await
            .unwrap();
        let cache = PluginPaths::new(data.path()).index_cache();
        let mut bytes = std::fs::read(&cache).unwrap();
        bytes[30] ^= 1;
        std::fs::write(&cache, bytes).unwrap();
        server.forget(INDEX_PATH);

        let fresh = client(data.path(), sources(endpoints.clone(), &[KEY_A]));
        unavailable(fresh.refresh(Duration::MAX).await);
        assert_eq!(fresh.cached(), None);

        // 没有了缓存这道底，编号更低的那份也能用。
        server.serve_index(INDEX_A4, INDEX_A4_SIG);
        assert_eq!(fresh.refresh(Duration::MAX).await.unwrap().serial, 4);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn without_compiled_keys_nothing_is_fetched() {
        let server = TestServer::start();
        server.serve_index(INDEX_A5, INDEX_A5_SIG);
        let data = tempfile::tempdir().unwrap();

        let reason = unavailable(
            client(data.path(), sources(vec![server.url(INDEX_PATH)], &[]))
                .refresh(Duration::ZERO)
                .await,
        );

        assert!(reason.contains("公钥"), "{reason}");
        assert!(server.hits().is_empty());
    }

    fn package_version(urls: Vec<String>, bytes: &[u8]) -> IndexVersion {
        IndexVersion {
            id: "org.example.notice-board".into(),
            version: semver::Version::parse("1.4.0").unwrap(),
            api: 1,
            published_at: 0,
            sha256: sha256_hex(bytes),
            size: bytes.len() as u64,
            urls,
        }
    }

    fn invalid(result: Result<Vec<u8>, PluginError>) -> String {
        match result {
            Err(PluginError::PackageInvalid { reason }) => reason,
            other => panic!("应报包无效：{other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn packages_come_only_from_listed_hosts_and_must_match_the_index() {
        const PACKAGE: &[u8] = b"package body";
        let server = TestServer::start();
        server.serve("/good.pfplugin", PACKAGE);
        server.serve("/other.pfplugin", b"other bytes!".as_slice());
        server.serve("/short.pfplugin", b"short".as_slice());
        server.redirect("/moved.pfplugin", server.url("/good.pfplugin").as_str());
        let data = tempfile::tempdir().unwrap();
        let index = client(data.path(), sources(vec![], &[KEY_A]));
        let url = |path: &str| server.url(path).to_string();

        assert_eq!(
            index
                .download(&package_version(
                    vec![url("/missing.pfplugin"), url("/good.pfplugin")],
                    PACKAGE
                ))
                .await
                .unwrap(),
            PACKAGE
        );

        let off_list = url("/good.pfplugin").replace("127.0.0.1", "localhost");
        let reason = invalid(
            index
                .download(&package_version(vec![off_list], PACKAGE))
                .await,
        );
        assert!(reason.contains("白名单"), "{reason}");
        let reason = invalid(
            index
                .download(&package_version(vec![url("/other.pfplugin")], PACKAGE))
                .await,
        );
        assert!(reason.contains("sha256"), "{reason}");
        let reason = invalid(
            index
                .download(&package_version(vec![url("/short.pfplugin")], PACKAGE))
                .await,
        );
        assert!(reason.contains("大小"), "{reason}");
        let mut too_large = package_version(vec![url("/good.pfplugin")], PACKAGE);
        too_large.size = PACKAGE_MAX_BYTES + 1;
        let before = server.hits().len();
        let reason = invalid(index.download(&too_large).await);
        assert!(reason.contains("上限"), "{reason}");
        assert_eq!(server.hits().len(), before, "超过上限的不发请求");

        // 不跟跳转：跳转目标不被请求。
        let before = server.hits().len();
        assert!(matches!(
            index
                .download(&package_version(vec![url("/moved.pfplugin")], PACKAGE))
                .await,
            Err(PluginError::IndexUnavailable { .. })
        ));
        assert_eq!(server.hits()[before..], ["/moved.pfplugin".to_owned()]);

        let https_only = client(
            data.path(),
            IndexSources {
                https_only: true,
                ..sources(vec![], &[KEY_A])
            },
        );
        let reason = invalid(
            https_only
                .download(&package_version(vec![url("/good.pfplugin")], PACKAGE))
                .await,
        );
        assert!(reason.contains("https"), "{reason}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn index_view_lists_reachable_versions_and_what_is_installed() {
        let server = TestServer::start();
        server.serve_index(INDEX_A5, INDEX_A5_SIG);
        let data = tempfile::tempdir().unwrap();
        let mut registry = Registry::empty();
        registry.system_enabled = true;
        registry.plugins.insert(
            "org.example.notice-board".into(),
            RegistryEntry {
                version: "1.3.0".into(),
                enabled: true,
                source: source::INDEX.into(),
                publisher_key: Some(KEY_B.into()),
                granted: vec![],
                disabled_reason: None,
                previous_version: None,
                folder: None,
                package_sha256: None,
                crashes: vec![],
                settings: serde_json::Map::new(),
                pending_update: None,
                installed_at: None,
                extra: serde_json::Map::new(),
            },
        );
        registry.save(data.path()).await.unwrap();
        let launcher = Arc::new(FakeLauncher);
        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: semver::Version::parse("1.0.0").unwrap(),
            official_build: false,
            host: launcher.clone(),
        })
        .await
        .unwrap();
        system.install_index(Arc::new(client(
            data.path(),
            sources(vec![server.url(INDEX_PATH)], &[KEY_A]),
        )));

        let view = system.index_view(false).await.unwrap();

        assert!(!view.stale);
        assert!(view.updated_at.is_some());
        assert_eq!(
            view.entries,
            [IndexEntryView {
                id: "org.example.notice-board".into(),
                name: "服务器公告板".into(),
                description: "显示服务器公告。".into(),
                license: "MIT".into(),
                repository: Some("https://example.org/notice-board".into()),
                publisher_fingerprint: sign::fingerprint(KEY_B).unwrap(),
                latest: Some(IndexLatest {
                    version: "1.4.0".into(),
                    api: 1,
                    published_at: 1_732_000_000_000,
                    size: 12,
                }),
                needs_newer_launcher: true,
                installed_version: Some("1.3.0".into()),
            }]
        );
        let requests = server.hits().len();
        system.index_view(false).await.unwrap();
        assert_eq!(server.hits().len(), requests, "十分钟内不强制刷新就用缓存");
        system.index_view(true).await.unwrap();
        assert!(server.hits().len() > requests, "强制刷新时去取");
    }

    #[test]
    fn freshness_counts_a_clock_set_back_as_stale() {
        let minute = Duration::from_secs(60);
        assert!(is_fresh(1_000, 1_000 + 59_999, minute));
        assert!(!is_fresh(1_000, 1_000 + 60_000, minute));
        assert!(!is_fresh(1_000, 999, minute));
        assert!(is_fresh(0, u64::MAX - 1, Duration::MAX));
    }
}
