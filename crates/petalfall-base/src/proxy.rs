//! 联网代理的三档：跟随系统、一律直连、指定代理。共享客户端都经 [`crate::http`] 的工厂装上这份设置；
//! 不经工厂建客户端的地方（更新插件自己的客户端）用 [`apply`] 装上同一份。
//!
//! 跟随系统：
//! - 设了 `ALL_PROXY`、`HTTPS_PROXY`、`HTTP_PROXY`（大小写皆可）时以环境变量为准，交给 reqwest 自己按环境变量走，
//!   与命令行工具的惯例一致。
//! - 没设时读 Windows「Internet 选项」里的系统代理，Clash 一类工具开「系统代理」时写的就是它。每新建一条连接查一次，
//!   注册表读数缓存 [`SYSTEM_PROXY_TTL`]：启动器开着时打开或关掉系统代理，之后的新连接就跟上，不用重启。
//! - 不用 reqwest 的 `system-proxy` 特性：它把绕过列表里 `127.*`、`192.168.*` 这类通配原样当域名比对，本机与局域网
//!   地址也会被送进代理，`<local>` 也不认。这里按 WinINet 的规则对主机名做通配比对。
//!
//! 本机回环地址（localhost、127.0.0.0/8、::1）哪一档都不走代理。

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

/// 指定代理的协议。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProtocol {
    Http,
    /// 以 `socks5h` 连接：域名交给代理解析，本机 DNS 被污染时也拿得到对的地址。
    Socks5,
}

/// 指定的代理。只能经 [`ManualProxy::new`] 造出，造得出来的都拼得成 reqwest 认的代理地址，装到客户端上不会再失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualProxy {
    protocol: ProxyProtocol,
    host: String,
    port: u16,
}

impl ManualProxy {
    /// `host` 是主机名或 IP，IPv6 地址不带方括号。拼不成代理地址时报 [`Error::InvalidProxy`]。
    pub fn new(protocol: ProxyProtocol, host: impl Into<String>, port: u16) -> Result<Self> {
        let proxy = Self {
            protocol,
            host: host.into(),
            port,
        };
        let url = proxy.url();
        reqwest::Proxy::all(&url).map_err(|source| Error::InvalidProxy { url, source })?;
        Ok(proxy)
    }

    pub fn protocol(&self) -> ProxyProtocol {
        self.protocol
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// reqwest 认的代理地址。
    pub fn url(&self) -> String {
        let scheme = match self.protocol {
            ProxyProtocol::Http => "http",
            ProxyProtocol::Socks5 => "socks5h",
        };
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// 联网走不走代理、走哪个。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProxySetting {
    /// 跟随系统（默认）：环境变量优先，其次 Windows 的系统代理。
    #[default]
    System,
    /// 一律直连，环境变量与系统代理都不看。
    Direct,
    /// 指定的代理。
    Manual(ManualProxy),
}

/// 回环地址的绕过列表，reqwest `NoProxy` 的写法。
const LOOPBACK_NO_PROXY: &str = "localhost,127.0.0.0/8,::1";

/// 系统代理读数的缓存时长。下载一批几千个小文件时连接是复用的，新建连接不多；两秒之内的多次建连共用一次读数。
pub const SYSTEM_PROXY_TTL: Duration = Duration::from_secs(2);

/// reqwest 自己读的代理环境变量，与 hyper-util 的 `Builder::from_env` 同一份名单（`NO_PROXY` 不算：只有它没有代理可走）。
const PROXY_ENV_VARS: [&str; 6] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
];

/// 当前生效代理服务器自身的主机名判定器：供受守卫 DNS 解析器在连接代理本身时豁免局域网拦截，
/// 同时对目标 URL 仍由每跳策略与预检把关。
#[derive(Clone)]
pub(crate) enum ProxyHostFilter {
    /// 一律直连：无代理主机可豁免。
    None,
    /// 固定代理主机集合（手动代理或环境变量代理，已转小写并去掉 IPv6 方括号）。
    Static(Arc<BTreeSet<String>>),
    /// 跟随系统代理：与连接器共享同一份 [`SystemProxyCache`]，实时判断当前系统代理主机。
    System(Arc<SystemProxyCache>),
}

impl ProxyHostFilter {
    pub(crate) fn is_proxy_host(&self, host: &str) -> bool {
        let needle = normalize_host_key(host);
        match self {
            Self::None => false,
            Self::Static(hosts) => hosts.contains(&needle),
            Self::System(cache) => cache
                .current()
                .is_some_and(|proxy| proxy.matches_proxy_host(&needle)),
        }
    }
}

/// 把代理设置装到客户端构建器上。
pub fn apply(builder: reqwest::ClientBuilder, setting: &ProxySetting) -> reqwest::ClientBuilder {
    apply_with_guard(builder, setting).0
}

/// 把代理设置装到客户端构建器上，并返回与之对应的活跃代理主机判定器。
pub(crate) fn apply_with_guard(
    builder: reqwest::ClientBuilder,
    setting: &ProxySetting,
) -> (reqwest::ClientBuilder, ProxyHostFilter) {
    match setting {
        ProxySetting::Direct => (builder.no_proxy(), ProxyHostFilter::None),
        ProxySetting::Manual(manual) => {
            let proxy = reqwest::Proxy::all(manual.url())
                .expect("ManualProxy::new 已核对过这个地址")
                .no_proxy(reqwest::NoProxy::from_string(LOOPBACK_NO_PROXY));
            let mut hosts = BTreeSet::new();
            hosts.insert(normalize_host_key(manual.host()));
            (
                builder.proxy(proxy),
                ProxyHostFilter::Static(Arc::new(hosts)),
            )
        }
        // 显式装上任何代理都会关掉 reqwest 自己的环境变量处理，所以设了环境变量时什么都不装。
        ProxySetting::System if env_proxy_set() => (
            builder,
            ProxyHostFilter::Static(Arc::new(env_proxy_hosts())),
        ),
        ProxySetting::System => {
            let cache = Arc::new(SystemProxyCache::new(
                Box::new(read_system_proxy),
                SYSTEM_PROXY_TTL,
            ));
            let filter = ProxyHostFilter::System(Arc::clone(&cache));
            (builder.proxy(follow_system(cache)), filter)
        }
    }
}

fn env_proxy_set() -> bool {
    PROXY_ENV_VARS
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

fn env_proxy_hosts() -> BTreeSet<String> {
    let mut hosts = BTreeSet::new();
    for name in PROXY_ENV_VARS {
        if let Ok(value) = std::env::var(name)
            && let Some(host) = extract_proxy_host(&value)
        {
            hosts.insert(host);
        }
    }
    hosts
}

fn extract_proxy_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = reqwest::Url::parse(&with_scheme).ok()?;
    parsed.host_str().map(normalize_host_key)
}

fn normalize_host_key(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

/// 每新建一条连接按缓存的系统代理读数决定走哪个代理；读数说不走时直连。
fn follow_system(cache: Arc<SystemProxyCache>) -> reqwest::Proxy {
    reqwest::Proxy::custom(move |url| {
        cache
            .current()
            .and_then(|proxy| proxy.target(url).map(str::to_owned))
    })
}

/// 系统代理的一份读数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SystemProxy {
    /// http 请求走的代理地址，带协议。
    http: Option<String>,
    /// https 请求走的代理地址，带协议。
    https: Option<String>,
    bypass: Bypass,
}

impl SystemProxy {
    /// 解析「Internet 选项」里的 `ProxyServer` 与 `ProxyOverride`。没有一个可用的代理地址时为 `None`。
    ///
    /// `ProxyServer` 有两种写法：`host:port` 对所有协议生效；`http=host:port;https=host:port;socks=host:port`
    /// 按协议分开，某个协议没写时用 `socks=` 那一项，也没有就不走代理（WinINet 的规则）。`https=` 那一项仍是
    /// HTTP 代理（经 CONNECT 建隧道）。
    pub(crate) fn parse(server: &str, overrides: &str) -> Option<Self> {
        let server = server.trim();
        let (http, https) = if server.contains('=') {
            let (mut http, mut https, mut socks) = (None, None, None);
            for entry in server.split(';') {
                let Some((protocol, address)) = entry.split_once('=') else {
                    continue;
                };
                // WinINet 的 socks= 本是 SOCKS4；写这一项的多是 Clash、v2ray 一类工具，它们的端口也认 SOCKS5。
                let (slot, scheme) = match protocol.trim().to_ascii_lowercase().as_str() {
                    "http" => (&mut http, "http"),
                    "https" => (&mut https, "http"),
                    "socks" => (&mut socks, "socks5h"),
                    _ => continue,
                };
                *slot = proxy_address(address, scheme);
            }
            (http.or_else(|| socks.clone()), https.or(socks))
        } else {
            let all = proxy_address(server, "http");
            (all.clone(), all)
        };
        if http.is_none() && https.is_none() {
            return None;
        }
        Some(Self {
            http,
            https,
            bypass: Bypass::parse(overrides),
        })
    }

    /// 这个地址该走的代理；不走代理时为 `None`。
    fn target(&self, url: &reqwest::Url) -> Option<&str> {
        let host = url.host_str()?;
        if self.bypass.matches(host) {
            return None;
        }
        match url.scheme() {
            "https" | "wss" => self.https.as_deref(),
            "http" | "ws" => self.http.as_deref(),
            _ => None,
        }
    }

    /// 检查给定归一化主机名是否为当前系统代理本身的主机。
    fn matches_proxy_host(&self, normalized_host: &str) -> bool {
        [self.http.as_deref(), self.https.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(extract_proxy_host)
            .any(|proxy_host| proxy_host == normalized_host)
    }
}

/// 补上协议后的代理地址；空的、解析不出主机的丢掉，丢掉时记一条警告：用户以为开着代理，实际在直连。
fn proxy_address(address: &str, scheme: &str) -> Option<String> {
    let address = address.trim();
    if address.is_empty() {
        return None;
    }
    let url = if address.contains("://") {
        address.to_owned()
    } else {
        format!("{scheme}://{address}")
    };
    match reqwest::Url::parse(&url) {
        Ok(parsed) if parsed.host_str().is_some_and(|host| !host.is_empty()) => Some(url),
        _ => {
            tracing::warn!(address, "系统代理地址认不出来，这一项按不走代理处理");
            None
        }
    }
}

/// `ProxyOverride` 的绕过规则，外加始终绕过的回环地址。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Bypass {
    /// 已转小写的通配串，`*` 匹配任意一段字符，比对的是主机名的原文（IP 也按文本比）。
    patterns: Vec<String>,
    /// 列表里有 `<local>`：不带点的主机名（局域网里的机器名）不走代理。
    local_names: bool,
}

impl Bypass {
    fn parse(overrides: &str) -> Self {
        let mut bypass = Self::default();
        for entry in overrides.split(';').map(str::trim) {
            if entry.is_empty() {
                continue;
            }
            if entry.eq_ignore_ascii_case("<local>") {
                bypass.local_names = true;
            } else {
                bypass.patterns.push(entry.to_ascii_lowercase());
            }
        }
        bypass
    }

    fn matches(&self, host: &str) -> bool {
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let ip = host.parse::<IpAddr>().ok();
        if host == "localhost" || ip.is_some_and(|ip| ip.is_loopback()) {
            return true;
        }
        if self.local_names && ip.is_none() && !host.contains('.') {
            return true;
        }
        self.patterns
            .iter()
            .any(|pattern| wildcard_match(pattern, &host))
    }
}

/// `*` 匹配任意长度（含零个）字符的通配比对，其余字符逐字相等。
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t) = (0, 0);
    // 最近一个 `*` 的位置与它当时对上的文本位置：后面对不上时回到这里让 `*` 多吞一个字符。
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// 一次读数：没有系统代理时为 `None`。
type Reading = Option<Arc<SystemProxy>>;

/// 带时效的系统代理读数。
pub(crate) struct SystemProxyCache {
    read: Box<dyn Fn() -> Option<SystemProxy> + Send + Sync>,
    ttl: Duration,
    last: Mutex<Option<(Instant, Reading)>>,
}

impl SystemProxyCache {
    pub(crate) fn new(
        read: Box<dyn Fn() -> Option<SystemProxy> + Send + Sync>,
        ttl: Duration,
    ) -> Self {
        Self {
            read,
            ttl,
            last: Mutex::new(None),
        }
    }

    /// 此刻的读数；过了时效才重读。读数与上一次不同时记一条日志：排查「为什么没走代理」时看得到它何时变的。
    fn current(&self) -> Reading {
        // 锁里只有赋值与比较，不会在持锁时 panic；真中毒了里面的读数也还是完整的。
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, value)) = last.as_ref()
            && at.elapsed() < self.ttl
        {
            return value.clone();
        }
        let value = (self.read)().map(Arc::new);
        let previous = last.as_ref().map(|(_, value)| value.as_deref());
        if previous != Some(value.as_deref()) {
            match value.as_deref() {
                Some(proxy) => tracing::info!(
                    http = ?proxy.http,
                    https = ?proxy.https,
                    "跟随系统代理"
                ),
                None if previous.is_some() => tracing::info!("系统代理已关闭，改为直连"),
                None => {}
            }
        }
        *last = Some((Instant::now(), value.clone()));
        value
    }
}

#[cfg(windows)]
fn read_system_proxy() -> Option<SystemProxy> {
    use std::io::ErrorKind;

    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

    // 读不出来时不能让联网整个失败：按没有系统代理直连，并记下原因。
    let warn = |what: &str, err: std::io::Error| {
        tracing::warn!(what, error = %err, "读系统代理设置失败，按没有系统代理处理");
    };
    let key = match RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(INTERNET_SETTINGS, KEY_READ)
    {
        Ok(key) => key,
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) => {
            warn("Internet Settings", err);
            return None;
        }
    };
    match key.get_value::<u32, _>("ProxyEnable") {
        Ok(0) => return None,
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) => {
            warn("ProxyEnable", err);
            return None;
        }
    }
    let server = match key.get_value::<String, _>("ProxyServer") {
        Ok(server) => server,
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) => {
            warn("ProxyServer", err);
            return None;
        }
    };
    let overrides = match key.get_value::<String, _>("ProxyOverride") {
        Ok(overrides) => overrides,
        Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
        Err(err) => {
            warn("ProxyOverride", err);
            String::new()
        }
    };
    SystemProxy::parse(&server, &overrides)
}

#[cfg(not(windows))]
fn read_system_proxy() -> Option<SystemProxy> {
    None
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn url(raw: &str) -> reqwest::Url {
        reqwest::Url::parse(raw).unwrap()
    }

    #[test]
    fn a_single_address_serves_both_protocols() {
        let proxy = SystemProxy::parse("127.0.0.1:7890", "").unwrap();
        assert_eq!(
            proxy.target(&url("https://cdn.modrinth.com/a.jar")),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            proxy.target(&url("http://example.com/")),
            Some("http://127.0.0.1:7890")
        );
    }

    #[test]
    fn per_protocol_entries_follow_wininet_rules() {
        let proxy = SystemProxy::parse("http=10.0.0.2:3128;https=10.0.0.3:3129", "").unwrap();
        assert_eq!(
            proxy.target(&url("http://example.com/")),
            Some("http://10.0.0.2:3128")
        );
        assert_eq!(
            proxy.target(&url("https://example.com/")),
            Some("http://10.0.0.3:3129")
        );

        // 只写了 http=：https 请求不走代理。
        let http_only = SystemProxy::parse("http=10.0.0.2:3128", "").unwrap();
        assert_eq!(http_only.target(&url("https://example.com/")), None);

        // socks= 补没写的协议，写了的协议用自己的那一项。
        let with_socks =
            SystemProxy::parse("socks=127.0.0.1:1080;http=127.0.0.1:8080", "").unwrap();
        assert_eq!(
            with_socks.target(&url("https://example.com/")),
            Some("socks5h://127.0.0.1:1080")
        );
        assert_eq!(
            with_socks.target(&url("http://example.com/")),
            Some("http://127.0.0.1:8080")
        );
    }

    #[test]
    fn an_address_with_its_own_scheme_is_kept_as_is() {
        let proxy = SystemProxy::parse("socks5://127.0.0.1:7891", "").unwrap();
        assert_eq!(
            proxy.target(&url("https://example.com/")),
            Some("socks5://127.0.0.1:7891")
        );
    }

    #[test]
    fn nothing_usable_means_no_system_proxy() {
        for server in ["", "   ", "ftp=10.0.0.1:21", "http=;https=", "http=:8080"] {
            assert_eq!(SystemProxy::parse(server, ""), None, "{server:?}");
        }
    }

    /// Clash 一类工具写进 ProxyOverride 的默认列表。
    const CLASH_OVERRIDE: &str = "localhost;127.*;10.*;172.16.*;172.17.*;192.168.*;*.lan;<local>";

    #[test]
    fn the_typical_override_list_keeps_local_traffic_direct() {
        let proxy = SystemProxy::parse("127.0.0.1:7890", CLASH_OVERRIDE).unwrap();
        for direct in [
            "http://127.0.0.1:8080/",
            "http://192.168.10.181:25565/",
            "http://10.1.2.3/",
            "http://172.16.0.9/",
            "http://nas.lan/",
            "http://NAS/",
            "http://localhost:3000/",
        ] {
            assert_eq!(proxy.target(&url(direct)), None, "{direct}");
        }
        for proxied in [
            "https://cdn.modrinth.com/a.jar",
            "https://172.18.0.1/",
            "https://192.169.0.1/",
            "https://lan.example.com/",
        ] {
            assert_eq!(
                proxy.target(&url(proxied)),
                Some("http://127.0.0.1:7890"),
                "{proxied}"
            );
        }
    }

    #[test]
    fn loopback_is_never_proxied_even_without_an_override_list() {
        let proxy = SystemProxy::parse("127.0.0.1:7890", "").unwrap();
        for direct in [
            "http://127.0.0.1/",
            "http://127.8.9.10/",
            "http://[::1]:80/",
            "http://LOCALHOST/",
        ] {
            assert_eq!(proxy.target(&url(direct)), None, "{direct}");
        }
        // 没有 <local> 时机器名照样走代理。
        assert_eq!(
            proxy.target(&url("http://nas/")),
            Some("http://127.0.0.1:7890")
        );
    }

    #[test]
    fn wildcards_match_anywhere_and_case_insensitively() {
        assert!(wildcard_match("*.example.com", "a.b.example.com"));
        assert!(!wildcard_match("*.example.com", "example.com"));
        assert!(wildcard_match("*example*", "my-example-host"));
        assert!(wildcard_match("192.168.*", "192.168.1.5"));
        assert!(!wildcard_match("192.168.*", "192.1680.1.5"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
        assert!(wildcard_match("exact.host", "exact.host"));
        assert!(!wildcard_match("exact.host", "exact.hostx"));
        assert!(wildcard_match("*", ""));
        let bypass = Bypass::parse("*.EXAMPLE.com");
        assert!(bypass.matches("Mirror.Example.COM"));
    }

    #[test]
    fn readings_are_reused_within_the_ttl_and_refreshed_after() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = reads.clone();
        let cache = SystemProxyCache::new(
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                SystemProxy::parse("127.0.0.1:7890", "")
            }),
            Duration::from_secs(3600),
        );
        assert!(cache.current().is_some());
        assert!(cache.current().is_some());
        assert_eq!(reads.load(Ordering::SeqCst), 1);

        let reads = Arc::new(AtomicUsize::new(0));
        let counter = reads.clone();
        let expired = SystemProxyCache::new(
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                None
            }),
            Duration::ZERO,
        );
        assert!(expired.current().is_none());
        assert!(expired.current().is_none());
        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }

    /// 本地起一台 mock 当 HTTP 代理：经代理的明文请求以绝对形式的地址到达它，路径照样匹配得上。
    async fn proxy_server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/via-proxy"))
            .respond_with(ResponseTemplate::new(200).set_body_string("proxied"))
            .mount(&server)
            .await;
        server
    }

    fn client_with(builder: reqwest::ClientBuilder) -> reqwest::Client {
        builder.build().unwrap()
    }

    /// 指定代理：外面的地址经它，回环地址不经它。目标主机用保留的 .invalid 域名：没走代理的话连 DNS 都过不去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn manual_http_proxy_carries_remote_hosts_but_not_loopback() {
        let proxy = proxy_server().await;
        let port = proxy.address().port();
        let manual =
            ProxySetting::Manual(ManualProxy::new(ProxyProtocol::Http, "127.0.0.1", port).unwrap());
        let client = client_with(apply(reqwest::Client::builder(), &manual));

        let resp = client
            .get("http://petalfall-proxy-test.invalid/via-proxy")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.text().await.unwrap(), "proxied");
        let seen = proxy.received_requests().await.unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].url.host_str(),
            Some("petalfall-proxy-test.invalid"),
            "代理收到的是外面主机的绝对地址"
        );

        // 直接打这台 mock 自己（回环地址）：不经代理，请求以普通形式到达。
        let direct = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/direct"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&direct)
            .await;
        let resp = client
            .get(format!("{}/direct", direct.uri()))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 204);
        assert_eq!(direct.received_requests().await.unwrap().len(), 1);
        assert_eq!(
            proxy.received_requests().await.unwrap().len(),
            1,
            "回环地址没进代理"
        );
    }

    /// 跟随系统：每条新连接按当时的读数走。读数从代理 A 换成代理 B 后，下一条连接就落到 B 上，同一个客户端不用重建。
    /// 两台都是本地 mock，不碰外网：本机网关可能把任意域名解析成假地址，直连外面的结果说明不了什么。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn system_proxy_follows_the_reading_per_connection() {
        let first = proxy_server().await;
        let second = proxy_server().await;
        let addresses = [
            format!("127.0.0.1:{}", first.address().port()),
            format!("127.0.0.1:{}", second.address().port()),
        ];
        let which = Arc::new(AtomicUsize::new(0));
        let switch = which.clone();
        let cache = Arc::new(SystemProxyCache::new(
            Box::new(move || SystemProxy::parse(&addresses[switch.load(Ordering::SeqCst)], "")),
            Duration::ZERO,
        ));
        let client = reqwest::Client::builder()
            .proxy(follow_system(cache))
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let fetch = || async {
            client
                .get("http://petalfall-proxy-test.invalid/via-proxy")
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        };

        assert_eq!(fetch().await, "proxied");
        which.store(1, Ordering::SeqCst);
        assert_eq!(fetch().await, "proxied");
        assert_eq!(first.received_requests().await.unwrap().len(), 1);
        assert_eq!(second.received_requests().await.unwrap().len(), 1);
    }

    #[test]
    fn manual_urls_bracket_ipv6_and_use_remote_dns_for_socks() {
        let socks = ManualProxy::new(ProxyProtocol::Socks5, "proxy.example", 1080).unwrap();
        assert_eq!(socks.url(), "socks5h://proxy.example:1080");
        assert_eq!(
            (socks.protocol(), socks.host(), socks.port()),
            (ProxyProtocol::Socks5, "proxy.example", 1080)
        );
        let v6 = ManualProxy::new(ProxyProtocol::Http, "::1", 8080).unwrap();
        assert_eq!(v6.url(), "http://[::1]:8080");
    }

    #[test]
    fn an_unusable_manual_proxy_is_refused_with_its_address() {
        match ManualProxy::new(ProxyProtocol::Http, "bad host", 8080) {
            Err(Error::InvalidProxy { url, .. }) => assert_eq!(url, "http://bad host:8080"),
            other => panic!("带空格的主机应报代理地址不合法：{other:?}"),
        }
    }

    #[test]
    fn proxy_host_filter_exempts_active_proxy_hosts_only() {
        let (_, direct_filter) =
            apply_with_guard(reqwest::Client::builder(), &ProxySetting::Direct);
        assert!(!direct_filter.is_proxy_host("localhost"));
        assert!(!direct_filter.is_proxy_host("proxy.corp.lan"));

        let manual = ManualProxy::new(ProxyProtocol::Http, "Proxy.Corp.LAN", 8080).unwrap();
        let (_, manual_filter) =
            apply_with_guard(reqwest::Client::builder(), &ProxySetting::Manual(manual));
        assert!(manual_filter.is_proxy_host("proxy.corp.lan"));
        assert!(manual_filter.is_proxy_host("PROXY.CORP.LAN"));
        assert!(!manual_filter.is_proxy_host("localhost"));

        let cache = Arc::new(SystemProxyCache::new(
            Box::new(|| {
                SystemProxy::parse("http=localhost:7890;https=proxy.corp.lan:8443", "<local>")
            }),
            Duration::ZERO,
        ));
        let system_filter = ProxyHostFilter::System(cache);
        assert!(system_filter.is_proxy_host("localhost"));
        assert!(system_filter.is_proxy_host("proxy.corp.lan"));
        assert!(!system_filter.is_proxy_host("internal.corp.lan"));
    }
}
