//! 系统 DNS 的结果用不了时，改用公共 DNS 再查一次。
//!
//! 国内有的网络会把下载源的域名解析到坏节点或劫持的地址上，连接在 TLS 握手时就被重置，换几次都装不上游戏。公共 DNS
//! 的 HTTPS 接口绕得开这种解析，但不能默认就用它：不少玩家用假 IP 的透明代理，系统 DNS 给出的正是代理认得的地址，
//! 绕开系统 DNS 就绕开了他们的代理。所以每个主机都先用系统 DNS，用不了才换：
//!
//! - 系统 DNS 解析失败，当场改查公共 DNS。
//! - 系统 DNS 给了地址却连不上（TCP 连不上、TLS 握手失败、迟迟建不成），[`HOLD`] 之内这个主机的新连接直接用公共 DNS
//!   的地址。这里只管下一次连接去哪，重试与换源仍由调用方做。
//! - 公共 DNS 给的地址也连不上，撤回到系统 DNS，[`HOLD`] 之内不再为它查。
//!
//! 同一批并发连接里偶尔断一条是线路抖动，不是地址不对：一路上 [`HOLD`] 之内连成过，就不因为个别失败换走；断的那条先出
//! 结果、已经换走了的，等同一批里有连成的再换回来。
//!
//! 受守卫的客户端不按上面这几条换：它的地址要先核对才能连。它只在系统 DNS 给公网主机的地址全是未指定地址或本机地址时
//! 改用公共 DNS 的地址，见 [`DnsFallback::resolve_for_guard`]。
//!
//! 主机名从解析器这一侧拿（[`FallbackResolver`]），建连成没成从连接器外层看（[`ConnectLayer`]）：reqwest 交给外层的
//! 请求类型读不到主机名。两头靠任务局部的 [`Attempt`] 对上：reqwest 在建连的同一个 future 里调用解析器。
//! 地址写在网址里的、域名交给代理解析的连接都不经过解析器，这里也就不记账。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::sync::OnceCell;

use crate::error::error_with_causes;
use crate::http::{BodyReadError, read_body_capped, resolve_host_addrs};
use crate::proxy::ProxyHostFilter;

/// 一个主机改用公共 DNS、或撤回到系统 DNS 之后维持多久；一路上连成过，也在这段时间里算它是通的。
const HOLD: Duration = Duration::from_secs(10 * 60);

/// 公共 DNS 自己查不通时多久不再问它。查不通多半是整个断了网，恢复联网后不该再等 [`HOLD`] 那么久。
const UNANSWERED_PAUSE: Duration = Duration::from_secs(60);

/// 建连多久没有结果就算连不上。还有别的源可换时，元数据请求等响应头只等 5 秒就丢下请求换源，等不到建连自己的超时；
/// 只认超时的话，建连没有回音的主机在那里永远记不上账。
const STUCK_AFTER: Duration = Duration::from_secs(4);

/// 公共 DNS 的 JSON 查询接口，依次是阿里公共 DNS 与 DNSPod。直接写 IP（两家的证书都含 IP）：写域名的话查询之前还得先过
/// 一遍系统 DNS。
const DOH_ENDPOINTS: [&str; 2] = ["https://223.5.5.5/resolve", "https://1.12.12.12/resolve"];

/// 每一家公共 DNS 的查询时限，连同建连与读应答。
const DOH_TIMEOUT: Duration = Duration::from_secs(3);

/// 查询应答的读取上限，正常的只有一两 KB。
const DOH_MAX_BYTES: u64 = 64 * 1024;

/// 应答里 A 记录的类型号。
const RECORD_TYPE_A: u16 = 1;

/// 不会出现在公网 DNS 里的后缀：局域网里自己用的，加上保留给测试与文档的。问公共 DNS 查不到，还把内网的主机名发了出去。
const PRIVATE_SUFFIXES: [&str; 13] = [
    "localhost",
    "localdomain",
    "local",
    "lan",
    "home",
    "home.arpa",
    "internal",
    "intranet",
    "corp",
    "private",
    "test",
    "example",
    "invalid",
];

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type SystemLookup =
    Box<dyn Fn(String) -> BoxFuture<std::io::Result<Vec<SocketAddr>>> + Send + Sync>;
/// 按主机记的选路。
type Book = Mutex<HashMap<String, HostState>>;

tokio::task_local! {
    /// 正在建的这条连接。由 [`ConnectLayer`] 设好，解析器往里写查了谁、从哪查到的。
    static ATTEMPT: Arc<Attempt>;
}

/// 公共 DNS 兜底的状态：哪些主机的系统 DNS 用不了。克隆出来的共用同一份，所以同一份
/// [`HttpConfig`](crate::http::HttpConfig) 建出的全部客户端共用结论：一个客户端发现某个主机连不上，别的客户端的下一条连接就跟着换。
#[derive(Clone)]
pub struct DnsFallback(Arc<Inner>);

struct Inner {
    system: SystemLookup,
    doh: Doh,
    hosts: Book,
    /// 受守卫的客户端改问公共 DNS 的记录，见 [`DnsFallback::resolve_for_guard`]。不记进 `hosts`：系统 DNS 给的本机
    /// 地址可能正是 hosts 文件指给本机加速工具的，共享客户端连得上，不能因为受守卫的一方拒收就让它也绕开。
    guard_hosts: Book,
}

impl Default for DnsFallback {
    fn default() -> Self {
        Self::with(
            Box::new(|host| Box::pin(resolve_host_addrs(host))),
            DOH_ENDPOINTS
                .iter()
                .map(|url| reqwest::Url::parse(url).expect("写死的查询地址是合法网址"))
                .collect(),
        )
    }
}

impl std::fmt::Debug for DnsFallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsFallback").finish_non_exhaustive()
    }
}

impl DnsFallback {
    fn with(system: SystemLookup, endpoints: Vec<reqwest::Url>) -> Self {
        Self(Arc::new(Inner {
            system,
            doh: Doh {
                endpoints,
                client: OnceLock::new(),
            },
            hosts: Mutex::new(HashMap::new()),
            guard_hosts: Mutex::new(HashMap::new()),
        }))
    }

    /// 装到客户端构建器上。`proxy_hosts` 认得出连接目标是不是代理服务器自己，`connect_timeout` 是这个客户端的建连超时。
    pub(crate) fn install(
        &self,
        builder: reqwest::ClientBuilder,
        proxy_hosts: ProxyHostFilter,
        connect_timeout: Duration,
    ) -> reqwest::ClientBuilder {
        builder
            .dns_resolver(FallbackResolver {
                fallback: self.clone(),
                proxy_hosts,
            })
            .connector_layer(ConnectLayer {
                fallback: self.clone(),
                patience: connect_timeout.min(STUCK_AFTER),
            })
    }

    /// 给公网主机 `name` 找地址，系统 DNS 与公共 DNS 选哪一路按记录来。
    async fn resolve(
        &self,
        name: String,
        attempt: Option<Arc<Attempt>>,
    ) -> std::io::Result<Vec<SocketAddr>> {
        let host = host_key(&name);
        let note = |source, addrs: Vec<IpAddr>, since| {
            if let Some(attempt) = &attempt {
                attempt.note(Lookup {
                    host: host.clone(),
                    source,
                    addrs,
                    since,
                });
            }
        };
        let started = attempt
            .as_ref()
            .map_or_else(Instant::now, |attempt| attempt.started);
        let (switch, system_error, mut since) = match self.route(&host, Instant::now()) {
            Route::Public { switch, .. } => (switch, None, started),
            Route::Paused { .. } => return (self.0.system)(name).await,
            Route::System => {
                note(Source::System, Vec::new(), started);
                let error = match (self.0.system)(name.clone()).await {
                    Ok(addrs) if !addrs.is_empty() => {
                        let ips = addrs.iter().map(SocketAddr::ip).collect();
                        note(Source::System, ips, started);
                        return Ok(addrs);
                    }
                    Ok(_) => std::io::Error::other("系统 DNS 没有给出地址"),
                    Err(err) => err,
                };
                let reason = error_with_causes(&error);
                match self.system_lookup_failed(&self.0.hosts, &host, Vec::new(), reason) {
                    Some(switch) => (switch, Some(error), Instant::now()),
                    None => return Err(error),
                }
            }
        };
        note(Source::Public(Arc::clone(&switch)), Vec::new(), since);
        let answered = switch.answer.initialized();
        if let Some(mut addrs) = self.public_addrs(&self.0.hosts, &host, &switch).await {
            if !answered {
                since = Instant::now();
            }
            // 应答只查一次、反复用，每次打乱顺序：照原样用的话，全部连接都压在排第一的节点上。
            fastrand::shuffle(&mut addrs);
            note(Source::Public(Arc::clone(&switch)), addrs.clone(), since);
            return Ok(addrs.into_iter().map(|ip| SocketAddr::new(ip, 0)).collect());
        }
        // 公共 DNS 查不到，这个主机已经撤回到系统 DNS。这一次的成败不再说明什么。
        if let Some(attempt) = &attempt {
            attempt.take();
        }
        match system_error {
            Some(error) => Err(error),
            None => (self.0.system)(name).await,
        }
    }

    /// 公共 DNS 给这个主机的地址；一次切换只查一次，同时来的几条连接等同一个结果。查不到时在 `book` 里撤回到系统 DNS
    /// 并返回 `None`。
    async fn public_addrs(&self, book: &Book, host: &str, switch: &Switch) -> Option<Vec<IpAddr>> {
        switch
            .answer
            .get_or_init(|| async {
                match self.0.doh.lookup(host).await {
                    Ok(addrs) => {
                        tracing::info!(
                            host,
                            system = %AddrList(&switch.system_addrs),
                            public = %AddrList(&addrs),
                            reason = %switch.reason,
                            "系统 DNS 的结果用不了，改用公共 DNS 的地址"
                        );
                        Some(addrs)
                    }
                    Err(error) => {
                        tracing::info!(
                            host,
                            system = %AddrList(&switch.system_addrs),
                            reason = %switch.reason,
                            error = %error,
                            "系统 DNS 的结果用不了，公共 DNS 也没有查到，仍用系统 DNS"
                        );
                        self.pause(book, host, UNANSWERED_PAUSE);
                        None
                    }
                }
            })
            .await
            .clone()
    }

    fn route(&self, host: &str, now: Instant) -> Route {
        state_of(&mut self.hosts(), host, now).route.clone()
    }

    /// 受守卫的客户端解析 `name` 用：照旧用系统 DNS，只在它给公网主机的地址全是未指定地址或本机地址时改用公共 DNS 的地址。
    /// 公共 DNS 查不到、或这个主机刚撤回到系统 DNS 时，交回系统 DNS 的原样结果。不论哪一路给的，地址都由调用方逐个核对。
    ///
    /// 有的网络把封锁的域名解析成 0.0.0.0 或 127.0.0.1，公网主机的地址全落在这两类，几乎只可能是这种污染；受守卫的客户端
    /// 拒收这类地址，不改问的话一律被拒。混进了别的地址、或者指向私网段的不改问：那可能是内网自己的解析，照样拒掉。
    /// 改问的结论只记在受守卫的客户端自己的记录里，解析器与发请求前的本地核对共用，一次切换只查一次公共 DNS。
    pub(crate) async fn resolve_for_guard(&self, name: String) -> std::io::Result<Vec<SocketAddr>> {
        let addrs = (self.0.system)(name.clone()).await?;
        let host = host_key(&name);
        let sinkholed = !addrs.is_empty() && addrs.iter().all(|addr| is_sinkhole(addr.ip()));
        if !sinkholed || !is_public_name(&host) {
            return Ok(addrs);
        }
        let book = &self.0.guard_hosts;
        let system_addrs = addrs.iter().map(SocketAddr::ip).collect();
        let reason = "系统 DNS 只给出了未指定地址或本机地址".to_owned();
        let Some(switch) = self.system_lookup_failed(book, &host, system_addrs, reason) else {
            return Ok(addrs);
        };
        match self.public_addrs(book, &host, &switch).await {
            Some(public) => Ok(public
                .into_iter()
                .map(|ip| SocketAddr::new(ip, 0))
                .collect()),
            None => Ok(addrs),
        }
    }

    /// 系统 DNS 没给出用得上的地址，在 `book` 里换到公共 DNS。`system_addrs` 是它给了却用不上的地址，解析失败时为空。
    /// 解析期间别的连接已经把这个主机撤回到系统 DNS 时返回 `None`。
    fn system_lookup_failed(
        &self,
        book: &Book,
        host: &str,
        system_addrs: Vec<IpAddr>,
        reason: String,
    ) -> Option<Arc<Switch>> {
        let now = Instant::now();
        let mut hosts = lock(book);
        let state = state_of(&mut hosts, host, now);
        match &state.route {
            Route::Public { switch, .. } => Some(Arc::clone(switch)),
            Route::Paused { .. } => None,
            Route::System => {
                let switch = Arc::new(Switch::new(system_addrs, reason));
                *state = HostState::public(Arc::clone(&switch), now);
                Some(switch)
            }
        }
    }

    fn pause(&self, book: &Book, host: &str, duration: Duration) {
        let now = Instant::now();
        *state_of(&mut lock(book), host, now) = HostState::paused(now + duration);
    }

    /// 一条连接连成了。同一批里断掉的往往比连成的先出结果，主机可能已经因此换走，这时换回连成的这一路。
    fn connected(&self, lookup: Lookup, now: Instant) {
        let mut hosts = self.hosts();
        let state = state_of(&mut hosts, &lookup.host, now);
        if !state.route.hands_out(&lookup.source) {
            match (lookup.source, &state.route) {
                // 公共 DNS 的地址已经连成过就不换回去：系统 DNS 的地址拖到这时才连成，不比它好。
                (Source::System, Route::Public { .. }) if state.connected_at.is_none() => {
                    tracing::info!(
                        host = %lookup.host,
                        system = %AddrList(&lookup.addrs),
                        "系统 DNS 的地址也有连成的，改回系统 DNS"
                    );
                    *state = HostState::default();
                }
                (Source::Public(switch), Route::Paused { .. }) => {
                    tracing::info!(
                        host = %lookup.host,
                        public = %AddrList(&lookup.addrs),
                        "公共 DNS 的地址也有连成的，继续用公共 DNS"
                    );
                    *state = HostState::public(switch, now);
                }
                _ => return,
            }
        }
        state.connected_at = Some(now);
    }

    fn connect_failed(&self, lookup: Lookup, reason: String, now: Instant) {
        let mut hosts = self.hosts();
        let state = state_of(&mut hosts, &lookup.host, now);
        let works = state
            .connected_at
            .is_some_and(|at| now.saturating_duration_since(at) < HOLD);
        // 同时在建的别的连接可能已经让这个主机换了一路，迟到的失败说的是上一路，不再作数。
        if works || !state.route.hands_out(&lookup.source) {
            return;
        }
        match &state.route {
            Route::System => {
                let switch = Arc::new(Switch::new(lookup.addrs, reason));
                *state = HostState::public(switch, now);
            }
            // 查询还没回来，这次建连就等不下去了：与查不通一样处理。
            Route::Public { switch, .. } if lookup.addrs.is_empty() => {
                tracing::info!(
                    host = %lookup.host,
                    system = %AddrList(&switch.system_addrs),
                    reason = %reason,
                    "公共 DNS 迟迟没有应答，改回系统 DNS"
                );
                *state = HostState::paused(now + UNANSWERED_PAUSE);
            }
            Route::Public { switch, .. } => {
                tracing::info!(
                    host = %lookup.host,
                    public = %AddrList(&lookup.addrs),
                    system = %AddrList(&switch.system_addrs),
                    reason = %reason,
                    "公共 DNS 给的地址也连不上，改回系统 DNS"
                );
                *state = HostState::paused(now + HOLD);
            }
            Route::Paused { .. } => {}
        }
    }

    fn hosts(&self) -> MutexGuard<'_, HashMap<String, HostState>> {
        lock(&self.0.hosts)
    }
}

fn lock(book: &Book) -> MutexGuard<'_, HashMap<String, HostState>> {
    // 锁里只有取值与赋值，中毒了里面的记录也是完整的。
    book.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 主机此刻的记录；过了期的当场还原成先用系统 DNS。
fn state_of<'a>(
    hosts: &'a mut HashMap<String, HostState>,
    host: &str,
    now: Instant,
) -> &'a mut HostState {
    let state = hosts.entry(host.to_owned()).or_default();
    match state.route {
        Route::Public { until, .. } | Route::Paused { until } if now >= until => {
            *state = HostState::default();
        }
        _ => {}
    }
    state
}

#[derive(Default)]
struct HostState {
    route: Route,
    /// 现在这一路最近一次连成的时刻。
    connected_at: Option<Instant>,
}

impl HostState {
    fn public(switch: Arc<Switch>, now: Instant) -> Self {
        Self {
            route: Route::Public {
                switch,
                until: now + HOLD,
            },
            connected_at: None,
        }
    }

    fn paused(until: Instant) -> Self {
        Self {
            route: Route::Paused { until },
            connected_at: None,
        }
    }
}

/// 一个主机的新连接从哪拿地址。
#[derive(Clone, Default)]
enum Route {
    /// 先用系统 DNS，用不了再换。
    #[default]
    System,
    /// 到 `until` 之前用公共 DNS 的地址。
    Public { switch: Arc<Switch>, until: Instant },
    /// 公共 DNS 也帮不上忙，到 `until` 之前只用系统 DNS。
    Paused { until: Instant },
}

impl Route {
    /// 现在这一路给出的地址是不是 `source` 那一边的。[`Route::Paused`] 期间系统 DNS 那边的成败都不记。
    fn hands_out(&self, source: &Source) -> bool {
        matches!(
            (self, source),
            (Route::System, Source::System) | (Route::Public { .. }, Source::Public(_))
        )
    }
}

/// 日志里的地址列表，逐个写成 `/1.2.3.4` 或 `[2001:db8::1]`。诊断包按上下文认 IP，`[a, b]` 里末一个没有上下文，会原样留下。
struct AddrList<'a>(&'a [IpAddr]);

impl std::fmt::Display for AddrList<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            return f.write_str("无");
        }
        for (index, addr) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(" ")?;
            }
            match addr {
                IpAddr::V4(v4) => write!(f, "/{v4}")?,
                IpAddr::V6(v6) => write!(f, "[{v6}]")?,
            }
        }
        Ok(())
    }
}

/// 一次从系统 DNS 换到公共 DNS。
struct Switch {
    /// 用不上的系统 DNS 地址：连不上的，或者受守卫的客户端拿到的未指定地址与本机地址；解析失败时为空。
    system_addrs: Vec<IpAddr>,
    /// 换走的原因，带错误链。
    reason: String,
    /// 公共 DNS 的应答，`None` 表示没有查到。
    answer: OnceCell<Option<Vec<IpAddr>>>,
}

impl Switch {
    fn new(system_addrs: Vec<IpAddr>, reason: String) -> Self {
        Self {
            system_addrs,
            reason,
            answer: OnceCell::new(),
        }
    }
}

enum Source {
    System,
    Public(Arc<Switch>),
}

/// 一条连接用的是哪个主机、哪一路给的地址。解析还没出结果时 `addrs` 为空。
struct Lookup {
    host: String,
    source: Source,
    addrs: Vec<IpAddr>,
    /// 从何时起在等这一路。等系统 DNS 解析失败、等公共 DNS 应答花掉的时间，不算到公共 DNS 给的地址头上。
    since: Instant,
}

/// 一次建连。没有经过解析器、或解析结果不归这里管时 `lookup` 是空的。
struct Attempt {
    started: Instant,
    lookup: Mutex<Option<Lookup>>,
}

impl Attempt {
    fn begin() -> Self {
        Self {
            started: Instant::now(),
            lookup: Mutex::new(None),
        }
    }

    fn note(&self, lookup: Lookup) {
        *self.lookup.lock().unwrap_or_else(PoisonError::into_inner) = Some(lookup);
    }

    fn take(&self) -> Option<Lookup> {
        self.lookup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// 主机名的归一写法：小写，去掉表示根的末尾句点。
fn host_key(name: &str) -> String {
    name.trim_end_matches('.').to_ascii_lowercase()
}

/// 污染常把域名解析到的地址：未指定地址（`0.0.0.0`、`::`）与本机地址。
fn is_sinkhole(ip: IpAddr) -> bool {
    ip.is_unspecified() || ip.is_loopback()
}

/// 这个主机名可不可以拿去问公共 DNS。不带点的是局域网里的机器名。
fn is_public_name(host: &str) -> bool {
    host.contains('.')
        && !PRIVATE_SUFFIXES.iter().any(|suffix| {
            host.strip_suffix(suffix)
                .is_some_and(|rest| rest.ends_with('.'))
        })
}

struct FallbackResolver {
    fallback: DnsFallback,
    proxy_hosts: ProxyHostFilter,
}

impl reqwest::dns::Resolve for FallbackResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let name = name.as_str().to_owned();
        let covered =
            is_public_name(&host_key(&name)) && !self.proxy_hosts.is_proxy_host(&host_key(&name));
        let fallback = self.fallback.clone();
        Box::pin(async move {
            let addrs = if covered {
                let attempt = ATTEMPT.try_with(Arc::clone).ok();
                fallback.resolve(name, attempt).await
            } else {
                (fallback.0.system)(name).await
            }
            .map_err(|err| Box::new(err) as BoxError)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// 包住整个建连过程（解析、TCP、TLS 握手），把成败记到解析器报上来的主机名下。
#[derive(Clone)]
struct ConnectLayer {
    fallback: DnsFallback,
    /// 建连多久没有结果就算连不上。
    patience: Duration,
}

impl<S> tower::Layer<S> for ConnectLayer {
    type Service = ConnectService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ConnectService {
            inner,
            layer: self.clone(),
        }
    }
}

#[derive(Clone)]
struct ConnectService<S> {
    inner: S,
    layer: ConnectLayer,
}

impl<S, Request> tower::Service<Request> for ConnectService<S>
where
    S: tower::Service<Request, Error = BoxError>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = BoxError;
    type Future = BoxFuture<Result<S::Response, BoxError>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let attempt = Arc::new(Attempt::begin());
        let watch = ConnectWatch {
            fallback: self.layer.fallback.clone(),
            attempt: Arc::clone(&attempt),
            patience: self.layer.patience,
        };
        let connecting = self.inner.call(request);
        Box::pin(ATTEMPT.scope(attempt, async move {
            let outcome = connecting.await;
            match &outcome {
                Ok(_) => watch.connected(),
                Err(err) => watch.failed(error_with_causes(err.as_ref())),
            }
            outcome
        }))
    }
}

/// 盯着一次建连。reqwest 的建连超时包在 [`ConnectLayer`] 外面，到点直接丢掉里面的 future，这里收不到错误；调用方自己的
/// 时限与取消也是丢掉。所以在析构时看这一路等了多久（[`Lookup::since`]）：等够了 `patience` 的算连不上，没等够的是调用方
/// 不要了，不记账。
struct ConnectWatch {
    fallback: DnsFallback,
    attempt: Arc<Attempt>,
    patience: Duration,
}

impl ConnectWatch {
    fn connected(&self) {
        if let Some(lookup) = self.attempt.take() {
            self.fallback.connected(lookup, Instant::now());
        }
    }

    fn failed(&self, reason: String) {
        if let Some(lookup) = self.attempt.take() {
            self.fallback.connect_failed(lookup, reason, Instant::now());
        }
    }
}

impl Drop for ConnectWatch {
    fn drop(&mut self) {
        // 已经有了成败的，记录在那时就取走了。
        let Some(lookup) = self.attempt.take() else {
            return;
        };
        let waited = lookup.since.elapsed();
        if waited >= self.patience {
            let reason = format!("等了 {} 毫秒没有连上", waited.as_millis());
            self.fallback.connect_failed(lookup, reason, Instant::now());
        }
    }
}

/// 公共 DNS 的查询客户端。
struct Doh {
    endpoints: Vec<reqwest::Url>,
    client: OnceLock<reqwest::Client>,
}

impl Doh {
    /// 依次问各家，用第一个给出 IPv4 地址的应答；都不行时交回各家的失败原因。
    async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        let mut failures = Vec::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            match self.ask(endpoint, host).await {
                Ok(addrs) => return Ok(addrs),
                Err(err) => failures.push(format!("{endpoint}：{}", error_with_causes(&err))),
            }
        }
        Err(failures.join("；"))
    }

    async fn ask(&self, endpoint: &reqwest::Url, host: &str) -> Result<Vec<IpAddr>, DohError> {
        let mut url = endpoint.clone();
        url.query_pairs_mut()
            .append_pair("name", host)
            .append_pair("type", "A");
        let response = self.client()?.get(url).send().await?.error_for_status()?;
        let body = read_body_capped(response, DOH_MAX_BYTES).await?;
        let answer: DohAnswer = serde_json::from_slice(&body)?;
        let addrs = answer
            .records
            .iter()
            .filter(|record| record.kind == RECORD_TYPE_A)
            .map(|record| record.data.parse::<Ipv4Addr>().map(IpAddr::V4))
            .collect::<Result<Vec<_>, _>>()?;
        if addrs.is_empty() {
            return Err(DohError::NoAddress {
                status: answer.status,
            });
        }
        Ok(addrs)
    }

    /// 第一次要查时才建：绝大多数玩家的系统 DNS 没有问题，用不到它。查询地址写的是 IP，又不走代理，不会绕回本机制。
    fn client(&self) -> Result<&reqwest::Client, DohError> {
        if let Some(client) = self.client.get() {
            return Ok(client);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(DOH_TIMEOUT)
            .build()?;
        Ok(self.client.get_or_init(|| client))
    }
}

/// 查询应答里用得到的几项。
#[derive(serde::Deserialize)]
struct DohAnswer {
    #[serde(rename = "Status")]
    status: u32,
    /// 域名不存在或没有这类记录时整项都没有。
    #[serde(rename = "Answer", default)]
    records: Vec<DohRecord>,
}

#[derive(serde::Deserialize)]
struct DohRecord {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

#[derive(Debug, thiserror::Error)]
enum DohError {
    #[error("查询没有完成")]
    Request(#[from] reqwest::Error),
    #[error("应答没有读完")]
    Body(#[from] BodyReadError),
    #[error("应答不是约定的 JSON")]
    Json(#[from] serde_json::Error),
    #[error("A 记录里不是 IPv4 地址")]
    Address(#[from] std::net::AddrParseError),
    #[error("没有 A 记录（应答状态 {status}）")]
    NoAddress { status: u32 },
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::http::{
        HttpConfig, build_client_with, build_guarded_client_with, check_host_not_lan, host_refusal,
    };
    use crate::net_guard::HostRefusal;
    use crate::proxy::{ManualProxy, ProxyProtocol, ProxySetting};

    const HOST: &str = "files.example.com";
    const LOOPBACK: &str = "127.0.0.1";

    /// 诊断包的脱敏规则认得这种写法，见 `petalfall-launch` 的 `redact` 里同样写法的用例。
    #[test]
    fn logged_addresses_each_carry_their_own_context() {
        let addrs =
            ["203.0.113.7", "198.51.100.2", "2001:db8::1"].map(|ip| ip.parse::<IpAddr>().unwrap());
        assert_eq!(
            AddrList(&addrs).to_string(),
            "/203.0.113.7 /198.51.100.2 [2001:db8::1]"
        );
        assert_eq!(AddrList(&[]).to_string(), "无");
    }

    /// 换掉系统 DNS 与公共 DNS 之后的兜底，附带系统 DNS 被问过几次。
    struct Rig {
        fallback: DnsFallback,
        system_asked: Arc<AtomicUsize>,
        doh: MockServer,
    }

    impl Rig {
        /// `system` 是系统 DNS 给 [`HOST`] 的地址，`None` 表示解析失败；`public` 是公共 DNS 的 A 记录。
        async fn new(system: Option<&str>, public: &str) -> Self {
            Self::with_slow_system(Duration::ZERO, system, public).await
        }

        /// 同 [`Rig::new`]，系统 DNS 过 `delay` 才有结果。
        async fn with_slow_system(delay: Duration, system: Option<&str>, public: &str) -> Self {
            let doh = MockServer::start().await;
            mount_answer(&doh, "/resolve", public).await;
            let system_asked = Arc::new(AtomicUsize::new(0));
            let asked = Arc::clone(&system_asked);
            let system: Option<IpAddr> = system.map(|ip| ip.parse().unwrap());
            let fallback = DnsFallback::with(
                Box::new(move |_| {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move {
                        tokio::time::sleep(delay).await;
                        system
                            .map(|ip| vec![SocketAddr::new(ip, 0)])
                            .ok_or_else(|| std::io::Error::other("不知道这样的主机"))
                    })
                }),
                vec![endpoint(&doh, "/resolve")],
            );
            Self {
                fallback,
                system_asked,
                doh,
            }
        }

        /// 用这份兜底的共享客户端，不留空闲连接：每个请求都重新建连、重新解析。
        fn client(&self, connect_timeout: Duration) -> reqwest::Client {
            self.client_via(ProxySetting::Direct, connect_timeout)
        }

        fn client_via(&self, proxy: ProxySetting, connect_timeout: Duration) -> reqwest::Client {
            build_client_with(&HttpConfig {
                proxy,
                connect_timeout,
                pool_idle_per_host: 0,
                dns_fallback: self.fallback.clone(),
                ..HttpConfig::default()
            })
            .unwrap()
        }

        fn system_asked(&self) -> usize {
            self.system_asked.load(Ordering::SeqCst)
        }

        async fn doh_asked(&self) -> usize {
            self.doh.received_requests().await.unwrap().len()
        }
    }

    const PATIENT: Duration = Duration::from_secs(15);

    fn endpoint(server: &MockServer, at: &str) -> reqwest::Url {
        reqwest::Url::parse(&format!("{}{at}", server.uri())).unwrap()
    }

    /// 应答带一条 CNAME：实际的应答大多先给别名，再给 A 记录。
    async fn mount_answer(server: &MockServer, at: &str, ip: &str) {
        let body = format!(
            r#"{{"Status":0,"TC":false,"Answer":[
                {{"name":"{HOST}.","TTL":60,"type":5,"data":"edge.example.net."}},
                {{"name":"edge.example.net.","TTL":60,"type":1,"data":"{ip}"}}]}}"#
        );
        Mock::given(method("GET"))
            .and(path(at))
            .and(query_param("name", HOST))
            .and(query_param("type", "A"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
    }

    /// 只在 127.0.0.1 上听的文件服务器，返回它在 [`HOST`] 名下的地址。
    async fn file_server() -> (MockServer, String) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_string("jar"))
            .mount(&server)
            .await;
        let url = format!("http://{HOST}:{}/a.jar", server.address().port());
        (server, url)
    }

    async fn fetch(client: &reqwest::Client, url: &str) -> reqwest::Result<String> {
        client.get(url).send().await?.text().await
    }

    /// 收下连接后照 `then` 处理的端口，返回它在 [`HOST`] 名下的 https 地址。
    fn tls_port(then: impl Fn(std::net::TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let url = format!(
            "https://{HOST}:{}/a.jar",
            listener.local_addr().unwrap().port()
        );
        std::thread::spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                then(stream);
            }
        });
        url
    }

    /// 收下连接后一直不应答，TLS 握手停在半路。
    fn silent_port() -> String {
        let held = Mutex::new(Vec::new());
        tls_port(move |stream| held.lock().unwrap().push(stream))
    }

    fn lookup(source: Source) -> Lookup {
        Lookup {
            host: HOST.to_owned(),
            source,
            addrs: vec![LOOPBACK.parse().unwrap()],
            since: Instant::now(),
        }
    }

    fn public() -> Source {
        Source::Public(Arc::new(Switch::new(Vec::new(), "连接被重置".to_owned())))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_the_system_cannot_resolve_is_answered_by_public_dns_at_once() {
        let (_files, url) = file_server().await;
        let rig = Rig::new(None, LOOPBACK).await;
        let client = rig.client(PATIENT);

        assert_eq!(fetch(&client, &url).await.unwrap(), "jar");
        assert_eq!(fetch(&client, &url).await.unwrap(), "jar");
        assert_eq!(rig.system_asked(), 1, "第二条连接不该再等一遍系统 DNS");
        assert_eq!(rig.doh_asked().await, 1, "一次切换只查一次公共 DNS");
    }

    /// 同一份配置建出的客户端共用结论：一个撞过，另一个直接用公共 DNS。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreachable_system_address_sends_the_next_connection_to_public_dns() {
        let (_files, url) = file_server().await;
        // 文件服务器没有在 127.0.0.2 上听，连过去被拒绝。
        let rig = Rig::new(Some("127.0.0.2"), LOOPBACK).await;

        let err = fetch(&rig.client(PATIENT), &url).await.unwrap_err();
        assert!(err.is_connect(), "{err:?}");
        assert_eq!(rig.doh_asked().await, 0, "系统 DNS 给了地址时先用它");

        assert_eq!(fetch(&rig.client(PATIENT), &url).await.unwrap(), "jar");
        assert_eq!((rig.system_asked(), rig.doh_asked().await), (1, 1));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn when_public_dns_addresses_fail_too_the_system_is_used_again_without_asking() {
        // 收下连接就断开：TLS 握手被掐断。
        let url = tls_port(drop);
        let rig = Rig::new(Some(LOOPBACK), LOOPBACK).await;
        let client = rig.client(PATIENT);

        for (round, asked) in [(1, (1, 0)), (2, (1, 1)), (3, (2, 1)), (4, (3, 1))] {
            let err = fetch(&client, &url).await.unwrap_err();
            assert!(err.is_connect(), "第 {round} 次：{err:?}");
            assert_eq!(
                (rig.system_asked(), rig.doh_asked().await),
                asked,
                "第 {round} 次之后系统 DNS 与公共 DNS 各被问过几次"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connect_timeout_counts_but_a_request_dropped_early_does_not() {
        let url = silent_port();
        let rig = Rig::new(Some(LOOPBACK), LOOPBACK).await;

        let dropped = tokio::time::timeout(
            Duration::from_millis(300),
            fetch(&rig.client(PATIENT), &url),
        )
        .await;
        assert!(dropped.is_err(), "这个端口不应答，请求不该有结果");
        assert_eq!(rig.system_asked(), 1);

        let hasty = rig.client(Duration::from_secs(1));
        let err = fetch(&hasty, &url).await.unwrap_err();
        assert!(err.is_connect() && err.is_timeout(), "{err:?}");
        assert_eq!(
            (rig.system_asked(), rig.doh_asked().await),
            (2, 0),
            "丢下的请求不算连不上，第二次仍先用系统 DNS"
        );

        fetch(&hasty, &url).await.unwrap_err();
        assert_eq!((rig.system_asked(), rig.doh_asked().await), (2, 1));
    }

    /// 系统 DNS 拖了很久才报解析失败：剩下那点时间不够公共 DNS 的地址连成，不能因此判它连不上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn time_spent_on_the_system_resolver_is_not_held_against_public_addresses() {
        let url = silent_port();
        let rig = Rig::with_slow_system(Duration::from_secs(1), None, LOOPBACK).await;
        let client = rig.client(Duration::from_secs(2));
        let route = || rig.fallback.route(HOST, Instant::now());

        fetch(&client, &url).await.unwrap_err();
        assert!(matches!(route(), Route::Public { .. }));
        // 第二次一上来就连公共 DNS 的地址，等满了建连超时。
        fetch(&client, &url).await.unwrap_err();
        assert!(matches!(route(), Route::Paused { .. }));
        assert_eq!((rig.system_asked(), rig.doh_asked().await), (1, 1));
    }

    /// 连不上的是代理服务器，换 DNS 帮不上忙，也不该把代理的主机名发出去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_proxy_server_itself_is_never_looked_up_on_public_dns() {
        let rig = Rig::new(None, LOOPBACK).await;
        let proxy = ManualProxy::new(ProxyProtocol::Http, HOST, 7890).unwrap();
        let client = rig.client_via(ProxySetting::Manual(proxy), PATIENT);
        for _ in 0..2 {
            let err = fetch(&client, "http://cdn.example.com/a.jar")
                .await
                .unwrap_err();
            assert!(err.is_connect(), "{err:?}");
        }
        assert_eq!((rig.system_asked(), rig.doh_asked().await), (2, 0));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn local_names_stay_on_the_system_resolver() {
        let rig = Rig::new(None, LOOPBACK).await;
        let err = fetch(&rig.client(PATIENT), "http://nas.lan/a.jar")
            .await
            .unwrap_err();
        assert!(err.is_connect(), "{err:?}");
        assert_eq!((rig.system_asked(), rig.doh_asked().await), (1, 0));

        for local in [
            "nas",
            "localhost",
            "printer.local",
            "router.home.arpa",
            "git.corp.internal",
            "mirror.test",
        ] {
            assert!(!is_public_name(&host_key(local)), "{local}");
        }
        for public in [
            "bmclapi2.bangbang93.com",
            "Files.Example.COM.",
            "mylan.net",
            "local.example.org",
            "notlocal",
        ] {
            assert_eq!(
                is_public_name(&host_key(public)),
                public.contains('.'),
                "{public}"
            );
        }
    }

    /// 公共 DNS 查不通：照旧用系统 DNS 的结果，报的也是系统 DNS 的错。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_system_error_comes_back_when_public_dns_has_no_answer_either() {
        let rig = Rig::new(None, LOOPBACK).await;
        rig.doh.reset().await;
        let client = rig.client(PATIENT);
        for _ in 0..2 {
            let err = fetch(&client, "http://files.example.com/a.jar")
                .await
                .unwrap_err();
            assert!(err.is_connect(), "{err:?}");
            assert!(
                error_with_causes(&err).ends_with("不知道这样的主机"),
                "{err:?}"
            );
        }
        assert_eq!(
            (rig.system_asked(), rig.doh_asked().await),
            (2, 1),
            "刚查不通过，第二次不再问公共 DNS"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_second_public_dns_is_asked_when_the_first_has_no_address() {
        let server = MockServer::start().await;
        Mock::given(path("/missing"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"Status":3}"#))
            .mount(&server)
            .await;
        Mock::given(path("/broken"))
            .respond_with(ResponseTemplate::new(502))
            .mount(&server)
            .await;
        mount_answer(&server, "/good", "203.0.113.7").await;
        let ask = async |paths: &[&str]| {
            Doh {
                endpoints: paths.iter().map(|at| endpoint(&server, at)).collect(),
                client: OnceLock::new(),
            }
            .lookup(HOST)
            .await
        };

        assert_eq!(
            ask(&["/missing", "/good"]).await.unwrap(),
            ["203.0.113.7".parse::<IpAddr>().unwrap()]
        );
        let failures = ask(&["/missing", "/broken"]).await.unwrap_err();
        assert!(failures.contains("没有 A 记录（应答状态 3）"), "{failures}");
        assert!(failures.contains("502"), "{failures}");
    }

    fn guarded_url() -> reqwest::Url {
        reqwest::Url::parse(&format!("https://{HOST}/a.png")).unwrap()
    }

    fn lan_refusal() -> Result<(), HostRefusal> {
        Err(HostRefusal::LanAddress {
            host: HOST.to_owned(),
        })
    }

    /// 被污染的域名解析成 0.0.0.0 或 127.0.0.1：受守卫的一方改用公共 DNS 的地址，核对过是公网地址就放行。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_guard_asks_public_dns_when_the_system_gives_only_sinkhole_addresses() {
        for sinkhole in ["0.0.0.0", LOOPBACK] {
            let rig = Rig::new(Some(sinkhole), "203.0.113.7").await;
            assert_eq!(
                check_host_not_lan(&guarded_url(), &rig.fallback).await,
                Ok(()),
                "{sinkhole}"
            );
            assert_eq!(
                rig.fallback
                    .resolve_for_guard(HOST.to_owned())
                    .await
                    .unwrap(),
                ["203.0.113.7:0".parse::<SocketAddr>().unwrap()]
            );
            assert_eq!(
                (rig.system_asked(), rig.doh_asked().await),
                (2, 1),
                "{sinkhole}：一次切换只查一次公共 DNS"
            );
        }
    }

    /// 公共 DNS 给的地址照样逐个核对：给了局域网地址，受守卫的客户端整次拒绝，请求不发出去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn public_dns_addresses_for_a_guard_are_checked_like_the_system_ones() {
        let (files, url) = file_server().await;
        let rig = Rig::new(Some(LOOPBACK), "192.168.1.5").await;
        let client = build_guarded_client_with(
            &HttpConfig {
                proxy: ProxySetting::Direct,
                dns_fallback: rig.fallback.clone(),
                ..HttpConfig::default()
            },
            false,
        )
        .unwrap();

        let err = client.get(&url).send().await.unwrap_err();
        assert_eq!(host_refusal(&err), lan_refusal().err());
        assert_eq!(
            check_host_not_lan(&guarded_url(), &rig.fallback).await,
            lan_refusal()
        );
        assert_eq!(rig.doh_asked().await, 1, "解析器问过公共 DNS");
        assert!(files.received_requests().await.unwrap().is_empty());
    }

    /// 只有公网主机的地址全是未指定地址或本机地址才改问。混进了别的地址的、内网主机名的不问公共 DNS，公共 DNS 查不到的
    /// 一分钟内不再问；这几种都照系统 DNS 的结果拒掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_guard_keeps_the_system_answer_unless_it_is_all_sinkhole() {
        let rig = Rig::new(Some(LOOPBACK), "203.0.113.7").await;
        let mixed_system: [SocketAddr; 2] =
            ["127.0.0.1:0", "203.0.113.9:0"].map(|addr| addr.parse().unwrap());
        let mixed = DnsFallback::with(
            Box::new(move |_| Box::pin(async move { Ok(mixed_system.to_vec()) })),
            vec![endpoint(&rig.doh, "/resolve")],
        );
        assert_eq!(
            mixed.resolve_for_guard(HOST.to_owned()).await.unwrap(),
            mixed_system
        );
        assert_eq!(
            check_host_not_lan(&guarded_url(), &mixed).await,
            lan_refusal()
        );
        let local = reqwest::Url::parse("https://nas.lan/a.png").unwrap();
        assert_eq!(
            check_host_not_lan(&local, &rig.fallback).await,
            Err(HostRefusal::LanAddress {
                host: "nas.lan".to_owned(),
            })
        );
        assert_eq!(rig.doh_asked().await, 0);

        rig.doh.reset().await;
        for _ in 0..2 {
            assert_eq!(
                check_host_not_lan(&guarded_url(), &rig.fallback).await,
                lan_refusal()
            );
        }
        assert_eq!(rig.doh_asked().await, 1, "刚查不通过，第二次不再问公共 DNS");
    }

    /// 系统 DNS 给的本机地址可能正是 hosts 文件指给本机加速工具的：受守卫的一方改问了公共 DNS，共享客户端照旧连系统
    /// DNS 给的地址，不跟着绕开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_guard_switch_leaves_the_shared_client_on_the_system_answer() {
        let (_files, url) = file_server().await;
        let rig = Rig::new(Some(LOOPBACK), "203.0.113.7").await;
        assert_eq!(
            rig.fallback
                .resolve_for_guard(HOST.to_owned())
                .await
                .unwrap(),
            ["203.0.113.7:0".parse::<SocketAddr>().unwrap()]
        );

        assert_eq!(fetch(&rig.client(PATIENT), &url).await.unwrap(), "jar");
        assert_eq!(rig.doh_asked().await, 1);
    }

    #[test]
    fn a_switch_lasts_for_the_hold_and_then_the_system_goes_first_again() {
        let fallback = DnsFallback::default();
        let start = Instant::now();
        fallback.connect_failed(lookup(Source::System), "连接被重置".to_owned(), start);
        let late = start + HOLD - Duration::from_secs(1);
        assert!(matches!(fallback.route(HOST, late), Route::Public { .. }));
        assert!(matches!(fallback.route(HOST, start + HOLD), Route::System));

        // 撤回到系统 DNS 之后也是到点放开。
        fallback.connect_failed(lookup(Source::System), "连接被重置".to_owned(), start);
        fallback.connect_failed(lookup(public()), "连接被重置".to_owned(), start);
        assert!(matches!(fallback.route(HOST, late), Route::Paused { .. }));
        // 撤回期间系统 DNS 的地址仍连不上，不再换。
        fallback.connect_failed(lookup(Source::System), "连接被重置".to_owned(), late);
        assert!(matches!(fallback.route(HOST, late), Route::Paused { .. }));
        assert!(matches!(fallback.route(HOST, start + HOLD), Route::System));
    }

    #[test]
    fn a_source_that_connected_recently_survives_a_stray_failure() {
        let fallback = DnsFallback::default();
        let start = Instant::now();
        fallback.connected(lookup(Source::System), start);
        fallback.connect_failed(lookup(Source::System), "超时".to_owned(), start);
        assert!(matches!(fallback.route(HOST, start), Route::System));

        let later = start + HOLD;
        fallback.connect_failed(lookup(Source::System), "超时".to_owned(), later);
        assert!(matches!(fallback.route(HOST, later), Route::Public { .. }));
        // 换之前就在建的连接这时才失败，说的是上一路。
        fallback.connect_failed(lookup(Source::System), "超时".to_owned(), later);
        assert!(matches!(fallback.route(HOST, later), Route::Public { .. }));

        fallback.connected(lookup(public()), later);
        fallback.connect_failed(lookup(public()), "超时".to_owned(), later);
        assert!(matches!(fallback.route(HOST, later), Route::Public { .. }));
    }

    /// 同一批连接里断掉的先出结果、连成的后出结果，结论与反过来的次序一样。
    #[test]
    fn a_stray_failure_that_lands_first_is_undone_by_a_later_success() {
        let fallback = DnsFallback::default();
        let now = Instant::now();
        let fail = |source| fallback.connect_failed(lookup(source), "连接被重置".to_owned(), now);

        fail(Source::System);
        fallback.connected(lookup(Source::System), now);
        fail(Source::System);
        assert!(matches!(fallback.route(HOST, now), Route::System));

        // 系统 DNS 的地址全断，公共 DNS 的地址断了一条、连成一条。
        let later = now + HOLD;
        fallback.connect_failed(lookup(Source::System), "连接被重置".to_owned(), later);
        fallback.connect_failed(lookup(public()), "连接被重置".to_owned(), later);
        assert!(matches!(fallback.route(HOST, later), Route::Paused { .. }));
        fallback.connected(lookup(public()), later);
        fallback.connect_failed(lookup(public()), "连接被重置".to_owned(), later);
        assert!(matches!(fallback.route(HOST, later), Route::Public { .. }));
        // 公共 DNS 的地址已经连成过，系统 DNS 的地址迟迟才连成，不换回去。
        fallback.connected(lookup(Source::System), later);
        assert!(matches!(fallback.route(HOST, later), Route::Public { .. }));
    }
}
