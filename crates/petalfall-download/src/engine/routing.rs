//! 请求路由、连接名额、逐跳校验与下载终点探测。

use super::*;

impl Downloader {
    /// 这个任务的下一个请求怎么发：普通任务走共享客户端，带凭据走不自动跳转的客户端，
    /// 带主机策略走受守卫的不自动跳转客户端。拿着的是那一整组，每个请求发时才按名额的号选，见
    /// [`Downloader::with_lanes`]。
    pub(super) fn route_for(&self, job: Job<'_>) -> Result<Route> {
        let task = job.task;
        let via = match (&task.credential, &task.host_policy) {
            (Some(_), Some(_)) => {
                return Err(Error::PolicyConflict {
                    url: task.url.clone(),
                });
            }
            (None, None) => Via::Auto {
                clients: self.clients.clone(),
                manual: self.manual_clients.clone(),
            },
            (Some(credential), None) => Via::Credentialed {
                clients: self.manual_lanes()?.clone(),
                credential: credential.clone(),
            },
            (None, Some(policy)) => Via::Guarded {
                clients: self.guarded_lanes(policy.allow_lan())?.clone(),
                policy: Arc::clone(policy),
                check_local_dns: (!policy.allow_lan()
                    && !matches!(self.guarded_http.proxy, ProxySetting::Direct))
                .then(|| self.guarded_http.dns_fallback.clone()),
            },
        };
        let fresh = self.fresh.as_ref().map(|fresh| match &via {
            Via::Auto { .. } => fresh.shared.clone(),
            Via::Credentialed { .. } => fresh.manual.clone(),
            Via::Guarded { policy, .. } => {
                let http = self.guarded_http.clone();
                let allow_lan = policy.allow_lan();
                Arc::new(move || petalfall_base::http::build_guarded_client_with(&http, allow_lan))
                    as ClientFactory
            }
        });
        Ok(Route {
            via,
            pause: self.pause.clone(),
            gate: self.gate.clone(),
            queued: job.file.seat_queue(),
            handed: Arc::default(),
            swap: (self.config.watchdog.enabled && job.watchdog.is_none())
                .then_some(self.config.watchdog),
            fresh,
        })
    }

    /// 只核对这个任务发得出请求，不占轮转的次序：开头核对也占一次的话，每个文件真正的请求总落在同一半客户端上。
    pub(super) fn check_routable(&self, task: &DownloadTask) -> Result<()> {
        if task.credential.is_some() && task.host_policy.is_some() {
            return Err(Error::PolicyConflict {
                url: task.url.clone(),
            });
        }
        if task.credential.is_some() {
            self.manual_lanes()?;
        }
        Ok(())
    }

    pub(super) fn manual_lanes(&self) -> Result<&ClientLanes> {
        self.manual_clients.as_ref().ok_or(Error::Internal {
            what: "带下载凭据的任务需要不自动跳转的客户端",
        })
    }

    pub(super) fn guarded_lanes(&self, allow_lan: bool) -> Result<&ClientLanes> {
        let slot = if allow_lan {
            &self.guarded_lan
        } else {
            &self.guarded_public
        };
        if let Some(clients) = slot.get() {
            return Ok(clients);
        }
        let built = petalfall_base::http::build_guarded_client_with(&self.guarded_http, allow_lan)?;
        Ok(slot.get_or_init(|| [built].into()))
    }
}

/// 逐跳跟随时引擎最多跟随的跳数，与 reqwest 默认跳转策略的上限相同。
pub(super) const MAX_REDIRECTS: usize = 10;

/// 一个任务的请求怎么发，以及发之前要看的暂停开关与要占名额的下载闸。克隆只是增加引用计数，分片任务各持一份。
#[derive(Clone)]
pub(super) struct Route {
    pub(super) via: Via,
    /// 任务的暂停开关，见 [`Downloader::with_pause`]。
    pub(super) pause: Option<Arc<PauseSwitch>>,
    /// 每个请求发之前在这里占一个连接名额，见 [`DownloadGate::seat`]。
    pub(super) gate: Arc<DownloadGate>,
    /// 这个文件排队等名额的计数（[`FileProgress::seat_queue`]），看门狗凭它不把排队的那几拍算到终点头上。
    pub(super) queued: Arc<AtomicUsize>,
    /// 派分片时从闸上拿到的富余名额（[`DownloadGate::spare`]），留给这一路的第一个请求直接用。
    pub(super) handed: Arc<Mutex<Option<Seat>>>,
    /// 单条响应流慢得离谱时换连接用的门槛；文件级看门狗武装着（由它换终点）或总开关关着时为 `None`。
    pub(super) swap: Option<WatchdogConfig>,
    /// 换连接时现建与这一组同类的客户端，见 [`Downloader::with_fresh_clients`]；没装为 `None`。
    pub(super) fresh: Option<ClientFactory>,
}

/// 换慢连接时现建的客户端，只给一条响应流用，流读完就随它丢掉。
pub(super) struct FreshClient {
    pub(super) client: reqwest::Client,
    pub(super) lane: Lane,
}

/// 占着连接名额的响应：名额跟着它走，响应体读完放下或中途放下时一起让出。
pub(super) struct Reply {
    pub(super) resp: reqwest::Response,
    /// 发出这个请求的客户端，看门狗凭它认出 HTTP/2 下共用的连接。
    pub(super) lane: Lane,
    pub(super) _seat: Seat,
}

impl std::ops::Deref for Reply {
    type Target = reqwest::Response;

    fn deref(&self) -> &reqwest::Response {
        &self.resp
    }
}

impl std::ops::DerefMut for Reply {
    fn deref_mut(&mut self) -> &mut reqwest::Response {
        &mut self.resp
    }
}

/// 请求经哪一组客户端、按什么规矩跟随跳转。每个请求在组内用哪一个按名额的号选，见 [`Downloader::with_lanes`]。
#[derive(Clone)]
pub(super) enum Via {
    /// 共享客户端，跳转由 reqwest 自动跟随。`manual` 是 Downloader 不自动跳转的那组（没装为 `None`），
    /// 解终点时要看某一跳自己回什么，见 [`probe_final_url`]。
    Auto {
        clients: ClientLanes,
        manual: Option<ClientLanes>,
    },
    /// 不自动跳转的客户端加凭据：跳转由引擎逐跳跟随，见 [`follow_redirects`]。
    Credentialed {
        clients: ClientLanes,
        credential: DownloadCredential,
    },
    /// 不自动跳转的受守卫客户端加主机策略：每一跳按 [`HostPolicy`] 与局域网规则核对，见 [`follow_guarded_redirects`]。
    Guarded {
        clients: ClientLanes,
        policy: Arc<HostPolicy>,
        /// 代理可能生效且不放行局域网时，发请求前先做一次尽力而为的本地解析判定，用这份公共 DNS 兜底的记录。
        check_local_dns: Option<DnsFallback>,
    },
}

impl Route {
    /// 发一次 GET，返回跳转链末端的响应；状态码交给调用方判定。`range` 每一跳都带同一个值。
    ///
    /// 发之前先在下载闸上占一个连接名额，名额跟着返回的响应走；按名额的号在组内选客户端，跳转链上的几跳一个接一个
    /// 发，共用这一个名额与这一个客户端。派分片时交来了富余名额（[`Route::hand`]）的，第一个请求直接用它，不再占。
    ///
    /// 任务暂停期间不发，等到继续；发出去还没回响应头就暂停了的那一次作废，继续后重发。暂停因此不会变成这次请求的失败。
    /// 等名额时暂停了同样不等了：暂停的任务不占名额，也不排在别的任务前面。
    pub(super) async fn get(
        &self,
        url: &str,
        range: Option<&str>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Reply> {
        self.send(url, range, true, None, cancel).await
    }

    /// 同 [`Route::get`]，`fresh` 有值时用这个现建的客户端发，不按名额的号选组内客户端；名额照占。
    pub(super) async fn get_with(
        &self,
        fresh: Option<&FreshClient>,
        url: &str,
        range: Option<&str>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Reply> {
        self.send(url, range, true, fresh, cancel).await
    }

    /// 不带 Range、不跟随跳转地发一次 GET，回的 3xx 原样交回。只用于解终点，见 [`probe_final_url`]。
    /// 自动跳转的任务没装不跳转的那组客户端时为 `None`。
    pub(super) async fn get_unfollowed(
        &self,
        url: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<Option<Reply>> {
        if self.via.clients(false).is_none() {
            return Ok(None);
        }
        self.send(url, None, false, None, cancel).await.map(Some)
    }

    /// [`Route::get`] 与 [`Route::get_unfollowed`] 共用的发法，`follow` 为假时只发一跳。`fresh` 有值时用它发，
    /// 只在跟随跳转时用：它与组内跟随跳转的那组同类。
    pub(super) async fn send(
        &self,
        url: &str,
        range: Option<&str>,
        follow: bool,
        fresh: Option<&FreshClient>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Reply> {
        let send = || async {
            let clients = self.via.clients(follow).ok_or(Error::Internal {
                what: "只发一跳的请求需要不自动跳转的客户端",
            })?;
            let handed = self.take_handed();
            let seat = match handed {
                Some(seat) => seat,
                None => until_cancelled(cancel, self.gate.seat(&self.queued)).await?,
            };
            let (client, lane) = match fresh {
                Some(fresh) => (&fresh.client, fresh.lane),
                None => {
                    let index = seat.number() % clients.len();
                    (&clients[index], self.via.lane(index, follow))
                }
            };
            let resp = self.via.get(client, url, range, follow, cancel).await?;
            Ok(Reply {
                resp,
                lane,
                _seat: seat,
            })
        };
        let Some(pause) = &self.pause else {
            return send().await;
        };
        loop {
            let mut resumed = std::pin::pin!(pause.resumed());
            let running = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(resumed.as_mut().poll(cx).is_ready())
            })
            .await;
            if running {
                until_cancelled(cancel, std::future::ready(())).await?;
            } else {
                // 暂停的任务不占名额：交来的富余名额这就放下，继续后照常排队。
                drop(self.take_handed());
                until_cancelled(cancel, resumed).await?;
            }
            tokio::select! {
                biased;
                () = pause.paused() => {}
                reply = send() => return reply,
            }
        }
    }

    /// 把富余名额交给这一路的下一个请求。
    pub(super) fn hand(&self, seat: Seat) {
        *self.handed.lock().unwrap_or_else(PoisonError::into_inner) = Some(seat);
    }

    pub(super) fn take_handed(&self) -> Option<Seat> {
        self.handed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// 等一个富余名额，见 [`DownloadGate::spare`]。暂停期间不排：暂停的任务不占名额，也不排在别的任务前面。
    pub(super) async fn spare(
        &self,
        cap: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<Seat> {
        let Some(pause) = &self.pause else {
            return until_cancelled(cancel, self.gate.spare(cap)).await;
        };
        loop {
            until_cancelled(cancel, pause.resumed()).await?;
            tokio::select! {
                biased;
                () = pause.paused() => {}
                seat = until_cancelled(cancel, self.gate.spare(cap)) => return seat,
            }
        }
    }

    /// 为换连接现建一个客户端。没装工厂为 `None`；建不出来也为 `None`，记一行警告：换连接照样要换，这一次改按
    /// 名额的号用组内的客户端，不因此让下载失败。
    pub(super) fn fresh_client(&self) -> Option<FreshClient> {
        let build = self.fresh.as_ref()?;
        match build() {
            Ok(client) => Some(FreshClient {
                client,
                lane: Lane::fresh(),
            }),
            Err(err) => {
                tracing::warn!(
                    target: super::ENGINE_TARGET,
                    error = %error_with_causes(&err),
                    "换连接时新建下载客户端失败，这一次改用组内的客户端"
                );
                None
            }
        }
    }
}

impl Via {
    /// 这一组客户端，至少一个。`follow` 为假时是只发一跳用的那组：自动跳转的任务借 Downloader 不跳转的那组，
    /// 没装为 `None`；另两种本来就逐跳发，还是自己那组。
    pub(super) fn clients(&self, follow: bool) -> Option<&ClientLanes> {
        match self {
            Via::Auto { clients, .. } if follow => Some(clients),
            Via::Auto { manual, .. } => manual.as_ref(),
            Via::Credentialed { clients, .. } | Via::Guarded { clients, .. } => Some(clients),
        }
    }

    /// 组内第 `index` 个客户端是哪一个：每个客户端各有连接池，看门狗靠它认出 HTTP/2 下共用的连接。
    pub(super) fn lane(&self, index: usize, follow: bool) -> Lane {
        let group = match self {
            Via::Auto { .. } if follow => LaneGroup::Shared,
            // 自动跳转的任务只发一跳时借的就是带凭据任务用的那组客户端。
            Via::Auto { .. } | Via::Credentialed { .. } => LaneGroup::Credentialed,
            Via::Guarded { policy, .. } if policy.allow_lan() => LaneGroup::GuardedLan,
            Via::Guarded { .. } => LaneGroup::GuardedPublic,
        };
        Lane { group, index }
    }

    /// 用 `client`（取自 [`Via::clients`] 的同一组）发一次 GET，不看暂停。`follow` 为假时只发一跳：
    /// 凭据作用域与主机策略照样按这一跳核对。
    pub(super) async fn get(
        &self,
        client: &reqwest::Client,
        url: &str,
        range: Option<&str>,
        follow: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<reqwest::Response> {
        match self {
            Via::Auto { .. } => {
                let mut request = client.get(url);
                if let Some(range) = range {
                    request = request.header(reqwest::header::RANGE, range);
                }
                until_cancelled(cancel, request.send())
                    .await?
                    .map_err(|source| Error::Request {
                        url: url.to_owned(),
                        source,
                        remote: None,
                    })
            }
            Via::Credentialed { credential, .. } => {
                follow_redirects(client, credential, url, range, follow, cancel).await
            }
            Via::Guarded {
                policy,
                check_local_dns,
                ..
            } => {
                follow_guarded_redirects(
                    client,
                    policy,
                    check_local_dns.as_ref(),
                    url,
                    range,
                    follow,
                    cancel,
                )
                .await
            }
        }
    }
}

/// 逐跳校验并跟随跳转：每一跳在发出前必须通过 [`HostPolicy::admits`]；不放行局域网且可能走代理时，
/// 另做一次尽力而为的本地 DNS 预检（[`petalfall_base::http::check_host_not_lan`]）；直连时由受守卫客户端内的
/// DNS 解析器在建连前再次把关，防 DNS 重绑定。最多跟 [`MAX_REDIRECTS`] 跳；`follow` 为假时只发第一跳，
/// 回的跳转原样交回。
pub(super) async fn follow_guarded_redirects(
    client: &reqwest::Client,
    policy: &HostPolicy,
    check_local_dns: Option<&DnsFallback>,
    url: &str,
    range: Option<&str>,
    follow: bool,
    cancel: Option<&CancellationToken>,
) -> Result<reqwest::Response> {
    let mut hop = reqwest::Url::parse(url).map_err(|source| {
        Error::Base(petalfall_base::Error::UrlParse {
            url: url.to_owned(),
            source,
        })
    })?;
    let mut followed = 0usize;
    loop {
        if let Err(reason) = policy.admits(&hop) {
            return Err(Error::HostRefused {
                url: hop.as_str().to_owned(),
                reason,
            });
        }
        if let Some(dns_fallback) = check_local_dns {
            until_cancelled(
                cancel,
                petalfall_base::http::check_host_not_lan(&hop, dns_fallback),
            )
            .await?
            .map_err(|reason| Error::HostRefused {
                url: hop.as_str().to_owned(),
                reason,
            })?;
        }
        let mut request = client.get(hop.clone());
        if let Some(range) = range {
            request = request.header(reqwest::header::RANGE, range);
        }
        let resp = until_cancelled(cancel, request.send())
            .await?
            .map_err(|source| map_guarded_request_error(hop.as_str(), source))?;
        let status = resp.status();
        if follow && is_followed_redirect(status) {
            if followed == MAX_REDIRECTS {
                tracing::warn!(target: super::ENGINE_TARGET, %url, last_hop = %hop, "受守卫下载跳转超过上限");
                return Err(Error::TooManyRedirects {
                    url: url.to_owned(),
                });
            }
            let next = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| hop.join(location).ok());
            let Some(next) = next else {
                return Err(Error::Status {
                    url: hop.as_str().to_owned(),
                    status: status.as_u16(),
                });
            };
            tracing::debug!(
                target: super::ENGINE_TARGET,
                from = %hop,
                to = %next,
                "逐跳校验并跟随受守卫下载跳转"
            );
            hop = next;
            followed += 1;
            continue;
        }
        return Ok(resp);
    }
}

/// 受守卫客户端因 DNS 解析出局域网地址而拒连时，把 source 链里的 [`HostRefusal`] 还原成 [`Error::HostRefused`]。
pub(super) fn map_guarded_request_error(url: &str, source: reqwest::Error) -> Error {
    if let Some(reason) = petalfall_base::http::host_refusal(&source) {
        return Error::HostRefused {
            url: url.to_owned(),
            reason,
        };
    }
    Error::Request {
        url: url.to_owned(),
        source,
        remote: None,
    }
}

/// 逐跳跟随跳转：每一跳各自按 `credential` 的作用域决定带不带头，最多跟 [`MAX_REDIRECTS`] 跳。
///
/// 为什么不让客户端自己跟：reqwest 跨主机跳转时只摘掉 Authorization、Cookie 等标准敏感头，
/// 自定义的 `x-api-key` 会被原样带到下一跳。CurseForge 的 edge.forgecdn.net 302 到
/// mediafilez.forgecdn.net，两者都在作用域内；但跳转一旦指向作用域外的主机，密钥就不能跟过去。
///
/// 带了凭据的那一跳回 401，报 [`Error::CredentialRejected`]；没带凭据的那一跳回 401 照常交回调用方，
/// 按普通状态码处理。`follow` 为假时只发第一跳，回的跳转原样交回。
pub(super) async fn follow_redirects(
    client: &reqwest::Client,
    credential: &DownloadCredential,
    url: &str,
    range: Option<&str>,
    follow: bool,
    cancel: Option<&CancellationToken>,
) -> Result<reqwest::Response> {
    let mut hop = reqwest::Url::parse(url).map_err(|source| {
        Error::Base(petalfall_base::Error::UrlParse {
            url: url.to_owned(),
            source,
        })
    })?;
    let mut followed = 0usize;
    loop {
        let carries = credential.applies_to(&hop);
        let mut request = client.get(hop.clone());
        if carries {
            request = request.header(
                credential.header_name().clone(),
                credential.header_value().clone(),
            );
        }
        if let Some(range) = range {
            request = request.header(reqwest::header::RANGE, range);
        }
        let resp = until_cancelled(cancel, request.send())
            .await?
            .map_err(|source| Error::Request {
                url: hop.as_str().to_owned(),
                source,
                remote: None,
            })?;
        let status = resp.status();
        if follow && is_followed_redirect(status) {
            if followed == MAX_REDIRECTS {
                tracing::warn!(target: super::ENGINE_TARGET, %url, last_hop = %hop, "下载跳转超过上限");
                return Err(Error::TooManyRedirects {
                    url: url.to_owned(),
                });
            }
            let next = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| hop.join(location).ok());
            let Some(next) = next else {
                return Err(Error::Status {
                    url: hop.as_str().to_owned(),
                    status: status.as_u16(),
                });
            };
            tracing::debug!(
                target: super::ENGINE_TARGET,
                from = %hop,
                to = %next,
                credential_sent = credential.applies_to(&next),
                "逐跳跟随下载跳转"
            );
            hop = next;
            followed += 1;
            continue;
        }
        if carries && status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(Error::CredentialRejected {
                realm: credential.realm(),
                url: hop.as_str().to_owned(),
                status: status.as_u16(),
            });
        }
        return Ok(resp);
    }
}

/// 引擎之外的少量带凭据读取（如整合包摘要按范围读包尾）用的单次 GET：与下载任务同一套逐跳规则，
/// 每一跳按作用域决定带不带密钥，`range` 每一跳都带同一个值，带了密钥的那一跳回 401 报
/// [`Error::CredentialRejected`]。`client` 必须是不自动跳转的客户端
/// （`petalfall_base::http::build_manual_redirect_client`），否则 reqwest 会把密钥原样带到跳转的下一跳。
/// 返回跳转链末端的响应，状态码交给调用方判定。
pub async fn credentialed_get(
    client: &reqwest::Client,
    credential: &DownloadCredential,
    url: &str,
    range: Option<&str>,
) -> Result<reqwest::Response> {
    follow_redirects(client, credential, url, range, true, None).await
}

/// 引擎替客户端跟随的跳转状态码。300（多选）与 304（未修改）不是跳转到别处的指令，原样交回。
pub(super) fn is_followed_redirect(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// [`probe_final_url`] 解出的终点。
#[derive(Debug, Clone)]
pub(super) struct Probed {
    /// 跳转链末端的地址，分片与整文件请求都直接打在这里。
    pub(super) url: String,
    /// 终点对 `bytes=0-0` 回了 206：认分段，可以分片。
    pub(super) ranged: bool,
}

/// 解最终下载地址：发 `Range: bytes=0-0` 照常跟随跳转，206 时终点即响应的最终 URL 且认分段；200 说明终点
/// 不理会 Range，地址可用、只能整文件取。
///
/// 为什么必须先解终点：CurseForge 的 `edge.forgecdn.net` 把请求 302 到真正存放文件的
/// `mediafilez.forgecdn.net`，但对带 Range 的请求直接回 404、不跳转；跟着跳转走的 Range 请求同样拿 404，
/// 而直接对终点发 Range 却是正常的 206。因此先把跳转解干净、让所有分片都打在终点上。
///
/// 为什么不能用不带 Range 的完整 GET 来解：服务器回响应头时已经往连接里塞了最多一个流窗口的文件内容，
/// 丢掉响应这些全是废数据；HTTP/2 下紧接着复用这条连接的分片还要排在它后面，慢线路上等响应头就会超时。
/// `bytes=0-0` 的正文只有一个字节。不用 HEAD 是因为部分 CDN 对 HEAD 直接回 403/405，会把好源误判成坏源。
///
/// 带 Range 回 4xx（401、416 除外）时可能就是上面那种只拒绝带 Range 请求的跳转入口：对这一轮的起点发一次
/// 不带 Range、不跟随跳转的 GET，回 3xx 取 Location 从头再解（这类回应没有正文），回 2xx 说明它只是不认带
/// Range 的请求，地址可用、不认分段。自动跳转的任务没装不跳转的客户端时，退回不带 Range 的完整 GET。
pub(super) async fn probe_final_url(
    route: &Route,
    url: &str,
    cancel: Option<&CancellationToken>,
) -> Result<Probed> {
    let mut current = url.to_owned();
    let mut followed = 0usize;
    loop {
        let resp = route.get(&current, Some("bytes=0-0"), cancel).await?;
        let status = resp.status();
        let landed = resp.url().as_str().to_owned();
        drop(resp);
        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            return Ok(Probed {
                url: landed,
                ranged: true,
            });
        }
        if status.is_success() {
            return Ok(Probed {
                url: landed,
                ranged: false,
            });
        }
        if !status.is_client_error()
            || status == reqwest::StatusCode::UNAUTHORIZED
            || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
        {
            // 报最终地址而非原地址：跳转链末端才是真正拒绝请求的那一台。
            return Err(Error::Status {
                url: landed,
                status: status.as_u16(),
            });
        }
        tracing::debug!(
            target: super::ENGINE_TARGET,
            url = %current,
            %landed,
            http_status = status.as_u16(),
            "带 Range 的解终点请求被拒，改发不跟随跳转的请求看这一跳"
        );
        let next = match route.get_unfollowed(&current, cancel).await? {
            Some(resp) => {
                let status = resp.status();
                if status.is_success() {
                    return Ok(Probed {
                        url: current,
                        ranged: false,
                    });
                }
                let location = is_followed_redirect(status)
                    .then(|| resp.headers().get(reqwest::header::LOCATION))
                    .flatten()
                    .and_then(|value| value.to_str().ok())
                    .and_then(|location| resp.url().join(location).ok());
                let Some(next) = location else {
                    return Err(Error::Status {
                        url: current,
                        status: status.as_u16(),
                    });
                };
                next.as_str().to_owned()
            }
            None => {
                // 只有跟随跳转的客户端：完整 GET 拿到终点，这一下的废数据只在这条路上付。
                let resp = route.get(&current, None, cancel).await?;
                let status = resp.status();
                let landed = resp.url().as_str().to_owned();
                drop(resp);
                if !status.is_success() {
                    return Err(Error::Status {
                        url: landed,
                        status: status.as_u16(),
                    });
                }
                if landed == current {
                    return Ok(Probed {
                        url: landed,
                        ranged: false,
                    });
                }
                landed
            }
        };
        if followed == MAX_REDIRECTS {
            tracing::warn!(target: super::ENGINE_TARGET, %url, last_hop = %current, "解下载终点跳转超过上限");
            return Err(Error::TooManyRedirects {
                url: url.to_owned(),
            });
        }
        followed += 1;
        current = next;
    }
}
