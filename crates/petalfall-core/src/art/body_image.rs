//! 介绍与更新日志里的配图：主机不限，只认 https，由后端下载进缩略图缓存，页面照旧经 `/thumb/` 取。
//!
//! 平台图标、画廊与资讯配图只认 [`super::THUMB_HOSTS`]。介绍与更新日志里的图是作者自己贴的，多数放在各种图床上，
//! 不在名单内；放开以后后端要替页面直连陌生主机，落点守在这里：
//!
//! - 只走 https，网址里不能带账户信息，主机直接写成局域网或本机地址的拒掉（[`admit`]）。
//! - 用受守卫客户端：它不自动跟跳转，每一跳照同样的规矩再核一遍；域名解析出局域网地址的，直连时由它的解析器拒掉，
//!   走代理时域名由代理解析，所以每一跳发请求前另在本机解析一次（`check_host_not_lan`，尽力而为；不分是否走代理，
//!   直连时同一个域名在本机解析两次）。受守卫客户端不因为连不上就改用公共 DNS：它的地址要先核对才能连。只有系统
//!   DNS 给的地址全是 0.0.0.0 或本机地址（有的网络这样污染图床的域名）时，这两处才改问公共 DNS，查来的地址照样核对。
//! - 不带 Referer、Cookie 与任何凭据：跳转是这里手动跟的，不会补 Referer，客户端也没有开 Cookie。
//! - 大小与格式的限额同缩略图：最多 [`THUMB_MAX_BYTES`]，只认 PNG / JPEG / GIF / WebP，SVG 徽章取下来也不显示。
//!
//! 名单内的主机照旧走缩略图那条路（http 也认），与放开之前一致。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use petalfall_base::dns_fallback::DnsFallback;
use petalfall_base::net_guard::{HostRefusal, is_lan_ip};
use reqwest::Url;

use super::remote::{THUMB_MAX_BYTES, THUMB_TIMEOUT, ThumbError};

/// 最多跟几跳，与下载引擎一致。
const MAX_REDIRECTS: usize = 10;

/// 一个主机连不上之后多久不再为它发请求。
const OUTAGE_HOLD: Duration = Duration::from_secs(5 * 60);

/// 下载介绍与更新日志里的配图用的客户端与记录：受守卫客户端，以及刚连不上的主机。随门面的共享客户端一起建、
/// 一起换：改了代理设置，之前连不上的主机换条线路可能就通了，记录跟着清空。
#[derive(Clone)]
pub(crate) struct BodyImageNet {
    http: reqwest::Client,
    /// 发请求前在本机核对域名时用，见 `check_host_not_lan`。
    dns_fallback: DnsFallback,
    outages: Arc<HostOutages>,
    guard: Guard,
}

impl BodyImageNet {
    /// `http` 须是拒收局域网地址的受守卫客户端，`dns_fallback` 取自建它的那份配置。
    pub(crate) fn new(http: reqwest::Client, dns_fallback: DnsFallback) -> Self {
        Self {
            http,
            dns_fallback,
            outages: Arc::default(),
            guard: Guard::STRICT,
        }
    }

    /// 测试用：本地模拟端点在本机、只说 http，放开这两条才测得到跳转与限额，其余规矩不变。
    #[cfg(test)]
    pub(crate) fn local(http: reqwest::Client) -> Self {
        Self {
            http,
            dns_fallback: DnsFallback::default(),
            outages: Arc::default(),
            guard: Guard {
                allow_http: true,
                allow_lan: true,
            },
        }
    }

    /// 地址能不能下：协议、账户信息与写成字面量的局域网地址，见 [`admit`]。
    pub(crate) fn admit(&self, url: &str) -> Result<Url, ThumbError> {
        let parsed = Url::parse(url).map_err(|e| ThumbError::InvalidUrl(format!("{url}：{e}")))?;
        admit(&parsed, self.guard).map_err(|reason| ThumbError::Refused {
            url: url.to_owned(),
            reason,
        })?;
        Ok(parsed)
    }

    /// 逐跳核对并跟随跳转，读回正文，最多 [`THUMB_MAX_BYTES`] 字节。整个过程（各跳与读正文）共用一个
    /// [`THUMB_TIMEOUT`] 的时限：图床每一跳各等满时限的话，一张图就能拖上好几倍。
    /// 还没等到响应就连不上、超时的，记下当时在连的主机。已经回了响应、读正文时超时的不记：主机是通的，
    /// 只是这张图大（几 MB 的动图）或线路慢，同一主机别的图照样取得到。
    pub(crate) async fn fetch(&self, url: Url) -> Result<Vec<u8>, ThumbError> {
        let origin = url.as_str().to_owned();
        let mut connecting = None;
        let outcome = tokio::time::timeout(THUMB_TIMEOUT, self.follow(url, &mut connecting)).await;
        match outcome {
            Ok(Ok(bytes)) => Ok(bytes),
            Ok(Err(err)) => {
                if let ThumbError::Http { source, .. } = &err
                    && petalfall_base::http::network_failure(source).is_some()
                    && let Some(host) = &connecting
                {
                    self.outages.note(host, Instant::now());
                }
                Err(err)
            }
            Err(_) => {
                if let Some(host) = &connecting {
                    self.outages.note(host, Instant::now());
                }
                Err(ThumbError::TimedOut {
                    url: origin,
                    seconds: THUMB_TIMEOUT.as_secs(),
                })
            }
        }
    }

    /// `connecting` 是正在连、还没回响应的那一跳的主机，收到响应就清掉。
    async fn follow(
        &self,
        mut hop: Url,
        connecting: &mut Option<String>,
    ) -> Result<Vec<u8>, ThumbError> {
        for _ in 0..=MAX_REDIRECTS {
            admit(&hop, self.guard).map_err(|reason| refused(&hop, reason))?;
            let host = hop.host_str().unwrap_or_default().to_ascii_lowercase();
            if self.outages.down(&host, Instant::now()) {
                return Err(ThumbError::HostUnreachable {
                    url: hop.into(),
                    host,
                });
            }
            *connecting = Some(host);
            if !self.guard.allow_lan {
                petalfall_base::http::check_host_not_lan(&hop, &self.dns_fallback)
                    .await
                    .map_err(|reason| refused(&hop, reason))?;
            }
            let response = self.http.get(hop.clone()).send().await.map_err(|source| {
                match petalfall_base::http::host_refusal(&source) {
                    Some(reason) => refused(&hop, reason),
                    None => ThumbError::Http {
                        url: hop.to_string(),
                        source,
                    },
                }
            })?;
            *connecting = None;
            let status = response.status();
            if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                let next = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|location| hop.join(location).ok());
                match next {
                    Some(next) => {
                        tracing::debug!(from = %hop, to = %next, "介绍配图跳转，逐跳核对");
                        hop = next;
                        continue;
                    }
                    None => {
                        return Err(ThumbError::Status {
                            url: hop.into(),
                            status: status.as_u16(),
                        });
                    }
                }
            }
            if !status.is_success() {
                return Err(ThumbError::Status {
                    url: hop.into(),
                    status: status.as_u16(),
                });
            }
            return petalfall_base::http::read_body_capped(response, THUMB_MAX_BYTES as u64)
                .await
                .map_err(|err| match err {
                    petalfall_base::http::BodyReadError::TooLarge { size, .. } => {
                        ThumbError::TooLarge {
                            url: hop.to_string(),
                            size,
                            limit: THUMB_MAX_BYTES,
                        }
                    }
                    petalfall_base::http::BodyReadError::Transport(source) => ThumbError::Http {
                        url: hop.to_string(),
                        source,
                    },
                });
        }
        Err(ThumbError::TooManyRedirects {
            url: hop.into(),
            limit: MAX_REDIRECTS,
        })
    }
}

fn refused(hop: &Url, reason: HostRefusal) -> ThumbError {
    ThumbError::Refused {
        url: hop.to_string(),
        reason,
    }
}

/// 生产只有 [`Guard::STRICT`] 一种。
#[derive(Debug, Clone, Copy)]
struct Guard {
    allow_http: bool,
    allow_lan: bool,
}

impl Guard {
    const STRICT: Guard = Guard {
        allow_http: false,
        allow_lan: false,
    };
}

/// 一跳能不能发：https（测试放开 http），不带账户信息，主机不是写成字面量的局域网或本机地址。
/// 写成域名的要解析之后才知道，那一步在发请求时做。
fn admit(url: &Url, guard: Guard) -> Result<(), HostRefusal> {
    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" => guard.allow_http,
        _ => false,
    };
    if !scheme_ok {
        return Err(HostRefusal::Scheme {
            url: url.to_string(),
        });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HostRefusal::Credentials {
            url: url.to_string(),
        });
    }
    // http(s) 的网址解析得出就一定有主机名
    let host = url.host_str().unwrap_or_default();
    let bare = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    if !guard.allow_lan
        && let Ok(ip) = bare.parse::<IpAddr>()
        && is_lan_ip(ip)
    {
        return Err(HostRefusal::LanAddress {
            host: ip.to_string(),
        });
    }
    Ok(())
}

/// 刚连不上的主机。一篇介绍里同一个图床的图常有十几张，被墙的图床每张都要等满时限才失败，排着队一张张等下去，
/// 后面的配图就一直停在骨架上。一张因为连不上、等不到响应失败之后，[`OUTAGE_HOLD`] 之内这个主机的图直接按失败处理。
#[derive(Default)]
struct HostOutages(Mutex<HashMap<String, Instant>>);

impl HostOutages {
    fn note(&self, host: &str, now: Instant) {
        if host.is_empty() {
            return;
        }
        tracing::info!(host, "介绍配图的主机连不上，暂停为它下载");
        self.lock().insert(host.to_owned(), now);
    }

    fn down(&self, host: &str, now: Instant) -> bool {
        let mut hosts = self.lock();
        match hosts.get(host) {
            Some(since) if now.saturating_duration_since(*since) < OUTAGE_HOLD => true,
            Some(_) => {
                hosts.remove(host);
                false
            }
            None => false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        // 锁里只有取值与赋值，中毒了里面的记录也是完整的。
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn strict(url: &str) -> Result<(), HostRefusal> {
        admit(&Url::parse(url).unwrap(), Guard::STRICT)
    }

    #[test]
    fn only_https_without_credentials_to_public_hosts_is_admitted() {
        assert!(strict("https://i.imgur.com/YTuxxOL.png").is_ok());
        assert!(strict("https://raw.githubusercontent.com/a/b/main/c.png").is_ok());
        assert!(strict("https://93.184.216.34/a.png").is_ok());
        assert!(
            matches!(
                strict("http://i.imgur.com/a.png"),
                Err(HostRefusal::Scheme { .. })
            ),
            "名单外的主机不认 http"
        );
        assert!(matches!(
            strict("ftp://i.imgur.com/a.png"),
            Err(HostRefusal::Scheme { .. })
        ));
        assert!(matches!(
            strict("https://user:pass@i.imgur.com/a.png"),
            Err(HostRefusal::Credentials { .. })
        ));
        assert!(matches!(
            strict("https://token@i.imgur.com/a.png"),
            Err(HostRefusal::Credentials { .. })
        ));
        for lan in [
            "https://127.0.0.1/a.png",
            "https://192.168.1.10:8443/a.png",
            "https://10.0.0.1/a.png",
            "https://169.254.169.254/latest/meta-data",
            "https://[::1]/a.png",
            "https://[fd12:3456::1]/a.png",
        ] {
            assert!(
                matches!(strict(lan), Err(HostRefusal::LanAddress { .. })),
                "{lan} 应按局域网地址拒掉"
            );
        }
    }

    async fn serve(server: &MockServer, route: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(route.to_owned()))
            .respond_with(response)
            .mount(server)
            .await;
    }

    fn local() -> BodyImageNet {
        BodyImageNet::local(petalfall_base::http::build_guarded_client(true).unwrap())
    }

    fn url(server: &MockServer, route: &str) -> Url {
        Url::parse(&format!("{}{route}", server.uri())).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn redirects_are_followed_hop_by_hop_without_referer() {
        let server = MockServer::start().await;
        serve(
            &server,
            "/short",
            ResponseTemplate::new(302).insert_header("location", "/files/a.png"),
        )
        .await;
        serve(
            &server,
            "/files/a.png",
            ResponseTemplate::new(200).set_body_bytes(b"PNGDATA".to_vec()),
        )
        .await;

        let bytes = local().fetch(url(&server, "/short")).await.unwrap();
        assert_eq!(bytes, b"PNGDATA");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(
            requests.iter().map(|r| r.url.path()).collect::<Vec<_>>(),
            ["/short", "/files/a.png"]
        );
        for request in &requests {
            for header in ["referer", "cookie", "authorization"] {
                assert!(
                    !request.headers.contains_key(header),
                    "{} 带了 {header}",
                    request.url.path()
                );
            }
        }
    }

    /// 每一跳都照第一跳的规矩核对：跳去带账户信息的地址，那一跳不发。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_hop_is_checked_before_it_is_sent() {
        let server = MockServer::start().await;
        let target = url(&server, "/secret.png");
        let mut with_credentials = target.clone();
        with_credentials.set_username("user").unwrap();
        with_credentials.set_password(Some("pass")).unwrap();
        serve(
            &server,
            "/hop",
            ResponseTemplate::new(301).insert_header("location", with_credentials.as_str()),
        )
        .await;
        serve(&server, "/secret.png", ResponseTemplate::new(200)).await;

        let err = local().fetch(url(&server, "/hop")).await.unwrap_err();
        assert!(
            matches!(
                &err,
                ThumbError::Refused {
                    reason: HostRefusal::Credentials { .. },
                    ..
                }
            ),
            "{err:?}"
        );
        let paths: Vec<_> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.url.path().to_owned())
            .collect();
        assert_eq!(paths, ["/hop"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn endless_redirects_stop_at_the_limit() {
        let server = MockServer::start().await;
        serve(
            &server,
            "/loop",
            ResponseTemplate::new(307).insert_header("location", "/loop"),
        )
        .await;
        let err = local().fetch(url(&server, "/loop")).await.unwrap_err();
        assert!(
            matches!(
                err,
                ThumbError::TooManyRedirects {
                    limit: MAX_REDIRECTS,
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            MAX_REDIRECTS + 1
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn body_over_the_thumb_limit_is_refused() {
        let server = MockServer::start().await;
        serve(
            &server,
            "/huge.png",
            ResponseTemplate::new(200).set_body_bytes(vec![7_u8; THUMB_MAX_BYTES + 1]),
        )
        .await;
        let err = local().fetch(url(&server, "/huge.png")).await.unwrap_err();
        assert!(
            matches!(err, ThumbError::TooLarge { size, limit: THUMB_MAX_BYTES, .. } if size == THUMB_MAX_BYTES as u64 + 1),
            "{err:?}"
        );
    }

    /// 连不上的主机记下来，之后同一主机的图不再发请求、当场失败；返回了 404 的不算连不上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreachable_hosts_fail_fast_for_a_while() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = Url::parse(&format!("http://{}/a.png", listener.local_addr().unwrap())).unwrap();
        drop(listener);
        let net = local();
        let first = net.fetch(dead.clone()).await.unwrap_err();
        assert!(matches!(first, ThumbError::Http { .. }), "{first:?}");
        let again = net.fetch(dead.join("/b.png").unwrap()).await.unwrap_err();
        assert!(
            matches!(&again, ThumbError::HostUnreachable { host, .. } if host == "127.0.0.1"),
            "{again:?}"
        );

        let server = MockServer::start().await;
        serve(&server, "/missing.png", ResponseTemplate::new(404)).await;
        let net = local();
        for _ in 0..2 {
            let err = net.fetch(url(&server, "/missing.png")).await.unwrap_err();
            assert!(
                matches!(err, ThumbError::Status { status: 404, .. }),
                "{err:?}"
            );
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    /// 回了响应、正文读到一半停住（几 MB 的动图碰上慢线路）：这张图失败，主机不记成连不上，同一主机别的图照常下。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slow_body_does_not_hold_the_host() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled = Url::parse(&format!(
            "http://{}/big.gif",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nGIF89a")
                .await
                .unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        // 读正文的静默上限调短，代替等满整次下载的时限：两条路都是收到响应之后才超时
        let config = petalfall_base::http::HttpConfig {
            read_timeout: Duration::from_millis(300),
            ..Default::default()
        };
        let net = BodyImageNet::local(
            petalfall_base::http::build_guarded_client_with(&config, true).unwrap(),
        );
        let err = net.fetch(stalled).await.unwrap_err();
        assert!(
            matches!(&err, ThumbError::Http { source, .. } if source.is_timeout()),
            "{err:?}"
        );

        let server = MockServer::start().await;
        serve(
            &server,
            "/small.png",
            ResponseTemplate::new(200).set_body_bytes(b"PNGDATA".to_vec()),
        )
        .await;
        assert_eq!(
            net.fetch(url(&server, "/small.png")).await.unwrap(),
            b"PNGDATA"
        );
    }

    #[test]
    fn outages_expire_after_the_hold() {
        let outages = HostOutages::default();
        let now = Instant::now();
        outages.note("i.imgur.com", now);
        assert!(outages.down("i.imgur.com", now + OUTAGE_HOLD - Duration::from_secs(1)));
        assert!(!outages.down("i.postimg.cc", now));
        assert!(!outages.down("i.imgur.com", now + OUTAGE_HOLD));
        assert!(!outages.down("i.imgur.com", now), "过期的记录已经删掉");
    }
}
