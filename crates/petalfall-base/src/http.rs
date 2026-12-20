//! 统一 HTTP 客户端工厂。
//!
//! 全 workspace 只从这里取 [`reqwest::Client`]：统一 User-Agent、连接/读取超时、连接池、代理（见 [`crate::proxy`]）
//! 与公共 DNS 兜底（见 [`crate::dns_fallback`]），走 rustls（禁用 native-tls，规避 Windows schannel 差异）。
//! 需要访问远端的模块自行注入 `base_url` 以便单测走本地 mock。

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::dns_fallback::DnsFallback;
use crate::error::{Error, Result};
use crate::net_guard::{HostRefusal, is_lan_ip};
use crate::proxy::{ProxyHostFilter, ProxySetting};

/// 兜底 User-Agent，形如 `Petalfall/0.1.0`。
///
/// 版本段取的是 petalfall-base 自己的 crate 版本，不随应用发版变化，只适合测试与命令行工具。
/// 应用层应以 [`HttpConfig::for_app_version`] 带上真实的应用版本构建客户端：镜像站按 UA 统计
/// 与限流，报出一个永远不变的版本号会让对方无从区分新旧客户端。
pub const USER_AGENT: &str = concat!(crate::app_name_en!(), "/", env!("CARGO_PKG_VERSION"));

/// 元数据响应体（版本清单、资源索引、Java 运行时清单）的读取上限。实际最大的也只有几 MB，上限只防镜像或被
/// 劫持的线路回来一个超大响应或压缩炸弹时整个读进内存。
pub const METADATA_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// [`read_body_capped`] 的失败。
#[derive(Debug, thiserror::Error)]
pub enum BodyReadError {
    /// `size` 是响应头声明的长度，或读到超限那一刻已收到的字节数，都是实际大小的下界。
    #[error("响应体不少于 {size} 字节，超过 {limit} 字节的上限")]
    TooLarge { size: u64, limit: u64 },
    /// 读响应体途中的传输错误。reqwest 把这类错误归为 decode 类。
    #[error(transparent)]
    Transport(#[from] reqwest::Error),
}

/// 读完响应体，超过 `limit` 字节就中止。声明的长度超限时不读正文；没声明（分块传输）、声明不实或解压后
/// 变大的按块累计，一超限就中止。
pub async fn read_body_capped(
    mut response: reqwest::Response,
    limit: u64,
) -> std::result::Result<Vec<u8>, BodyReadError> {
    if let Some(size) = response.content_length()
        && size > limit
    {
        return Err(BodyReadError::TooLarge { size, limit });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let size = (bytes.len() + chunk.len()) as u64;
        if size > limit {
            return Err(BodyReadError::TooLarge { size, limit });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// HTTP 客户端构建参数。
///
/// 默认不设「整体超时」——大文件下载会持续几分钟，硬性总超时会把正常下载掐断；
/// 改用 `connect_timeout` + `read_timeout`（读之间的最长静默）来兜住真正卡死的连接。
#[derive(Debug, Clone)]
pub struct HttpConfig {
    /// 请求 User-Agent。
    pub user_agent: String,
    /// 建立 TCP/TLS 连接的超时。
    pub connect_timeout: Duration,
    /// 两次成功读取之间允许的最长静默；用于下载场景替代整体超时。
    pub read_timeout: Duration,
    /// 整体请求超时。默认 `None`：适配大文件下载；API 调用方可自行设一个值。
    pub total_timeout: Option<Duration>,
    /// 每个 host 的空闲连接池上限。
    pub pool_idle_per_host: usize,
    /// 走不走代理，见 [`crate::proxy`]。
    pub proxy: ProxySetting,
    /// 系统 DNS 的结果用不了时改用公共 DNS，见 [`crate::dns_fallback`]。配置克隆出来的共用同一份记录：要让几个客户端
    /// 共用结论，就从同一份配置克隆，不要各建各的。
    pub dns_fallback: DnsFallback,
}

impl HttpConfig {
    /// 默认参数，User-Agent 换成 `Petalfall/<应用版本> (<仓库地址>)`：Modrinth 要求 UA 能认出是哪个应用并带联系途径，
    /// 联系途径只给仓库地址，不留邮箱。
    pub fn for_app_version(version: &str) -> Self {
        Self {
            user_agent: format!(
                "{}/{version} ({})",
                crate::brand::APP_NAME_EN,
                crate::brand::REPO_URL
            ),
            ..Self::default()
        }
    }
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            user_agent: USER_AGENT.to_owned(),
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(30),
            total_timeout: None,
            pool_idle_per_host: 8,
            proxy: ProxySetting::default(),
            dns_fallback: DnsFallback::default(),
        }
    }
}

/// 按并发名额选用的 HTTP 客户端。克隆后共用各通道的连接池。
#[derive(Clone)]
pub struct ClientLanes(Arc<ClientLanesInner>);

enum ClientLanesInner {
    Eager(Arc<[reqwest::Client]>),
    Lazy {
        slots: Box<[OnceLock<reqwest::Client>]>,
        build: Box<dyn Fn() -> Result<reqwest::Client> + Send + Sync>,
    },
}

impl From<Arc<[reqwest::Client]>> for ClientLanes {
    fn from(clients: Arc<[reqwest::Client]>) -> Self {
        Self(Arc::new(ClientLanesInner::Eager(clients)))
    }
}

impl From<Vec<reqwest::Client>> for ClientLanes {
    fn from(clients: Vec<reqwest::Client>) -> Self {
        Self::from(Arc::<[reqwest::Client]>::from(clients))
    }
}

impl<const N: usize> From<[reqwest::Client; N]> for ClientLanes {
    fn from(clients: [reqwest::Client; N]) -> Self {
        Self::from(Arc::<[reqwest::Client]>::from(clients))
    }
}

impl ClientLanes {
    /// 复用已按同一配置构建的首通道，其余通道首次使用时再建。
    pub fn lazy_with_first(
        first: reqwest::Client,
        len: usize,
        build: impl Fn() -> Result<reqwest::Client> + Send + Sync + 'static,
    ) -> Self {
        assert!(len >= 1, "按需构建的客户端组至少要一个通道");
        Self::from_first(first, len, Box::new(build))
    }

    /// 先构建首通道，让代理或 TLS 配置错误在换配置时就能报出。
    pub fn lazy(
        len: usize,
        build: impl Fn() -> Result<reqwest::Client> + Send + Sync + 'static,
    ) -> Result<Self> {
        assert!(len >= 1, "按需构建的客户端组至少要一个通道");
        Ok(Self::from_first(build()?, len, Box::new(build)))
    }

    fn from_first(
        first: reqwest::Client,
        len: usize,
        build: Box<dyn Fn() -> Result<reqwest::Client> + Send + Sync>,
    ) -> Self {
        let slots = std::iter::once(OnceLock::from(first))
            .chain((1..len).map(|_| OnceLock::new()))
            .collect();
        Self(Arc::new(ClientLanesInner::Lazy { slots, build }))
    }

    /// 通道总数，包含尚未使用的通道。
    pub fn len(&self) -> usize {
        match self.0.as_ref() {
            ClientLanesInner::Eager(clients) => clients.len(),
            ClientLanesInner::Lazy { slots, .. } => slots.len(),
        }
    }

    /// 空组表示未装入这类客户端。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 首通道的客户端，空组返回 None。
    pub fn first(&self) -> Option<&reqwest::Client> {
        self.get(0)
    }

    /// 按下标取客户端。新建失败时本次请求复用首通道，下次仍可重试。
    pub fn get(&self, index: usize) -> Option<&reqwest::Client> {
        match self.0.as_ref() {
            ClientLanesInner::Eager(clients) => clients.get(index),
            ClientLanesInner::Lazy { slots, build } => {
                let slot = slots.get(index)?;
                if let Some(client) = slot.get() {
                    return Some(client);
                }
                match build() {
                    Ok(client) => Some(slot.get_or_init(|| client)),
                    Err(err) => {
                        tracing::warn!(slot = index, error = %err, "按需构建并发下载客户端失败，回退复用首通道");
                        slots[0].get()
                    }
                }
            }
        }
    }

    /// 已建好客户端的通道数。
    pub fn initialized_count(&self) -> usize {
        match self.0.as_ref() {
            ClientLanesInner::Eager(clients) => clients.len(),
            ClientLanesInner::Lazy { slots, .. } => {
                slots.iter().filter(|slot| slot.get().is_some()).count()
            }
        }
    }
}

impl std::ops::Index<usize> for ClientLanes {
    type Output = reqwest::Client;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("客户端通道下标越界")
    }
}

/// 用默认配置构建客户端。
pub fn build_client() -> Result<reqwest::Client> {
    build_client_with(&HttpConfig::default())
}

/// 按给定配置构建客户端。
pub fn build_client_with(config: &HttpConfig) -> Result<reqwest::Client> {
    configured_builder(config)
        .build()
        .map_err(Error::HttpClientBuild)
}

/// 几种客户端共用的配置：带凭据的下载换用不跳转的客户端时，超时、UA、连接池与代理必须与共享客户端一致，
/// 以后给 [`HttpConfig`] 加的项也只改这一处。
fn base_builder(config: &HttpConfig) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        .user_agent(config.user_agent.as_str())
        .connect_timeout(config.connect_timeout)
        .read_timeout(config.read_timeout)
        .pool_max_idle_per_host(config.pool_idle_per_host);
    match config.total_timeout {
        Some(total) => builder.timeout(total),
        None => builder,
    }
}

/// 共享客户端的配置：[`base_builder`] 加上代理与公共 DNS 兜底。受守卫与钉住地址的客户端不用它：那两种的地址要先
/// 核对才能连，不能因为连不上就换成另外查来的（受守卫客户端改问公共 DNS 的情形见 [`GuardedDnsResolver`]）。
fn configured_builder(config: &HttpConfig) -> reqwest::ClientBuilder {
    let (builder, proxy_hosts) =
        crate::proxy::apply_with_guard(base_builder(config), &config.proxy);
    config
        .dns_fallback
        .install(builder, proxy_hosts, config.connect_timeout)
}

/// 用默认配置构建不自动跟随跳转的客户端，见 [`build_manual_redirect_client_with`]。
pub fn build_manual_redirect_client() -> Result<reqwest::Client> {
    build_manual_redirect_client_with(&HttpConfig::default())
}

/// 按给定配置构建不自动跟随跳转的客户端：3xx 原样交回调用方。
///
/// reqwest 跟随跨主机跳转时只摘掉 Authorization、Cookie、cookie2、Proxy-Authorization、
/// WWW-Authenticate 这几个头，自定义的 `x-api-key` 会被原样带到下一跳；跳转策略又只能按客户端设，
/// 不能按请求设。所以带密钥的下载要换用这个客户端，由下载引擎逐跳决定带不带头。
///
/// 除跳转策略外与 [`build_client_with`] 逐项相同。
pub fn build_manual_redirect_client_with(config: &HttpConfig) -> Result<reqwest::Client> {
    configured_builder(config)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(Error::HttpClientBuild)
}

/// 按给定配置构建钉住地址、不跟跳转的客户端：发往 `host` 的直连只连 `addrs`，不再自己解析；3xx 原样交回。
///
/// 插件联网用它：出口先解析、核对过地址才发请求，连接不能落到核对之后另行解析出的地址上（DNS 重绑定）。
/// 一个客户端只钉一个主机，跳到别的主机由调用方核对后另建一个。走 HTTP 代理或 `socks5h` 时目标由代理解析，
/// 钉的地址不起作用。端口以网址里写的为准，网址没写端口时用 `addrs` 里的端口。
///
/// 除跳转策略、地址覆盖与不装公共 DNS 兜底外与 [`build_client_with`] 逐项相同。
pub fn build_pinned_client(
    config: &HttpConfig,
    host: &str,
    addrs: &[std::net::SocketAddr],
) -> Result<reqwest::Client> {
    crate::proxy::apply(base_builder(config), &config.proxy)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(Error::HttpClientBuild)
}

/// 用默认配置构建跳转只跟到 https 的客户端，见 [`build_https_redirect_client_with`]。
pub fn build_https_redirect_client() -> Result<reqwest::Client> {
    build_https_redirect_client_with(&HttpConfig::default())
}

/// 按给定配置构建跳转只跟到 https 的客户端：下一跳不是 https 时那一跳不发出，请求以跳转错误结束；跟到 https 的
/// 跳转照默认策略最多 10 跳。请求地址本身是不是 https 不归它管。
///
/// 自更新里不经更新插件的请求用它（给更新包下载源测速、清单端点回了非 2xx 后再问状态码）：源站一跳到 http，
/// 链路上的人就看得到在下哪个版本，还能在明文那一跳替源站作答。共享客户端不跟着收紧：游戏文件与 Mod 平台的
/// 下载源可能合法地跳到 http。
///
/// 除跳转策略外与 [`build_client_with`] 逐项相同。
pub fn build_https_redirect_client_with(config: &HttpConfig) -> Result<reqwest::Client> {
    configured_builder(config)
        .redirect(https_redirect_policy())
        .build()
        .map_err(Error::HttpClientBuild)
}

/// 自定义策略不自带跳数上限，下一跳是 https 时交回默认策略判，上限与默认客户端一致。
fn https_redirect_policy() -> reqwest::redirect::Policy {
    let default = reqwest::redirect::Policy::default();
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.url().scheme() == "https" {
            default.redirect(attempt)
        } else {
            let next = attempt.url().clone();
            attempt.error(InsecureRedirect(next))
        }
    })
}

/// 跳转的下一跳不是 https，挂在 reqwest 跳转错误的 source 上，进日志与错误详情。
#[derive(Debug, thiserror::Error)]
#[error("跳转的下一跳不是 https：{0}")]
struct InsecureRedirect(reqwest::Url);

/// 用默认配置构建受守卫的不跳转客户端，见 [`build_guarded_client_with`]。
pub fn build_guarded_client(allow_lan: bool) -> Result<reqwest::Client> {
    build_guarded_client_with(&HttpConfig::default(), allow_lan)
}

/// 按给定配置构建受守卫的不跳转客户端：3xx 原样交回调用方，由下载引擎逐跳按
/// [`crate::net_guard::HostPolicy`] 核对；`allow_lan` 为 `false` 时额外安装自定义 DNS 解析器，
/// 只要主机名解析出的任一 IP 属于局域网地址（[`is_lan_ip`]），整次解析即以
/// [`HostRefusal::LanAddress`] 拒绝，防止域名指向内网或 DNS 重绑定。系统 DNS 给公网主机的地址全是未指定地址或本机
/// 地址时改问公共 DNS（[`DnsFallback::resolve_for_guard`]，用 `config.dns_fallback` 的记录），查来的地址照样核对。
///
/// 代理下的局限：HTTP 或 SOCKS5h 代理生效时，域名在代理一侧解析，reqwest 不会为目标主机调用本地
/// `dns_resolver`。发请求前应另调 [`check_host_not_lan`] 对主机名做一次尽力而为的本地解析判定；
/// 若代理侧的解析结果与本机不同，本地判定无法察觉，这是代理场景的固有局限。
///
/// 除跳转策略与 DNS 解析器外与 [`build_client_with`] 逐项相同。
pub fn build_guarded_client_with(config: &HttpConfig, allow_lan: bool) -> Result<reqwest::Client> {
    let (mut builder, proxy_hosts) =
        crate::proxy::apply_with_guard(base_builder(config), &config.proxy);
    builder = builder.redirect(reqwest::redirect::Policy::none());
    if !allow_lan {
        builder = builder.dns_resolver(GuardedDnsResolver {
            proxy_hosts,
            dns_fallback: config.dns_fallback.clone(),
        });
    }
    builder.build().map_err(Error::HttpClientBuild)
}

/// 拒收局域网地址的 DNS 解析器：用系统解析器查出全部地址，只要其中包含任意一个 [`is_lan_ip`]，
/// 整次解析即失败并返回 [`HostRefusal::LanAddress`]。
///
/// 有的网络把封锁的域名解析成 0.0.0.0 或 127.0.0.1，系统 DNS 给公网主机的地址全是这两类时改用公共 DNS 的地址
/// （[`DnsFallback::resolve_for_guard`]），同样逐个核对。
///
/// 对当前生效代理服务器自身的主机名豁免局域网拦截，使本地/内网域名代理（如 `localhost:7890` 或
/// `proxy.corp.lan:8080`）可正常建连；目标 URL 仍由每跳 `HostPolicy::admits` 与 `check_host_not_lan` 把关。
/// 代理服务器自身的主机名也不拿去问公共 DNS。
struct GuardedDnsResolver {
    proxy_hosts: ProxyHostFilter,
    dns_fallback: DnsFallback,
}

impl reqwest::dns::Resolve for GuardedDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        let exempt_proxy = self.proxy_hosts.is_proxy_host(&host);
        let dns_fallback = self.dns_fallback.clone();
        Box::pin(async move {
            let lookup = if exempt_proxy {
                resolve_host_addrs(host.clone()).await
            } else {
                dns_fallback.resolve_for_guard(host.clone()).await
            };
            let addrs =
                lookup.map_err(|err| Box::new(err) as Box<dyn std::error::Error + Send + Sync>)?;
            if !exempt_proxy
                && let Err(refusal) = check_resolved_ips(&host, addrs.iter().map(SocketAddr::ip))
            {
                return Err(Box::new(refusal) as Box<dyn std::error::Error + Send + Sync>);
            }
            let iter: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

pub(crate) async fn resolve_host_addrs(host: String) -> std::io::Result<Vec<SocketAddr>> {
    tokio::task::spawn_blocking(move || {
        (host.as_str(), 0)
            .to_socket_addrs()
            .map(Iterator::collect::<Vec<_>>)
    })
    .await
    .map_err(|err| std::io::Error::other(format!("DNS 解析任务异常终止：{err}")))?
}

fn check_resolved_ips(
    host: &str,
    ips: impl IntoIterator<Item = IpAddr>,
) -> std::result::Result<(), HostRefusal> {
    for ip in ips {
        if is_lan_ip(ip) {
            return Err(HostRefusal::LanAddress {
                host: host.to_ascii_lowercase(),
            });
        }
    }
    Ok(())
}

/// 发请求前的尽力而为本地解析判定：若 `url` 的主机是局域网 IP 字面量，或经本机 DNS 解析出任一
/// 局域网地址（[`is_lan_ip`]），返回 [`HostRefusal::LanAddress`]。本机 DNS 给公网主机的地址全是未指定地址或本机
/// 地址时，与受守卫客户端的解析器一样改问公共 DNS（[`DnsFallback::resolve_for_guard`]），核对查来的地址；
/// `dns_fallback` 应与发请求的受守卫客户端出自同一份 [`HttpConfig`]。若本机解析无结果（例如目标仅经代理可达），
/// 记录调试日志并放行。
///
/// 两种场景都会调用：
/// - 代理生效时：目标域名由代理一侧解析，reqwest 的 `dns_resolver` 看不到目标主机名，发请求前调此函数
///   可尽早拦下在本机就指向内网的域名。
/// - 直连时：有的调用方不区分是否走代理，每一跳都调用（例如介绍与更新日志里的配图）。这时建连前
///   [`build_guarded_client_with`] 内的解析器还会再解析一次并强制把关，同一个域名在本机解析两次；
///   这里只是提前拦下，放行之后仍要过那一道。
pub async fn check_host_not_lan(
    url: &url::Url,
    dns_fallback: &DnsFallback,
) -> std::result::Result<(), HostRefusal> {
    match url.host() {
        Some(url::Host::Ipv4(v4)) => {
            if is_lan_ip(IpAddr::V4(v4)) {
                return Err(HostRefusal::LanAddress {
                    host: v4.to_string(),
                });
            }
            Ok(())
        }
        Some(url::Host::Ipv6(v6)) => {
            if is_lan_ip(IpAddr::V6(v6)) {
                return Err(HostRefusal::LanAddress {
                    host: v6.to_string(),
                });
            }
            Ok(())
        }
        Some(url::Host::Domain(domain)) => {
            let host = domain.to_ascii_lowercase();
            match dns_fallback.resolve_for_guard(host.clone()).await {
                Ok(addrs) => check_resolved_ips(&host, addrs.iter().map(SocketAddr::ip)),
                Err(err) => {
                    tracing::debug!(
                        host = %host,
                        error = %err,
                        "受守卫请求本地预解析未出结果，交由连接阶段继续"
                    );
                    Ok(())
                }
            }
        }
        None => Ok(()),
    }
}

/// 沿错误的 source 链查找 [`HostRefusal`]：受守卫客户端的 DNS 解析器拒收局域网地址时，
/// 该原因挂在 reqwest 连接错误的 source 链上。
pub fn host_refusal(err: &(dyn std::error::Error + 'static)) -> Option<HostRefusal> {
    let mut current = Some(err);
    while let Some(layer) = current {
        if let Some(refusal) = layer.downcast_ref::<HostRefusal>() {
            return Some(refusal.clone());
        }
        current = layer.source();
    }
    None
}

/// 联网请求在网络层失败的种类：连不上（DNS 解析失败、连接被拒、TLS 握手失败都在这里），或者等不到响应。
/// 收到了响应但状态码不对、响应体解析失败不算：那说明网络是通的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkFailure {
    Connect,
    Timeout,
}

impl NetworkFailure {
    /// 交给前端的稳定名字。
    pub fn code(self) -> &'static str {
        match self {
            NetworkFailure::Connect => "connect",
            NetworkFailure::Timeout => "timeout",
        }
    }
}

/// 沿错误的 source 链找第一个 reqwest 错误，判断它是不是网络层失败。各层错误都把 reqwest 错误挂在
/// source 上，所以不论从哪条路径冒上来都认得出；链上没有 reqwest 错误时为 `None`。
/// 受守卫客户端因局域网地址策略拒收的请求不算网络层失败，同样返回 `None`。
pub fn network_failure(err: &(dyn std::error::Error + 'static)) -> Option<NetworkFailure> {
    if host_refusal(err).is_some() {
        return None;
    }
    let mut current = Some(err);
    while let Some(layer) = current {
        if let Some(http) = layer.downcast_ref::<reqwest::Error>() {
            return if http.is_timeout() {
                Some(NetworkFailure::Timeout)
            } else if http.is_connect() {
                Some(NetworkFailure::Connect)
            } else {
                None
            };
        }
        current = layer.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn lazy_lanes_share_clients_and_fall_back_to_the_first_on_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let lanes = ClientLanes::lazy(4, {
            let calls = calls.clone();
            move || {
                if calls.fetch_add(1, Ordering::Relaxed) == 2 {
                    return build_client_with(&HttpConfig {
                        user_agent: "\n".into(),
                        ..HttpConfig::default()
                    });
                }
                build_client()
            }
        })
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(lanes.initialized_count(), 1);
        assert!(lanes.get(4).is_none());

        let client = &lanes[3];
        assert_eq!(lanes.initialized_count(), 2);
        assert!(!std::ptr::eq(client, &lanes[0]));
        assert!(std::ptr::eq(client, &lanes.clone()[3]));
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        assert!(std::ptr::eq(&lanes[1], &lanes[0]));
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(lanes.initialized_count(), 2);
    }

    /// 手写一次应答后关闭连接。`headers` 不声明长度时响应体读到连接关闭为止，wiremock 造不出这种响应。
    fn raw_reply(headers: &str, body: &[u8]) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let reply = [
            format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n").into_bytes(),
            body.to_vec(),
        ]
        .concat();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            stream.write_all(&reply).unwrap();
        });
        url
    }

    async fn capped(url: &str, limit: u64) -> std::result::Result<Vec<u8>, BodyReadError> {
        let response = build_client().unwrap().get(url).send().await.unwrap();
        read_body_capped(response, limit).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capped_read_accepts_a_body_of_exactly_the_limit() {
        let url = raw_reply("Content-Length: 8\r\n", b"12345678");
        assert_eq!(capped(&url, 8).await.unwrap(), b"12345678");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capped_read_refuses_a_declared_length_over_the_limit_without_the_body() {
        // 只声明不发正文：真去读就会报传输错误，而不是这里的超限。
        let url = raw_reply("Content-Length: 9\r\n", b"");
        match capped(&url, 8).await {
            Err(BodyReadError::TooLarge { size: 9, limit: 8 }) => {}
            other => panic!("应按声明的长度拒绝：{other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capped_read_stops_an_undeclared_body_once_it_passes_the_limit() {
        let url = raw_reply("", &[b'x'; 64]);
        match capped(&url, 8).await {
            Err(BodyReadError::TooLarge { size, limit: 8 }) => {
                assert!((9..=64).contains(&size), "{size}");
            }
            other => panic!("应在累计超限时中止：{other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capped_read_reports_a_body_cut_off_midway_as_transport() {
        let url = raw_reply("Content-Length: 64\r\n", b"short");
        match capped(&url, 1024).await {
            Err(BodyReadError::Transport(source)) => assert!(source.is_decode(), "{source:?}"),
            other => panic!("应为传输错误：{other:?}"),
        }
    }

    /// 模拟上层错误把 reqwest 错误挂在 source 上的样子。
    #[derive(Debug, thiserror::Error)]
    #[error("下载失败")]
    struct Wrapped(#[source] reqwest::Error);

    fn closed_port_url() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        format!("http://127.0.0.1:{port}/file")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refused_connection_is_a_connect_failure_wherever_it_sits_in_the_chain() {
        let err = build_client()
            .unwrap()
            .get(closed_port_url())
            .send()
            .await
            .unwrap_err();
        assert_eq!(network_failure(&err), Some(NetworkFailure::Connect));
        let wrapped = Wrapped(err);
        assert_eq!(network_failure(&wrapped), Some(NetworkFailure::Connect));
        assert_eq!(NetworkFailure::Connect.code(), "connect");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_response_within_the_deadline_is_a_timeout() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
            .mount(&server)
            .await;
        let err = build_client()
            .unwrap()
            .get(format!("{}/slow", server.uri()))
            .timeout(Duration::from_millis(200))
            .send()
            .await
            .unwrap_err();
        assert_eq!(
            network_failure(&Wrapped(err)),
            Some(NetworkFailure::Timeout)
        );
        assert_eq!(NetworkFailure::Timeout.code(), "timeout");
    }

    /// 收到了响应只是状态码不对，网络是通的。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_error_status_or_a_non_http_error_is_not_a_network_failure() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let status = build_client()
            .unwrap()
            .get(format!("{}/busy", server.uri()))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap_err();
        assert_eq!(network_failure(&Wrapped(status)), None);
        let io = std::io::Error::new(std::io::ErrorKind::TimedOut, "磁盘超时");
        assert_eq!(network_failure(&io), None);
    }

    // 少了这个变量，aws-lc 会把 CPU 抖动熵源编进来：它初始化失败时直接终止进程，第一条 HTTPS 连接就可能带走整个启动器。
    // 变量由仓库根的 .cargo/config.toml 设给编译，这条只守那份配置还在、这次 cargo 调用读到了它：在仓库目录之外调用
    // cargo 读不到，同样会挂。编出来的程序里到底有没有抖动熵源，由发布流水线打包后在 exe 里核对。
    #[test]
    fn cargo_config_turns_off_aws_lc_cpu_jitter_entropy() {
        assert_eq!(option_env!("AWS_LC_SYS_NO_JITTER_ENTROPY"), Some("1"));
    }

    #[test]
    fn default_user_agent_has_brand_prefix() {
        assert!(USER_AGENT.starts_with("Petalfall/"));
        // 版本号段应非空（形如 Petalfall/0.1.0）
        let version = USER_AGENT.trim_start_matches("Petalfall/");
        assert!(!version.is_empty());
        assert!(version.contains('.'));
    }

    #[test]
    fn app_version_config_only_replaces_user_agent() {
        let config = HttpConfig::for_app_version("2.3.0-beta.1");
        assert_eq!(
            config.user_agent,
            "Petalfall/2.3.0-beta.1 (https://github.com/ShinoyukiMiyako/Petalfall)"
        );
        let default = HttpConfig::default();
        assert_eq!(config.connect_timeout, default.connect_timeout);
        assert_eq!(config.read_timeout, default.read_timeout);
        assert_eq!(config.total_timeout, default.total_timeout);
        assert_eq!(config.pool_idle_per_host, default.pool_idle_per_host);
        assert_eq!(config.proxy, ProxySetting::System);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn client_sends_default_user_agent() {
        let server = MockServer::start().await;
        // 只有当请求头 user-agent 恰好等于 USER_AGENT 时才命中 200，否则 wiremock 回 404。
        Mock::given(method("GET"))
            .and(path("/ping"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string("pong"))
            .mount(&server)
            .await;

        let client = build_client().expect("客户端应构建成功");
        let resp = client
            .get(format!("{}/ping", server.uri()))
            .send()
            .await
            .expect("请求应成功");
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.text().await.unwrap(), "pong");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn custom_user_agent_is_applied() {
        let server = MockServer::start().await;
        let ua = "Petalfall/9.9.9-test";
        Mock::given(method("GET"))
            .and(path("/who"))
            .and(header("user-agent", ua))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let config = HttpConfig {
            user_agent: ua.to_owned(),
            ..HttpConfig::default()
        };
        let client = build_client_with(&config).expect("客户端应构建成功");
        let resp = client
            .get(format!("{}/who", server.uri()))
            .send()
            .await
            .expect("请求应成功");
        // 命中带自定义 UA 的 mock 才会是 204；否则会是 404。
        assert_eq!(resp.status().as_u16(), 204);
    }

    /// 起点 302 到终点；终点只认带配置 UA 的请求。
    async fn mount_redirect_pair(server: &MockServer, ua: &str) {
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/end", server.uri())),
            )
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/end"))
            .and(header("user-agent", ua))
            .respond_with(ResponseTemplate::new(200).set_body_string("arrived"))
            .mount(server)
            .await;
    }

    fn paths_requested(requests: &[wiremock::Request]) -> Vec<String> {
        requests.iter().map(|r| r.url.path().to_owned()).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn manual_redirect_client_hands_the_302_back_without_following() {
        let server = MockServer::start().await;
        let ua = "Petalfall/7.7.7-manual";
        mount_redirect_pair(&server, ua).await;
        let config = HttpConfig {
            user_agent: ua.to_owned(),
            ..HttpConfig::default()
        };

        let resp = build_manual_redirect_client_with(&config)
            .unwrap()
            .get(format!("{}/start", server.uri()))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 302);
        assert_eq!(
            resp.headers().get("location").unwrap().to_str().unwrap(),
            format!("{}/end", server.uri())
        );
        assert_eq!(resp.url().path(), "/start");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(paths_requested(&requests), vec!["/start"]);
        assert_eq!(
            requests[0]
                .headers
                .get("user-agent")
                .unwrap()
                .to_str()
                .unwrap(),
            ua,
            "除跳转策略外沿用同一份配置"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn default_client_still_follows_the_302() {
        let server = MockServer::start().await;
        mount_redirect_pair(&server, USER_AGENT).await;
        // 默认配置版本也不跟随。
        let manual = build_manual_redirect_client()
            .unwrap()
            .get(format!("{}/start", server.uri()))
            .send()
            .await
            .unwrap();
        assert_eq!(manual.status().as_u16(), 302);

        let resp = build_client()
            .unwrap()
            .get(format!("{}/start", server.uri()))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.url().path(), "/end");
        assert_eq!(resp.text().await.unwrap(), "arrived");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(paths_requested(&requests), vec!["/start", "/start", "/end"]);
    }

    /// 主机用保留的 .invalid 域名：钉到 mock 上就到得了，Host 头仍是原主机名，302 原样交回。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pinned_client_connects_only_to_the_given_address_and_does_not_follow() {
        let server = MockServer::start().await;
        let ua = "Petalfall/5.5.5-pinned";
        mount_redirect_pair(&server, ua).await;
        let config = HttpConfig {
            user_agent: ua.to_owned(),
            proxy: ProxySetting::Direct,
            ..HttpConfig::default()
        };
        let client = build_pinned_client(&config, "pinned.invalid", &[*server.address()]).unwrap();

        let port = server.address().port();
        let resp = client
            .get(format!("http://pinned.invalid:{port}/start"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 302);
        assert_eq!(resp.remote_addr(), Some(*server.address()));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(paths_requested(&requests), vec!["/start"]);
        assert_eq!(
            requests[0].headers.get("host").unwrap().to_str().unwrap(),
            format!("pinned.invalid:{port}")
        );
    }

    /// 起点在 `origin`，302 到 `next`。
    async fn mount_redirect_to(origin: &MockServer, next: &str) {
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", next))
            .mount(origin)
            .await;
    }

    /// 本地起不了 https 服务，起点也是 http；拒不拒只看下一跳的协议，与起点是不是 https 无关。同样的两跳，共享
    /// 客户端会跟过去，拒掉它的正是跳转策略。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn https_redirect_client_refuses_a_hop_to_http_without_sending_it() {
        let origin = MockServer::start().await;
        let plain = MockServer::start().await;
        let next = format!("{}/end", plain.uri());
        mount_redirect_to(&origin, &next).await;
        Mock::given(method("GET"))
            .and(path("/end"))
            .respond_with(ResponseTemplate::new(200).set_body_string("arrived"))
            .mount(&plain)
            .await;
        let ua = "Petalfall/6.6.6-https";
        let config = HttpConfig {
            user_agent: ua.to_owned(),
            ..HttpConfig::default()
        };

        let err = build_https_redirect_client_with(&config)
            .unwrap()
            .get(format!("{}/start", origin.uri()))
            .send()
            .await
            .unwrap_err();
        assert!(err.is_redirect(), "{err:?}");
        let refused = std::error::Error::source(&err)
            .and_then(|source| source.downcast_ref::<InsecureRedirect>())
            .expect("原因应是下一跳不是 https");
        assert_eq!(refused.0.as_str(), next);
        assert_eq!(
            refused.to_string(),
            format!("跳转的下一跳不是 https：{next}")
        );
        assert_eq!(network_failure(&err), None, "拒掉跳转不是网络层失败");
        assert!(
            plain.received_requests().await.unwrap().is_empty(),
            "明文那一跳不该发出"
        );
        let requests = origin.received_requests().await.unwrap();
        assert_eq!(paths_requested(&requests), vec!["/start"]);
        assert_eq!(
            requests[0]
                .headers
                .get("user-agent")
                .unwrap()
                .to_str()
                .unwrap(),
            ua,
            "除跳转策略外沿用同一份配置"
        );

        let followed = build_client_with(&config)
            .unwrap()
            .get(format!("{}/start", origin.uri()))
            .send()
            .await
            .unwrap();
        assert_eq!(followed.url().as_str(), next);
        assert_eq!(followed.text().await.unwrap(), "arrived");
    }

    /// 下一跳是 https 就照常跟过去。本地起不了 https 服务，用一个只读不答的端口接住那一跳：读到的头一个字节是 TLS
    /// 握手记录的类型（0x16），说明客户端跟着跳转去握手了，没在跳转这一层拒掉。随后连接被关掉，请求以连不上告终。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn https_redirect_client_follows_a_hop_to_https() {
        use std::io::Read;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let next = format!("https://{}/end", listener.local_addr().unwrap());
        let (first_byte, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut first = [0u8; 1];
            stream.read_exact(&mut first).unwrap();
            first_byte.send(first[0]).unwrap();
        });
        let origin = MockServer::start().await;
        mount_redirect_to(&origin, &next).await;

        let err = build_https_redirect_client()
            .unwrap()
            .get(format!("{}/start", origin.uri()))
            .send()
            .await
            .unwrap_err();
        assert!(!err.is_redirect(), "跳转这一层不该拒掉 https：{err:?}");
        assert_eq!(network_failure(&err), Some(NetworkFailure::Connect));
        assert_eq!(
            received
                .recv_timeout(Duration::from_secs(5))
                .expect("没有跟到 https 的那一跳"),
            0x16
        );
        assert_eq!(
            paths_requested(&origin.received_requests().await.unwrap()),
            vec!["/start"]
        );
    }

    #[test]
    fn check_resolved_ips_rejects_whole_set_if_any_ip_is_lan_but_allows_fake_ip_range() {
        let public = [
            "1.1.1.1".parse::<IpAddr>().unwrap(),
            "198.18.0.1".parse::<IpAddr>().unwrap(),
            "2606:4700:4700::1111".parse::<IpAddr>().unwrap(),
        ];
        assert_eq!(check_resolved_ips("Pack.Example.Org", public), Ok(()));

        // 只要结果里混进任意一个局域网地址，整次解析全部拒绝。
        let mixed = [
            "8.8.8.8".parse::<IpAddr>().unwrap(),
            "192.168.1.5".parse::<IpAddr>().unwrap(),
        ];
        assert_eq!(
            check_resolved_ips("Rebind.Example.Org", mixed),
            Err(HostRefusal::LanAddress {
                host: "rebind.example.org".into(),
            })
        );

        let mapped_lan = ["::ffff:10.0.0.1".parse::<IpAddr>().unwrap()];
        assert_eq!(
            check_resolved_ips("Mapped.Example.Org", mapped_lan),
            Err(HostRefusal::LanAddress {
                host: "mapped.example.org".into(),
            })
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_client_blocks_localhost_resolution_when_lan_is_disallowed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ping"))
            .respond_with(ResponseTemplate::new(200).set_body_string("secret"))
            .mount(&server)
            .await;

        let config = HttpConfig {
            proxy: ProxySetting::Direct,
            ..HttpConfig::default()
        };
        let port = server.address().port();
        let url = format!("http://localhost:{port}/ping");

        let err = build_guarded_client_with(&config, false)
            .unwrap()
            .get(&url)
            .send()
            .await
            .unwrap_err();
        assert_eq!(
            host_refusal(&err),
            Some(HostRefusal::LanAddress {
                host: "localhost".into(),
            })
        );
        assert_eq!(
            network_failure(&err),
            None,
            "局域网策略拒收不应算作网络层连接失败"
        );
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "解析阶段拒收后不应向本地服务发请求"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_client_allows_localhost_when_lan_enabled_and_never_auto_follows_redirects() {
        let server = MockServer::start().await;
        let ua = "Petalfall/8.8.8-guarded";
        mount_redirect_pair(&server, ua).await;
        Mock::given(method("GET"))
            .and(path("/ping"))
            .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;

        let config = HttpConfig {
            user_agent: ua.to_owned(),
            proxy: ProxySetting::Direct,
            ..HttpConfig::default()
        };
        let client = build_guarded_client_with(&config, true).unwrap();
        let port = server.address().port();

        let ok = client
            .get(format!("http://localhost:{port}/ping"))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status().as_u16(), 200);
        assert_eq!(ok.text().await.unwrap(), "ok");

        // 不自动跟随跳转，302 原样交回调用方。
        let redir = client
            .get(format!("{}/start", server.uri()))
            .send()
            .await
            .unwrap();
        assert_eq!(redir.status().as_u16(), 302);
        let paths = paths_requested(&server.received_requests().await.unwrap());
        assert_eq!(paths, vec!["/ping", "/start"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_host_not_lan_rejects_local_lan_targets_and_allows_fake_ip() {
        let dns = DnsFallback::default();
        assert_eq!(
            check_host_not_lan(
                &url::Url::parse("http://localhost:8080/m.json").unwrap(),
                &dns
            )
            .await,
            Err(HostRefusal::LanAddress {
                host: "localhost".into(),
            })
        );
        assert_eq!(
            check_host_not_lan(
                &url::Url::parse("http://127.0.0.1:8080/m.json").unwrap(),
                &dns
            )
            .await,
            Err(HostRefusal::LanAddress {
                host: "127.0.0.1".into(),
            })
        );
        assert_eq!(
            check_host_not_lan(&url::Url::parse("https://198.18.0.1/m.json").unwrap(), &dns).await,
            Ok(())
        );
    }
}
