//! 插件联网的出口（[`NetGate`]）：`net.fetch` 经运行时判过参数与权限后交到这里，由这里真正发出去。
//!
//! 每一跳都按同一套规矩判（起点与每次跳转）：只收 https；网址不带用户名与口令、不是 IP 字面量；主机落在已授予的
//! `network` 主机模式里（`*.example.net` 匹配子域、不匹配 `example.net` 本身）。随后在本机解析主机名，任一地址落在
//! 回环、私网（含 IPv6 唯一本地）、链路本地、CGNAT、未指定、组播或广播段就拒；IPv4 映射的 IPv6 按内嵌的 IPv4 判。
//! 198.18.0.0/15 放行：代理工具的假 IP 模式把所有域名解析到这一段，拒了它开着这类工具的用户就用不了插件联网。
//!
//! 连接钉在这次解析出的地址上（[`build_pinned_client`]），解析与连接之间换不了地址（DNS 重绑定）。代理设置每次请求前
//! 向启动器取一次，与「设置 · 下载」一致；走代理时目标由代理解析，钉地址不起作用，插件日志里记一句。
//!
//! 跳转手动跟，最多 [`MAX_REDIRECTS`] 次；响应体边读边计，超过 [`limits::FETCH_MAX_RESPONSE_BYTES`] 中止；整次请求
//! （含各跳与读响应体）不超过请求给的时限；调用被丢弃时立即中止。每插件每分钟的次数上限由运行时在交来之前判
//! （按插件 id 计、不随实例走），这里不另记一份。请求不带 Cookie（客户端没有 Cookie 存储，请求头由运行时滤过）与
//! 落樱的任何凭据，User-Agent 固定为 `Petalfall/<版本> plugin/<插件 id>`。

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use petalfall_base::http::{
    BodyReadError, HttpConfig, NetworkFailure, build_pinned_client, network_failure,
    read_body_capped,
};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, LOCATION};
use url::Url;

use crate::host::{FetchRequest, FetchResponse, HostError, HttpMethod, LogLevel};
use crate::launcher::{BoxFuture, LauncherServices};
use crate::limits;
use crate::manifest::PluginId;
use crate::permission::check_url;
use crate::system::{NetCaller, PluginNet};

/// 最多跟几次跳转；第 6 次跳转报错。
pub const MAX_REDIRECTS: usize = 5;

/// 往插件自己的日志写一行，签名与 [`crate::host::HostServices::log`] 相同。拒绝的原因与「经代理，未钉地址」写在这里，
/// 插件作者与用户在插件日志里看得到为什么没取到。
pub type NetLog = Arc<dyn Fn(&PluginId, LogLevel, &str) + Send + Sync>;

/// 插件联网的出口，在外壳 setup 里经 [`crate::PluginSystem::install_net`] 装上。
pub struct NetGate {
    launcher: Arc<dyn LauncherServices>,
    app_version: String,
    log: NetLog,
    dial: Arc<dyn Dial>,
}

/// 解析主机名，以及一跳实际连到哪里。正式构建用系统解析、原样连；测试换成固定的解析表，并把连接改到本机的明文服务上
/// （本机起不了 https，回环地址又正是出口要拒的），其余代码路径与正式构建相同。
trait Dial: Send + Sync {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, std::io::Result<Vec<SocketAddr>>>;
    fn target(&self, url: &Url, addrs: &[SocketAddr]) -> (Url, Vec<SocketAddr>);
}

struct SystemDial;

impl Dial for SystemDial {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, std::io::Result<Vec<SocketAddr>>> {
        Box::pin(async move { Ok(tokio::net::lookup_host((host, port)).await?.collect()) })
    }

    fn target(&self, url: &Url, addrs: &[SocketAddr]) -> (Url, Vec<SocketAddr>) {
        (url.clone(), addrs.to_vec())
    }
}

/// 一次 fetch 失败：交给插件的错误，与写进插件日志的一句。
struct Refusal {
    error: HostError,
    line: String,
}

impl Refusal {
    fn denied(line: String) -> Self {
        Self {
            error: HostError::PermissionDenied,
            line: format!("被拒：{line}"),
        }
    }

    fn network(kind: &str, line: String) -> Self {
        Self {
            error: HostError::Network {
                kind: kind.to_owned(),
            },
            line: format!("失败：{line}"),
        }
    }

    fn invalid(reason: String) -> Self {
        Self {
            line: format!("参数无效：{reason}"),
            error: HostError::InvalidArgument { reason },
        }
    }

    /// 发请求或读响应体时 reqwest 报的错。
    fn transport(err: &reqwest::Error) -> Self {
        let kind = match network_failure(err) {
            Some(NetworkFailure::Timeout) => "timeout",
            Some(NetworkFailure::Connect) => "connect",
            None => "transport",
        };
        Self::network(kind, petalfall_base::error_with_causes(err))
    }
}

/// 日志里写的网址：去掉用户名、口令、端口与查询串，查询串里常有插件自己的密钥。
fn brief(url: &Url) -> String {
    format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

impl NetGate {
    /// `app_version` 进 User-Agent。`log` 写插件自己的日志。
    pub fn new(
        launcher: Arc<dyn LauncherServices>,
        app_version: &semver::Version,
        log: NetLog,
    ) -> Self {
        Self::with_dial(launcher, app_version, log, Arc::new(SystemDial))
    }

    fn with_dial(
        launcher: Arc<dyn LauncherServices>,
        app_version: &semver::Version,
        log: NetLog,
        dial: Arc<dyn Dial>,
    ) -> Self {
        Self {
            launcher,
            app_version: app_version.to_string(),
            log,
            dial,
        }
    }

    fn user_agent(&self, plugin: &PluginId) -> String {
        format!(
            "{}/{} plugin/{}",
            petalfall_base::brand::APP_NAME_EN,
            self.app_version,
            plugin.as_str()
        )
    }

    /// 解析主机名并核对每个地址，返回可以钉住的地址。
    async fn resolve_public(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, Refusal> {
        let addrs = self
            .dial
            .resolve(host, port)
            .await
            .map_err(|err| Refusal::network("dns", format!("解析 {host} 失败：{err}")))?;
        if addrs.is_empty() {
            return Err(Refusal::network("dns", format!("{host} 没有解析出地址")));
        }
        if let Some(addr) = addrs.iter().find(|addr| forbidden_ip(addr.ip())) {
            return Err(Refusal::denied(format!(
                "{host} 解析到本机、内网或保留地址 {}",
                addr.ip()
            )));
        }
        Ok(addrs)
    }

    async fn run(
        &self,
        caller: &NetCaller,
        request: FetchRequest,
    ) -> Result<FetchResponse, Refusal> {
        let plugin = &caller.plugin_id;
        let config = HttpConfig {
            user_agent: self.user_agent(plugin),
            proxy: self.launcher.proxy_setting(),
            ..HttpConfig::default()
        };
        let mut headers = request_headers(&request.headers)?;
        let mut method = reqwest_method(request.method);
        let mut body = request.body;
        let mut url = request.url;
        let mut redirects = 0;
        let mut proxy_noted = false;
        loop {
            check_url(&url, &caller.hosts).map_err(|denied| {
                let hop = if redirects == 0 { "" } else { "跳转后" };
                Refusal::denied(format!("{hop}{denied}（{}）", brief(&url)))
            })?;
            let host = url
                .host_str()
                .expect("check_url 已确认主机是域名")
                .to_owned();
            let port = url.port_or_known_default().expect("https 有默认端口");
            let addrs = self.resolve_public(&host, port).await?;

            let (target, pinned) = self.dial.target(&url, &addrs);
            let client = build_pinned_client(&config, &host, &pinned).map_err(|err| Refusal {
                line: format!("失败：{}", petalfall_base::error_with_causes(&err)),
                error: HostError::Unavailable {
                    reason: err.to_string(),
                },
            })?;
            let mut builder = client
                .request(method.clone(), target)
                .headers(headers.clone());
            if let Some(body) = &body {
                builder = builder.body(body.clone());
            }
            let response = builder
                .send()
                .await
                .map_err(|err| Refusal::transport(&err))?;
            // 直连时对端必然是钉住的地址之一；不是就说明这条连接连的是代理，目标由代理解析。
            if !proxy_noted
                && response
                    .remote_addr()
                    .is_none_or(|peer| !pinned.contains(&peer))
            {
                proxy_noted = true;
                (self.log)(
                    plugin,
                    LogLevel::Info,
                    &format!("net.fetch 经代理，未钉地址（{host}）"),
                );
            }

            let Some(next) = redirect_target(&response, &url)? else {
                return read_response(response, url).await;
            };
            if redirects == MAX_REDIRECTS {
                return Err(Refusal::network(
                    "too_many_redirects",
                    format!("跳转超过 {MAX_REDIRECTS} 次（{}）", brief(&next)),
                ));
            }
            redirects += 1;
            // 与浏览器一致：303 一律改 GET（HEAD 除外），301、302 只把 POST 改 GET；改了方法就不再带请求体。
            let status = response.status().as_u16();
            let to_get = (status == 303 && method != reqwest::Method::HEAD)
                || (matches!(status, 301 | 302) && method == reqwest::Method::POST);
            if to_get {
                method = reqwest::Method::GET;
                body = None;
                let content: Vec<HeaderName> = headers
                    .keys()
                    .filter(|name| name.as_str().starts_with("content-"))
                    .cloned()
                    .collect();
                for name in content {
                    headers.remove(name);
                }
            }
            // 插件给 A 主机的凭据不带到 B 主机，即使 B 也在授权里。
            if url.host_str() != next.host_str()
                || url.port_or_known_default() != next.port_or_known_default()
            {
                headers.remove(AUTHORIZATION);
            }
            url = next;
        }
    }
}

impl PluginNet for NetGate {
    fn fetch<'a>(
        &'a self,
        caller: &'a NetCaller,
        request: FetchRequest,
    ) -> BoxFuture<'a, Result<FetchResponse, HostError>> {
        Box::pin(async move {
            // 运行时已把时限限制在上限之内，这里再取一次较小值：出口自己的上限不依赖上游。
            let deadline = request.timeout.min(limits::FETCH_MAX_TIMEOUT);
            let run = tokio::time::timeout(deadline, self.run(caller, request));
            let outcome = match caller.cancel.run_until_cancelled(run).await {
                None => Err(Refusal::network(
                    "cancelled",
                    "调用已被丢弃，请求中止".to_owned(),
                )),
                Some(Err(_)) => Err(Refusal::network(
                    "timeout",
                    format!("{} 毫秒内没有完成，请求中止", deadline.as_millis()),
                )),
                Some(Ok(result)) => result,
            };
            outcome.map_err(|refusal| {
                (self.log)(
                    &caller.plugin_id,
                    LogLevel::Warn,
                    &format!("net.fetch {}", refusal.line),
                );
                refusal.error
            })
        })
    }
}

fn reqwest_method(method: HttpMethod) -> reqwest::Method {
    match method {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Patch => reqwest::Method::PATCH,
        HttpMethod::Delete => reqwest::Method::DELETE,
        HttpMethod::Head => reqwest::Method::HEAD,
    }
}

/// 运行时已滤掉禁止的请求头，这里只把名字与值转成 HTTP 认的形式，转不了的判参数无效。
fn request_headers(pairs: &[(String, String)]) -> Result<HeaderMap, Refusal> {
    let mut headers = HeaderMap::with_capacity(pairs.len());
    for (name, value) in pairs {
        let header = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Refusal::invalid(format!("请求头名称 {name} 不合法")))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| Refusal::invalid(format!("请求头 {name} 的值不合法")))?;
        headers.append(header, value);
    }
    Ok(headers)
}

/// 3xx 且带 Location 时的下一跳；别的响应（含没有 Location 的 3xx）原样交给插件。
fn redirect_target(response: &reqwest::Response, current: &Url) -> Result<Option<Url>, Refusal> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Ok(None);
    }
    let Some(location) = response.headers().get(LOCATION) else {
        return Ok(None);
    };
    let location = location.to_str().map_err(|_| {
        Refusal::network(
            "redirect",
            format!("{} 给的跳转地址不是合法文本", brief(current)),
        )
    })?;
    current.join(location).map(Some).map_err(|err| {
        Refusal::network(
            "redirect",
            format!("{} 给的跳转地址无法解析：{err}", brief(current)),
        )
    })
}

async fn read_response(response: reqwest::Response, url: Url) -> Result<FetchResponse, Refusal> {
    let status = response.status().as_u16();
    let headers = response_headers(response.headers());
    let body = read_body_capped(response, limits::FETCH_MAX_RESPONSE_BYTES)
        .await
        .map_err(|err| match err {
            BodyReadError::TooLarge { limit, .. } => Refusal::network(
                "response_too_large",
                format!("响应体超过 {limit} 字节，已中止（{}）", brief(&url)),
            ),
            BodyReadError::Transport(err) => Refusal::transport(&err),
        })?;
    Ok(FetchResponse {
        status,
        url: url.to_string(),
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// 同名的头按出现顺序以 `, ` 拼成一个值；名字已是小写。
fn response_headers(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        merged
            .entry(name.as_str().to_owned())
            .and_modify(|joined| {
                joined.push_str(", ");
                joined.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    merged
}

/// 解析出的地址落在这些段里就拒：本机、内网与不能作为单播目标的地址。
fn forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => forbidden_v4(v4),
            None => forbidden_v6(v6),
        },
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        // 0.0.0.0/8「本网络」，含未指定地址：有的系统把连 0.0.0.0 当成连本机。
        || first == 0
        // CGNAT 100.64.0.0/10：运营商内网，也常被家用网关与组网工具拿来当内网段。
        || (first == 100 && second & 0xc0 == 0x40)
}

fn forbidden_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    use petalfall_base::proxy::{ManualProxy, ProxyProtocol, ProxySetting};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::host::{InstanceDetail, InstanceInfo};
    use crate::launcher::LauncherError;
    use crate::model::PluginEvent;
    use crate::permission::HostPattern;

    const PLUGIN: &str = "org.example.board";

    struct FakeLauncher {
        proxy: ProxySetting,
    }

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
            self.proxy.clone()
        }
    }

    /// 固定的解析表；连接一律改到本机测试服务的明文端口上。
    struct FakeDial {
        table: HashMap<&'static str, Vec<IpAddr>>,
        local: SocketAddr,
        lookups: Mutex<Vec<String>>,
    }

    impl Dial for FakeDial {
        fn resolve<'a>(
            &'a self,
            host: &'a str,
            port: u16,
        ) -> BoxFuture<'a, std::io::Result<Vec<SocketAddr>>> {
            self.lookups.lock().unwrap().push(host.to_owned());
            let found = self.table.get(host).map(|ips| {
                ips.iter()
                    .map(|ip| SocketAddr::new(*ip, port))
                    .collect::<Vec<_>>()
            });
            Box::pin(async move {
                found.ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "没有这个主机")
                })
            })
        }

        fn target(&self, url: &Url, _addrs: &[SocketAddr]) -> (Url, Vec<SocketAddr>) {
            let mut local = url.clone();
            local.set_scheme("http").unwrap();
            local.set_port(Some(self.local.port())).unwrap();
            (local, vec![self.local])
        }
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// 一个公网样子的地址：测试服务实际在本机，这个地址只用来过核对。
    const PUBLIC: &str = "93.184.215.14";

    #[derive(Debug, Clone)]
    struct Recorded {
        method: String,
        /// 直连时是路径；经 HTTP 代理时是绝对地址。
        target: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Recorded {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }

        fn path(&self) -> &str {
            match self.target.strip_prefix("http://") {
                Some(rest) => &rest[rest.find('/').unwrap()..],
                None => &self.target,
            }
        }
    }

    type Reply = dyn Fn(&Recorded) -> Vec<u8> + Send + Sync;

    /// 每条连接只答一次就关的 HTTP/1.1 服务，记下收到的每个请求。
    struct Server {
        addr: SocketAddr,
        requests: Arc<Mutex<Vec<Recorded>>>,
    }

    impl Server {
        fn start(reply: impl Fn(&Recorded) -> Vec<u8> + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let reply: Arc<Reply> = Arc::new(reply);
            let seen = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { return };
                    let (reply, seen) = (reply.clone(), seen.clone());
                    std::thread::spawn(move || serve(stream, &*reply, &seen));
                }
            });
            Self { addr, requests }
        }

        fn requests(&self) -> Vec<Recorded> {
            self.requests.lock().unwrap().clone()
        }
    }

    fn serve(mut stream: TcpStream, reply: &Reply, seen: &Mutex<Vec<Recorded>>) {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).is_err() {
                return;
            }
            head.push(byte[0]);
        }
        let text = String::from_utf8(head).unwrap();
        let mut lines = text.split("\r\n");
        let mut request_line = lines.next().unwrap().split(' ');
        let method = request_line.next().unwrap().to_owned();
        let target = request_line.next().unwrap().to_owned();
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let length = headers
            .iter()
            .find(|(name, _)| name == "content-length")
            .map_or(0, |(_, value)| value.parse().unwrap());
        let mut body = vec![0; length];
        if stream.read_exact(&mut body).is_err() {
            return;
        }
        let recorded = Recorded {
            method,
            target,
            headers,
            body,
        };
        let bytes = reply(&recorded);
        seen.lock().unwrap().push(recorded);
        // 客户端读够上限就断开，后面写不进去是预期的。
        let _ = stream.write_all(&bytes);
    }

    fn respond(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut head = format!(
            "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        [head.into_bytes(), body.to_vec()].concat()
    }

    fn redirect(status: u16, location: &str) -> Vec<u8> {
        respond(status, &[("Location", location)], b"")
    }

    type Logged = Arc<Mutex<Vec<(LogLevel, String)>>>;

    struct Rig {
        gate: NetGate,
        dial: Arc<FakeDial>,
        logged: Logged,
    }

    impl Rig {
        fn lines(&self) -> Vec<String> {
            self.logged
                .lock()
                .unwrap()
                .iter()
                .map(|(_, line)| line.clone())
                .collect()
        }
    }

    fn rig(local: SocketAddr, table: &[(&'static str, &str)], proxy: ProxySetting) -> Rig {
        let mut ips: HashMap<&'static str, Vec<IpAddr>> = HashMap::new();
        for (host, address) in table {
            ips.entry(host).or_default().push(ip(address));
        }
        let dial = Arc::new(FakeDial {
            table: ips,
            local,
            lookups: Mutex::new(Vec::new()),
        });
        let logged: Logged = Arc::default();
        let sink = logged.clone();
        let gate = NetGate::with_dial(
            Arc::new(FakeLauncher { proxy }),
            &semver::Version::parse("1.2.0-dev.7").unwrap(),
            Arc::new(move |plugin: &PluginId, level, line: &str| {
                assert_eq!(plugin.as_str(), PLUGIN);
                sink.lock().unwrap().push((level, line.to_owned()));
            }),
            dial.clone(),
        );
        Rig { gate, dial, logged }
    }

    fn caller(hosts: &[&str]) -> NetCaller {
        NetCaller {
            plugin_id: PluginId::parse(PLUGIN).unwrap(),
            hosts: hosts
                .iter()
                .map(|host| HostPattern::parse(host).unwrap())
                .collect(),
            cancel: CancellationToken::new(),
        }
    }

    fn get(url: &str) -> FetchRequest {
        FetchRequest {
            url: Url::parse(url).unwrap(),
            method: HttpMethod::Get,
            headers: Vec::new(),
            body: None,
            timeout: Duration::from_secs(10),
        }
    }

    #[test]
    fn private_and_special_addresses_are_forbidden_and_fake_ip_range_is_not() {
        for forbidden in [
            "127.0.0.1",
            "127.8.9.10",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.10.181",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.254",
            "0.0.0.0",
            "224.0.0.251",
            "255.255.255.255",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
        ] {
            assert!(forbidden_ip(ip(forbidden)), "{forbidden} 应被拒");
        }
        for allowed in [
            "198.18.0.1",
            "198.19.255.254",
            "100.63.255.255",
            "100.128.0.1",
            PUBLIC,
            "2606:4700::6810:84e5",
            "::ffff:93.184.215.14",
        ] {
            assert!(!forbidden_ip(ip(allowed)), "{allowed} 应放行");
        }
    }

    #[tokio::test]
    async fn bad_urls_and_unauthorized_hosts_are_refused_before_any_lookup_or_request() {
        let server = Server::start(|_| respond(200, &[], b"ok"));
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC), ("example.net", PUBLIC)],
            ProxySetting::Direct,
        );
        let caller = caller(&["api.example.net", "*.example.net"]);

        for url in [
            "http://api.example.net/data",
            "https://user:secret@api.example.net/data",
            "https://user@api.example.net/data",
            "https://93.184.215.14/data",
            "https://[2606:4700::6810:84e5]/data",
            "https://evil.example.org/data",
            "https://example.net/data",
        ] {
            let result = rig.gate.fetch(&caller, get(url)).await;
            assert_eq!(result, Err(HostError::PermissionDenied), "{url}");
        }

        assert!(rig.dial.lookups.lock().unwrap().is_empty());
        assert!(server.requests().is_empty());
        let lines = rig.lines();
        assert_eq!(lines.len(), 7);
        assert!(
            lines[0].contains("只允许 https") && lines[0].contains("http://api.example.net/data"),
            "{lines:?}"
        );
        assert!(!lines[1].contains("secret"), "日志不写口令：{lines:?}");
        assert!(lines[5].contains("evil.example.org"), "{lines:?}");
    }

    #[tokio::test]
    async fn a_host_resolving_to_any_private_address_is_refused_without_connecting() {
        let server = Server::start(|_| respond(200, &[], b"ok"));
        let rig = rig(
            server.addr,
            &[
                ("loop.example.net", "127.0.0.1"),
                ("mixed.example.net", PUBLIC),
                ("mixed.example.net", "10.0.0.8"),
                ("mapped.example.net", "::ffff:127.0.0.1"),
                ("ula.example.net", "fd00::5"),
            ],
            ProxySetting::Direct,
        );
        let caller = caller(&["*.example.net"]);

        for host in [
            "loop.example.net",
            "mixed.example.net",
            "mapped.example.net",
            "ula.example.net",
        ] {
            let result = rig
                .gate
                .fetch(&caller, get(&format!("https://{host}/")))
                .await;
            assert_eq!(result, Err(HostError::PermissionDenied), "{host}");
        }

        assert!(server.requests().is_empty());
        let lines = rig.lines();
        assert!(lines[1].contains("10.0.0.8"), "{lines:?}");
    }

    #[tokio::test]
    async fn a_fake_ip_address_is_allowed_and_the_request_goes_out_pinned() {
        let server = Server::start(|_| {
            respond(
                200,
                &[
                    ("Set-Cookie", "a=1"),
                    ("Set-Cookie", "b=2"),
                    ("X-Kind", "board"),
                ],
                "公告".as_bytes(),
            )
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", "198.18.0.1")],
            ProxySetting::Direct,
        );

        let response = rig
            .gate
            .fetch(
                &caller(&["api.example.net"]),
                get("https://api.example.net/notice?page=2"),
            )
            .await
            .unwrap();

        assert_eq!(response.status, 200);
        assert_eq!(response.url, "https://api.example.net/notice?page=2");
        assert_eq!(response.body, "公告");
        assert_eq!(response.headers["x-kind"], "board");
        assert_eq!(response.headers["set-cookie"], "a=1, b=2");
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path(), "/notice?page=2");
        assert!(rig.lines().is_empty(), "直连不记经代理：{:?}", rig.lines());
    }

    #[tokio::test]
    async fn requests_carry_the_plugin_user_agent_and_never_a_cookie() {
        let server = Server::start(|request| match request.path() {
            "/login" => respond(
                302,
                &[("Location", "/home"), ("Set-Cookie", "session=abc")],
                b"",
            ),
            _ => respond(200, &[], b"home"),
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC)],
            ProxySetting::Direct,
        );
        let mut request = get("https://api.example.net/login");
        request.headers = vec![("Accept".into(), "application/json".into())];

        let response = rig
            .gate
            .fetch(&caller(&["api.example.net"]), request)
            .await
            .unwrap();

        assert_eq!(response.body, "home");
        assert_eq!(response.url, "https://api.example.net/home");
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        for sent in &requests {
            assert_eq!(
                sent.header("user-agent"),
                Some("Petalfall/1.2.0-dev.7 plugin/org.example.board")
            );
            assert_eq!(sent.header("cookie"), None, "{sent:?}");
            assert_eq!(sent.header("accept"), Some("application/json"));
        }
    }

    #[tokio::test]
    async fn a_redirect_to_an_unauthorized_host_is_never_sent() {
        let server = Server::start(|request| match request.path() {
            "/start" => redirect(302, "https://evil.example.org/steal"),
            _ => respond(200, &[], b"should not be reached"),
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC), ("evil.example.org", PUBLIC)],
            ProxySetting::Direct,
        );

        let result = rig
            .gate
            .fetch(
                &caller(&["api.example.net"]),
                get("https://api.example.net/start"),
            )
            .await;

        assert_eq!(result, Err(HostError::PermissionDenied));
        let paths: Vec<String> = server
            .requests()
            .iter()
            .map(|r| r.path().to_owned())
            .collect();
        assert_eq!(paths, ["/start"]);
        assert_eq!(*rig.dial.lookups.lock().unwrap(), ["api.example.net"]);
        let lines = rig.lines();
        assert!(
            lines[0].contains("跳转后") && lines[0].contains("evil.example.org"),
            "{lines:?}"
        );
    }

    #[tokio::test]
    async fn redirects_to_http_or_to_a_private_address_are_refused() {
        let server = Server::start(|request| match request.path() {
            "/plain" => redirect(301, "http://api.example.net/next"),
            "/inner" => redirect(307, "https://inner.example.net/next"),
            _ => respond(200, &[], b"should not be reached"),
        });
        let rig = rig(
            server.addr,
            &[
                ("api.example.net", PUBLIC),
                ("inner.example.net", "192.168.1.20"),
            ],
            ProxySetting::Direct,
        );
        let caller = caller(&["*.example.net"]);

        for path in ["/plain", "/inner"] {
            let result = rig
                .gate
                .fetch(&caller, get(&format!("https://api.example.net{path}")))
                .await;
            assert_eq!(result, Err(HostError::PermissionDenied), "{path}");
        }
        let paths: Vec<String> = server
            .requests()
            .iter()
            .map(|r| r.path().to_owned())
            .collect();
        assert_eq!(paths, ["/plain", "/inner"]);
    }

    /// `/hop/N` 跳到 `/hop/N+1`，一直跳下去。
    fn endless(request: &Recorded) -> Vec<u8> {
        let n: usize = request.path().trim_start_matches("/hop/").parse().unwrap();
        redirect(302, &format!("/hop/{}", n + 1))
    }

    #[tokio::test]
    async fn five_redirects_are_followed_and_the_sixth_is_an_error() {
        let server = Server::start(|request| {
            if request.path() == "/hop/5" {
                respond(200, &[], b"arrived")
            } else {
                endless(request)
            }
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC)],
            ProxySetting::Direct,
        );
        let caller = caller(&["api.example.net"]);

        let response = rig
            .gate
            .fetch(&caller, get("https://api.example.net/hop/0"))
            .await
            .unwrap();
        assert_eq!(response.body, "arrived");
        assert_eq!(server.requests().len(), 6);

        let endless_server = Server::start(endless);
        let rig = self::rig(
            endless_server.addr,
            &[("api.example.net", PUBLIC)],
            ProxySetting::Direct,
        );
        let result = rig
            .gate
            .fetch(&caller, get("https://api.example.net/hop/0"))
            .await;
        assert_eq!(
            result,
            Err(HostError::Network {
                kind: "too_many_redirects".into()
            })
        );
        assert_eq!(endless_server.requests().len(), 6, "第 6 次跳转不发出");
    }

    #[tokio::test]
    async fn see_other_turns_a_post_into_a_get_and_cross_host_hops_drop_authorization() {
        let server = Server::start(|request| match request.path() {
            "/submit" => redirect(303, "https://cdn.example.net/result"),
            "/keep" => redirect(307, "/kept"),
            _ => respond(200, &[], b"done"),
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC), ("cdn.example.net", PUBLIC)],
            ProxySetting::Direct,
        );
        let caller = caller(&["*.example.net"]);
        let post = |path: &str| FetchRequest {
            method: HttpMethod::Post,
            headers: vec![
                ("Authorization".into(), "Bearer token".into()),
                ("Content-Type".into(), "application/json".into()),
            ],
            body: Some("{\"a\":1}".into()),
            ..get(&format!("https://api.example.net{path}"))
        };

        rig.gate.fetch(&caller, post("/submit")).await.unwrap();
        rig.gate.fetch(&caller, post("/keep")).await.unwrap();

        let requests = server.requests();
        let summary: Vec<String> = requests
            .iter()
            .map(|r| {
                format!(
                    "{} {} {:?} {:?} {}",
                    r.method,
                    r.path(),
                    r.header("authorization"),
                    r.header("content-type"),
                    String::from_utf8_lossy(&r.body)
                )
            })
            .collect();
        let sent = r#"Some("Bearer token") Some("application/json") {"a":1}"#;
        assert_eq!(
            summary,
            [
                format!("POST /submit {sent}"),
                "GET /result None None ".to_owned(),
                format!("POST /keep {sent}"),
                format!("POST /kept {sent}"),
            ]
        );
    }

    #[tokio::test]
    async fn a_response_body_over_the_limit_is_aborted() {
        let limit = usize::try_from(limits::FETCH_MAX_RESPONSE_BYTES).unwrap();
        // 不声明长度、读到连接关闭为止：只能边读边计。
        let server = Server::start(move |request| {
            let size = if request.path() == "/exact" {
                limit
            } else {
                limit + 1
            };
            let head = b"HTTP/1.1 200 X\r\nConnection: close\r\n\r\n".to_vec();
            [head, vec![b'x'; size]].concat()
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC)],
            ProxySetting::Direct,
        );
        let caller = caller(&["api.example.net"]);

        let exact = rig
            .gate
            .fetch(&caller, get("https://api.example.net/exact"))
            .await
            .unwrap();
        assert_eq!(exact.body.len(), limit);

        let over = rig
            .gate
            .fetch(&caller, get("https://api.example.net/over"))
            .await;
        assert_eq!(
            over,
            Err(HostError::Network {
                kind: "response_too_large".into()
            })
        );
    }

    #[tokio::test]
    async fn through_a_proxy_the_request_still_goes_out_and_the_log_says_it_was_not_pinned() {
        let origin = Server::start(|_| respond(200, &[], b"direct"));
        let proxy = Server::start(|_| respond(200, &[], b"proxied"));
        let manual = ManualProxy::new(ProxyProtocol::Http, "127.0.0.1", proxy.addr.port()).unwrap();
        let rig = rig(
            origin.addr,
            &[("api.example.net", PUBLIC)],
            ProxySetting::Manual(manual),
        );

        let response = rig
            .gate
            .fetch(
                &caller(&["api.example.net"]),
                get("https://api.example.net/data"),
            )
            .await
            .unwrap();

        assert_eq!(response.body, "proxied");
        assert!(origin.requests().is_empty());
        assert_eq!(proxy.requests()[0].path(), "/data");
        assert_eq!(
            *rig.logged.lock().unwrap(),
            [(
                LogLevel::Info,
                "net.fetch 经代理，未钉地址（api.example.net）".to_owned()
            )]
        );
    }

    #[tokio::test]
    async fn a_dropped_call_returns_at_once_and_a_short_timeout_wins() {
        let server = Server::start(|_| {
            std::thread::sleep(Duration::from_secs(5));
            respond(200, &[], b"late")
        });
        let rig = rig(
            server.addr,
            &[("api.example.net", PUBLIC)],
            ProxySetting::Direct,
        );

        let caller = caller(&["api.example.net"]);
        let cancel = caller.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            cancel.cancel();
        });
        let started = std::time::Instant::now();
        let result = rig
            .gate
            .fetch(&caller, get("https://api.example.net/slow"))
            .await;
        assert_eq!(
            result,
            Err(HostError::Network {
                kind: "cancelled".into()
            })
        );
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "{:?}",
            started.elapsed()
        );

        let caller = self::caller(&["api.example.net"]);
        let mut request = get("https://api.example.net/slow");
        request.timeout = Duration::from_millis(200);
        let started = std::time::Instant::now();
        let result = rig.gate.fetch(&caller, request).await;
        assert_eq!(
            result,
            Err(HostError::Network {
                kind: "timeout".into()
            })
        );
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "{:?}",
            started.elapsed()
        );
    }
}
