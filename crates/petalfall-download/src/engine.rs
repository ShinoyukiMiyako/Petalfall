//! 单文件下载引擎：探测、分块/单流下载、断点续传、合并、校验、退避重试与换源。
//!
//! [`Downloader::download`] 的一次调用完整覆盖：
//! 1. 若目标已存在且大小、sha1 校验通过则直接跳过（可重入、幂等安装）；大小不符时不再算哈希。
//! 2. 把官方 URL 经 [`SourcePlan`] 展开为候选源列表，已被 [`SourceHealth`] 判定不通的主机沉底，
//!    逐源尝试。
//! 3. 每个源用 [`retry_async`] 做指数退避重试；耗尽后切换下一个源（即「n 次后切换镜像」），
//!    成败记回健康表，后面的文件不再为同一个坏源重复付出整轮重试。
//! 4. 已知大小且达阈值的大文件走 Range 分块并发下载：先用 [`probe_final_url`] 把跳转解到终点，
//!    再对终点地址发 Range，分片落 `.petalfall-partN`；网络中断保留已完成分片供下次断点续传，
//!    损坏（哈希不符）则清分片重下；没有 sha1 的任务换源前先清掉本源残留分片。
//! 5. 分片路径在某个源上彻底失败后自动回退为整文件单请求，宁可失去并行加速也要把文件装上。
//! 6. 合并到同目录临时文件，校验大小与 sha1，最后原子 rename 覆盖目标。sha1 在写盘的同时算好，
//!    不把刚写完的文件再读一遍；落盘是否 fsync 见 [`Landing`]。
//!    声明了大小的任务在读响应体时就截断：整文件按声明的大小、分片按区间长度，一超出即中止，
//!    不往盘上多写，报 [`Error::SizeMismatch`]。对所有声明了大小的任务生效、不按主机区分：超长的
//!    响应体本来就过不了合并后的大小校验，截断只把这个必然的失败提前，成功路径不变（见 [`stream_to_file`]）。
//! 7. 大文件的网络传输段由吞吐看门狗盯着（见 [`crate::watchdog`]）：终点慢到窗口平均低于阈值、
//!    且不是带宽被大家分走，就向原地址重新取一个终点，已完整的分片保留、只续传没下完的；取不到
//!    新终点或这个源的换终点额度用完即换源；已是最后一个源时关掉看门狗在当前终点上续传，后面的源
//!    都失败时回到先前判慢的源关掉看门狗下完，慢也装上。合并、校验、落位不计时。
//!
//! 同一个目标路径的下载在进程内串行（[`lock_dest`]）：两次安装同时落同一个共享文件时，后到的一方
//! 等前一方落位后再做第 1 步，通常直接跳过。
//!
//! 取消是协作式的：令牌只在文件开始前、网络等待点（发请求、读响应体）与退避等待里被观察，
//! 观察到就让当前尝试正常返回 [`Error::Cancelled`]，再由 [`Downloader::run`] 统一清掉该文件的
//! 临时文件与分片。不在落盘中途丢弃 future，否则进行中的阻塞文件操作会在清理之后才落地。
//!
//! 暂停（[`Downloader::with_pause`]）对上面各层不可见：发请求时等到继续，发出去还没回响应头的作废重发
//! （[`Route::get`]）；读响应体时一暂停就断开连接，已写下的字节留在原文件里，继续后从断点发 Range 接着写
//! （[`stream_to_file`]）。所以暂停不会变成错误，不占重试次数、不换源、不记健康账。
//!
//! 每个请求（探测跳转、整文件、每个分片、暂停后的续传）发之前都在下载闸上占一个连接名额，名额跟着响应走，
//! 响应体读完或放下时让出（[`Route::get`]、[`Reply`]）；限速时同时占着的名额有上限，见 [`crate::gate`]。
//! 同一个文件的几路一路一路地占，不会一路占着名额再等另一个，各文件、各任务之间也就不会互相卡死。
//!
//! 带凭据的任务（[`DownloadTask::credential`]）换用不自动跳转的客户端，跳转由引擎逐跳跟随，
//! 每一跳各自按凭据作用域决定带不带头（见 [`follow_redirects`]）；带了凭据的那一跳回 401 时，
//! 不重试、不换源、不回退整文件，直接以 [`Error::CredentialRejected`] 结束。
//!
//! 带主机策略的任务（[`DownloadTask::host_policy`]）走受守卫路由（[`Via::Guarded`]）：
//! 不自动跟随跳转，每一跳在发出前按 [`HostPolicy::admits`] 与局域网地址规则核对（见 [`follow_guarded_redirects`]）；
//! 与 `credential` 互斥，同时设置时在开工前报 [`Error::PolicyConflict`]。
//! 大小未知但设了 [`DownloadTask::size_limit`] 的任务按同样方式流式截断并报 [`Error::TooLarge`]。
//! 校验同时支持 `sha1`、`sha256` 与 `md5`：边写边算，提供了几种就几种都必须匹配。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use petalfall_base::PathLocks;
use petalfall_base::dns_fallback::DnsFallback;
use petalfall_base::error_with_causes;
use petalfall_base::fs::{Md5Hasher, Sha1Hasher, Sha256Hasher};
use petalfall_base::http::HttpConfig;
use petalfall_base::net_guard::HostPolicy;
use petalfall_base::proxy::ProxySetting;
use petalfall_base::retry::{RetryPolicy, retry_async, retry_async_until};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::chunk::{Chunk, ChunkConfig, ChunkPlan};
use crate::credential::DownloadCredential;
use crate::error::{Error, Result};
use crate::gate::{DownloadGate, Seat};
use crate::health::SourceHealth;
use crate::pause::PauseSwitch;
use crate::progress::{FileProgress, ProgressReporter};
use crate::source::SourcePlan;
use crate::task::DownloadTask;
use crate::watchdog::{Armed, Carrier, Laggard, Lane, LaneGroup, Slow, StreamPace, WatchdogConfig};

/// 下载引擎的运行参数。
#[derive(Clone, Default)]
pub struct DownloadConfig {
    /// 分块下载参数。
    pub chunk: ChunkConfig,
    /// 单个源上的退避重试策略；其 `max_attempts` 即「切换镜像前在同一源上的尝试次数」。
    pub retry: RetryPolicy,
    /// 下载源优先级方案。
    pub sources: SourcePlan,
    /// 大文件的吞吐看门狗。
    pub watchdog: WatchdogConfig,
}

/// 单文件下载引擎。可廉价克隆（内部 `reqwest::Client` 与配置均为 `Arc` 共享），供并发池分发。
#[derive(Clone)]
pub struct Downloader {
    /// 轮流发请求的客户端，至少一个，见 [`Downloader::with_lanes`]。
    clients: Arc<[reqwest::Client]>,
    /// 不自动跟随跳转的客户端，带凭据的任务全靠它们发请求；没装时带凭据的任务直接报错。
    manual_clients: Option<Arc<[reqwest::Client]>>,
    /// 带主机策略（`allow_lan = false`）时轮流用的受守卫客户端；未显式装入时按 `guarded_http` 惰性构建一个。
    guarded_public: Arc<OnceLock<Arc<[reqwest::Client]>>>,
    /// 带主机策略（`allow_lan = true`）时轮流用的受守卫客户端；未显式装入时按 `guarded_http` 惰性构建一个。
    guarded_lan: Arc<OnceLock<Arc<[reqwest::Client]>>>,
    /// 惰性构建受守卫客户端与判定代理兜底检查所用的 HTTP 配置。
    guarded_http: Arc<HttpConfig>,
    config: Arc<DownloadConfig>,
    /// 跨任务共享的源健康表：克隆出的引擎共用同一份，一个文件学到的教训整批受用。
    health: Arc<SourceHealth>,
    /// 每一路读响应体之前都要过的闸，见 [`Downloader::with_gate`]。
    gate: Arc<DownloadGate>,
    /// 任务的暂停开关，见 [`Downloader::with_pause`]；不能暂停的下载为 `None`。
    pause: Option<Arc<PauseSwitch>>,
    /// 换慢连接时现建客户端的办法，见 [`Downloader::with_fresh_clients`]；没装时换连接也按名额的号选组内客户端。
    fresh: Option<FreshFactories>,
}

/// 现建一个客户端。
type ClientFactory = Arc<dyn Fn() -> petalfall_base::Result<reqwest::Client> + Send + Sync>;

/// 换慢连接时现建客户端的办法：普通请求与带凭据（不跳转）的请求各一个。受守卫的请求不用工厂，按
/// [`Downloader::with_guarded`] 装入的配置现建。
#[derive(Clone)]
struct FreshFactories {
    shared: ClientFactory,
    manual: ClientFactory,
}

impl Downloader {
    /// 用给定客户端与配置构造。客户端应由 [`petalfall_base::http::build_client`] 统一构建。
    pub fn new(client: reqwest::Client, config: DownloadConfig) -> Self {
        Self::with_health(client, config, Arc::new(SourceHealth::new()))
    }

    /// 复用外部的源健康表构造。多个引擎实例（如一次安装里先后装配的几个池）想共享同一份
    /// 「哪个源不通」的结论时用它。
    pub fn with_health(
        client: reqwest::Client,
        config: DownloadConfig,
        health: Arc<SourceHealth>,
    ) -> Self {
        Self {
            clients: Arc::from([client]),
            manual_clients: None,
            guarded_public: Arc::new(OnceLock::new()),
            guarded_lan: Arc::new(OnceLock::new()),
            guarded_http: Arc::new(HttpConfig::default()),
            config: Arc::new(config),
            health,
            gate: Arc::default(),
            pause: None,
            fresh: None,
        }
    }

    /// 换上共用的下载闸（默认是一个不限速的）。限速要管住全部下载，门面给每批引擎装的是同一个。
    pub fn with_gate(mut self, gate: Arc<DownloadGate>) -> Self {
        self.gate = gate;
        self
    }

    /// 这个引擎读响应体之前过的闸。
    pub fn gate(&self) -> &Arc<DownloadGate> {
        &self.gate
    }

    /// 装上任务的暂停开关。暂停期间不发新请求，正在读的响应体断开连接、已写下的留着；继续后从断点发 Range
    /// 接着取，服务器不给分段的整文件从头再取。暂停不算失败，不占重试次数、不换源，看门狗也不判慢。
    pub fn with_pause(mut self, pause: Arc<PauseSwitch>) -> Self {
        self.pause = Some(pause);
        self
    }

    /// 装上的暂停开关；没装为 `None`。
    pub fn pause_switch(&self) -> Option<&Arc<PauseSwitch>> {
        self.pause.as_ref()
    }

    /// 落樱自己让读取停着的累计时长：下载闸前等着的加上任务暂停着的。只增不减。
    pub(crate) fn held(&self) -> std::time::Duration {
        let paused = self
            .pause
            .as_ref()
            .map_or(std::time::Duration::ZERO, |pause| pause.held());
        self.gate.held() + paused
    }

    /// 装上不自动跟随跳转的客户端，应由 [`petalfall_base::http::build_manual_redirect_client`] 构建。
    /// 共享客户端跟随跳转时会把自定义头原样带到下一跳，带凭据的任务因此只能走这个客户端。
    pub fn with_manual_redirect_client(mut self, client: reqwest::Client) -> Self {
        self.manual_clients = Some(Arc::from([client]));
        self
    }

    /// 装入两组受守卫客户端（`public` 拒绝局域网解析结果，`lan` 放行局域网）与构建它们所用的
    /// [`HttpConfig`]：复用外部预建的连接池，并按配置判定代理兜底行为。客户端应由
    /// [`petalfall_base::http::build_guarded_client_with`] 构建，两组都不能为空；请求按名额的号在组内选客户端，
    /// 要一组而不是一个的原因见 [`with_lanes`](Self::with_lanes)。
    pub fn with_guarded(
        mut self,
        http: Arc<HttpConfig>,
        public: impl Into<Arc<[reqwest::Client]>>,
        lan: impl Into<Arc<[reqwest::Client]>>,
    ) -> Self {
        let (public, lan) = (public.into(), lan.into());
        assert!(
            !public.is_empty() && !lan.is_empty(),
            "受守卫的两组客户端各至少要一个"
        );
        self.guarded_http = http;
        self.guarded_public = Arc::new(OnceLock::from(public));
        self.guarded_lan = Arc::new(OnceLock::from(lan));
        self
    }

    /// 指定惰性构建受守卫客户端与代理兜底检查所用的 [`HttpConfig`]（例如应用版 UA、超时与代理设置）。
    pub fn with_guarded_http_config(mut self, http: HttpConfig) -> Self {
        self.guarded_http = Arc::new(http);
        self.guarded_public = Arc::new(OnceLock::new());
        self.guarded_lan = Arc::new(OnceLock::new());
        self
    }

    /// 换成几组客户端：`clients` 给普通请求，`manual` 给带凭据的请求。每个请求（每次尝试、每个分片）按它在下载闸上
    /// 占的名额的号对组内个数取余选客户端，跳转链上的几跳都用这一个。
    ///
    /// 为什么要多个客户端：HTTP/2 下一个客户端对同一个主机只建一条连接，一批几十个文件、一个大文件的几个分片全挤在
    /// 这一条 TCP 上。跨境线路丢包时单条连接的吞吐很低，并发再多也提不上去；每个客户端有自己的连接池，分给 N 个客户端
    /// 就是 N 条连接。只走 HTTP/1.1 的主机本来就一个请求一条连接，不受影响。
    ///
    /// 为什么按名额的号选而不是轮流取：同时在途的请求号各不相同（见 [`DownloadGate::seat`]），组内客户端不少于同时
    /// 在途的请求数时各占一条连接。轮流取会把新请求派到正忙的连接上，新响应的头排在对方已缓冲的数据后面，慢线路上
    /// 要等几十秒。请求少时号都小，只用得到前几个客户端，不多建连接。
    ///
    /// `clients` 不能为空；`manual` 为空表示不装不跳转的客户端。
    pub fn with_lanes(
        mut self,
        clients: impl Into<Arc<[reqwest::Client]>>,
        manual: impl Into<Arc<[reqwest::Client]>>,
    ) -> Self {
        let clients = clients.into();
        assert!(!clients.is_empty(), "下载引擎至少要一个客户端");
        let manual = manual.into();
        self.clients = clients;
        self.manual_clients = (!manual.is_empty()).then_some(manual);
        self
    }

    /// 装上换慢连接时现建客户端的办法：`shared` 给普通请求，`manual` 给带凭据的请求，应与 [`with_lanes`]
    /// 那两组同配置（同样的代理与 UA）；受守卫的请求按 [`with_guarded`] 装入的配置现建。
    ///
    /// 一条响应流慢得离谱、从断点换一条连接接着取时（见 [`crate::watchdog`]），那个请求用现建的客户端
    /// 发，只给这条响应流用，流读完就随它丢掉，再换就再建。为什么不换到组内别的客户端：组内的连接有快有慢，按号
    /// 换过去的可能又是一条慢的，几次都换不开；现建的才确定是一条新连接。名额照样在下载闸上占，合计在途请求数不变。
    ///
    /// 没装时换连接也按名额的号选组内客户端。现建失败不算下载失败：记一行警告，这一次改用组内的客户端。
    ///
    /// [`with_lanes`]: Self::with_lanes
    /// [`with_guarded`]: Self::with_guarded
    pub fn with_fresh_clients(
        mut self,
        shared: impl Fn() -> petalfall_base::Result<reqwest::Client> + Send + Sync + 'static,
        manual: impl Fn() -> petalfall_base::Result<reqwest::Client> + Send + Sync + 'static,
    ) -> Self {
        self.fresh = Some(FreshFactories {
            shared: Arc::new(shared),
            manual: Arc::new(manual),
        });
        self
    }

    /// 只读访问源健康表。
    pub fn health(&self) -> &Arc<SourceHealth> {
        &self.health
    }

    /// 用默认配置构造。
    pub fn with_defaults(client: reqwest::Client) -> Self {
        Self::new(client, DownloadConfig::default())
    }

    /// 只读访问运行参数。
    pub fn config(&self) -> &DownloadConfig {
        &self.config
    }

    /// 下载单个文件（无进度上报）。完成即目标文件已就绪并通过完整性校验。
    pub async fn download(&self, task: &DownloadTask) -> Result<()> {
        self.run(task, None, None).await
    }

    /// 下载单个文件，可选挂接进度累加器与取消令牌。这是引擎的总入口，负责换源编排。
    pub(crate) async fn run(
        &self,
        task: &DownloadTask,
        progress: Option<&ProgressReporter>,
        cancel: Option<&CancellationToken>,
    ) -> Result<()> {
        // 文件粒度的取消检查：还没开始的文件直接放弃，不碰磁盘。
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(Error::Cancelled);
        }
        // 装配缺陷在碰磁盘、发请求之前就报出来：拖到请求时才发现，会在重试与换源里打转，
        // 还会被记成源的故障。
        self.check_routable(task)?;
        let _dest = lock_dest(&task.dest, cancel).await?;
        let file = FileProgress::on_link(
            progress,
            self.health.link().clone(),
            self.gate.clone(),
            self.pause.clone(),
        );
        if let Some(len) = self.already_complete(task).await? {
            tracing::debug!(dest = %task.dest.display(), "目标文件已存在且校验通过，跳过下载");
            // 本就完整的文件也是这一批里已就绪的字节，不计入的话补全类批次的进度会停在 0。
            file.settle(len);
            return Ok(());
        }
        let result = self.fetch(task, &file, cancel).await;
        // 落定该文件对进度的贡献：成功按实际大小，失败（含取消）清零。
        match &result {
            Ok(len) => file.settle(*len),
            Err(_) => file.settle(0),
        }
        result.map(|_| ())
    }

    /// 逐源下载，返回落盘文件的实际大小。
    async fn fetch(
        &self,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
    ) -> Result<u64> {
        // 带主机策略的受守卫任务必须按清单声明的原始主机逐跳核验，跳过官方源到镜像站的 URL 改写，
        // 避免把白名单内合法主机改写成未在 HostPolicy 中的镜像域名后直接误拒。
        let candidates = if task.host_policy.is_some() {
            vec![task.url.clone()]
        } else {
            // 已被判定不通的主机沉底再试：几千个小文件时，每个文件各自重新发现「这个源不通」的
            // 重试与退避能浪费十几分钟。
            self.health
                .prioritize(self.config.sources.candidates(&task.url)?)
        };
        let mut last_err: Option<Error> = None;
        // 第一个因为慢而让给后面的源。后面的源若全都失败（镜像还没同步到的新文件回 404 就是这样），
        // 它是唯一真在送数据的源，要回到它关掉看门狗下完：慢也比装不上强。
        let mut slow_left: Option<&String> = None;
        for (index, url) in candidates.iter().enumerate() {
            // 换终点额度按源计：重试与分片回退都还是这个源，各记各的话一回退就清零，
            // 一个源上要白等多少个窗口就没了准数。
            let switches = AtomicU32::new(0);
            let watch = Watch::On {
                switches: &switches,
                last_source: index + 1 == candidates.len(),
            };
            let mut outcome = self.fetch_from(url, task, file, cancel, watch).await;
            if index + 1 == candidates.len() && matches!(outcome, Err(Error::SlowEndpoint { .. })) {
                // 没有别的源可换了：慢也比装不上强。不记失败，已完整的分片在续传里复用。
                tracing::warn!(
                    file = %task.dest.display(),
                    %url,
                    "已是最后一个下载源，关掉看门狗在当前终点上续传"
                );
                outcome = self.fetch_from(url, task, file, cancel, Watch::Off).await;
            }
            match outcome {
                Ok(len) => {
                    self.health.record_success(url);
                    return Ok(len);
                }
                Err(Error::Cancelled) => {
                    // 尝试已完整返回，此刻没有进行中的文件操作，清理不会与落盘赛跑。
                    // 取消是调用方的决定，不说明源的好坏，不记账。
                    self.discard_leftovers(task).await;
                    return Err(Error::Cancelled);
                }
                Err(
                    err @ (Error::CredentialRejected { .. }
                    | Error::HostRefused { .. }
                    | Error::TooLarge { .. }
                    | Error::PolicyConflict { .. }),
                ) => {
                    // 密钥失效、主机策略拒收、超限截断与策略冲突都是确定性失败：
                    // 换源只会把明确结论淹没在「所有源均失败」里，也不是源本身的可恢复故障，不记健康账。
                    tracing::warn!(
                        source_index = index,
                        file = %task.dest.display(),
                        %url,
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "下载因确定性策略或上限终止，不再尝试其余下载源"
                    );
                    return Err(err);
                }
                Err(err) => {
                    if slow_left.is_none() && matches!(err, Error::SlowEndpoint { .. }) {
                        slow_left = Some(url);
                    }
                    // 4xx 只说明「这个源没有这个文件」，换源即可，不能记在主机头上；
                    // 链路带不动同样怪不到主机，见 [`Error::is_host_fault`]。
                    self.health.record_failure(url, err.is_host_fault());
                    // 换源前的分片纪律：分片只按「字节数吻合」判定已完成，与是哪个源写的无关。
                    // 带哈希（sha1 或 sha256）的任务即使跨源拼出坏文件也会在 finalize 被抓住并连分片一起清掉；
                    // 没有哈希的任务只校验总大小，那层兜底不存在，必须在换源前清掉本源残留的
                    // 分片，否则下一个源会把上一个源写的字节当成已完成直接拼进去。
                    // 只在还有下一个源时清：最后一个源上留着分片，是给下次重跑用的断点。
                    if !has_hash(task) && index + 1 < candidates.len() {
                        self.remove_parts(task).await;
                    }
                    tracing::warn!(
                        source_index = index,
                        file = %task.dest.display(),
                        %url,
                        http_status = ?err.http_status(),
                        host_fault = err.is_host_fault(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "该下载源尝试耗尽，切换下一个源"
                    );
                    // 副本没有这个文件或连不上，说明不了文件为什么下不来，不顶替前面的源的失败原因：顶替掉的话，
                    // 源连不上会被报成 404，上层认不出离线，批量池也不再收尾重试。本机写盘失败与从哪里下无关，照样算数。
                    if last_err.is_none()
                        || err.is_local_io()
                        || !self.config.sources.is_backup(&task.url, url)?
                    {
                        last_err = Some(telling_failure(last_err, err));
                    }
                }
            }
        }
        // 最后一个源判慢时已在循环里关掉看门狗续传过，留在这里的只可能是更早的源。
        if let Some(url) = slow_left {
            tracing::warn!(
                file = %task.dest.display(),
                %url,
                "其余下载源都失败，回到慢的那个源关掉看门狗下完"
            );
            // 同换源前的分片纪律：没有哈希兜底时，最后一个源留下的分片不能拼进这个源的文件。
            if !has_hash(task) {
                self.remove_parts(task).await;
            }
            match self.fetch_from(url, task, file, cancel, Watch::Off).await {
                Ok(len) => {
                    self.health.record_success(url);
                    return Ok(len);
                }
                Err(Error::Cancelled) => {
                    self.discard_leftovers(task).await;
                    return Err(Error::Cancelled);
                }
                Err(
                    err @ (Error::CredentialRejected { .. }
                    | Error::HostRefused { .. }
                    | Error::TooLarge { .. }
                    | Error::PolicyConflict { .. }),
                ) => return Err(err),
                Err(err) => {
                    self.health.record_failure(url, err.is_host_fault());
                    tracing::warn!(
                        file = %task.dest.display(),
                        %url,
                        http_status = ?err.http_status(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "回到慢源关掉看门狗后仍失败"
                    );
                    last_err = Some(telling_failure(last_err, err));
                }
            }
        }
        // 候选列表由 SourcePlan::candidates 保证非空，走到这里说明那条保证被破坏了。
        let last = last_err.ok_or(Error::Internal {
            what: "候选下载源列表为空",
        })?;
        Err(Error::AllSourcesExhausted {
            url: task.url.clone(),
            last: Box::new(last),
        })
    }

    /// 在一个源上完成下载。分片路径在本源上彻底失败时，退回整文件单请求再试一轮：分片依赖
    /// Range，而 Range 恰是最容易被 CDN 前端搞坏的一环（见 [`probe_final_url`]），宁可失去并行
    /// 加速，也不能因此判定文件装不上。
    ///
    /// 慢终点不走这条回退：整文件回退是给 Range 故障的，换成单请求照样打在慢终点上。
    async fn fetch_from(
        &self,
        url: &str,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
        watch: Watch<'_>,
    ) -> Result<u64> {
        let transfer = transfer_for(&self.config.chunk, url, task.size);
        if transfer == Transfer::Whole {
            return self
                .retry_on(url, task, file, cancel, transfer, watch)
                .await;
        }
        let chunk_err = match self
            .retry_on(url, task, file, cancel, transfer, watch)
            .await
        {
            Ok(len) => return Ok(len),
            Err(err) if ends_the_download(&err) || matches!(err, Error::SlowEndpoint { .. }) => {
                return Err(err);
            }
            Err(err) => err,
        };
        tracing::info!(
            file = %task.dest.display(),
            %url,
            error = %error_with_causes(&chunk_err),
            remote = chunk_err.remote_addr().map(tracing::field::display),
            remote_kind = chunk_err.remote_kind(),
            "分片路径失败，回退整文件单请求重下"
        );
        match self
            .retry_on(url, task, file, cancel, Transfer::Whole, watch)
            .await
        {
            Ok(len) => {
                // 分片路径已放弃，残留分片不会再被续传复用，留着只是长期占盘。
                self.remove_parts(task).await;
                Ok(len)
            }
            // 回退阶段判慢要原样交给换源编排：包进双失败里，最后一个源就认不出该关看门狗续传了。
            // 分片阶段为什么失败已在上面那条日志里。
            Err(err) if ends_the_download(&err) || matches!(err, Error::SlowEndpoint { .. }) => {
                Err(err)
            }
            Err(fallback_err) => {
                tracing::warn!(
                    stage = "fallback",
                    file = %task.dest.display(),
                    %url,
                    http_status = ?fallback_err.http_status(),
                    // 两个阶段的拒绝理由往往不同（典型是分片 404、回退 503），单列一格免得看丢。
                    chunked_status = ?chunk_err.http_status(),
                    error = %error_with_causes(&fallback_err),
                    remote = fallback_err.remote_addr().map(tracing::field::display),
                    remote_kind = fallback_err.remote_kind(),
                    "整文件回退同样失败"
                );
                Err(Error::ChunkedFallbackFailed {
                    url: url.to_owned(),
                    chunked: Box::new(chunk_err),
                    fallback: Box::new(fallback_err),
                })
            }
        }
    }

    /// 在一个源上按指定传输方式做指数退避重试：op 每次生成新 future，携带当前源的 URL。
    async fn retry_on(
        &self,
        url: &str,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
        transfer: Transfer,
        watch: Watch<'_>,
    ) -> Result<u64> {
        let attempt = || self.attempt(url, task, file, cancel, transfer, watch);
        if task.one_try_per_source {
            return attempt().await;
        }
        match cancel {
            // 退避等待里观察到取消即视为取消；进行中的尝试自己在网络等待点上响应。
            Some(token) => retry_async_until(&self.config.retry, token.cancelled(), attempt)
                .await
                .unwrap_or(Err(Error::Cancelled)),
            None => retry_async(&self.config.retry, attempt).await,
        }
    }

    /// 针对一个具体 URL 的一次完整下载尝试：下载 -> 合并临时文件 -> 校验 -> 原子落位。
    ///
    /// 传输方式由调用方决定而非此处推导：回退路径要在同一个 URL 上强制走整文件单请求。
    /// 成功时返回落盘文件的实际大小。
    async fn attempt(
        &self,
        url: &str,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
        transfer: Transfer,
        watch: Watch<'_>,
    ) -> Result<u64> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(Error::Cancelled);
        }
        // 上一次尝试（重试、回退或换源前那一轮）写下的字节都作废：本次复用的分片会重新计入。
        file.reset();
        if let Some(parent) = task.dest.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|source| io_error(parent, source))?;
        }

        // 每次尝试从空摘要开始：上一次尝试喂进去的字节已作废。
        let mut landing = Landing::for_task(task);
        let job = Job {
            task,
            file,
            cancel,
            watchdog: match watch {
                Watch::On {
                    switches,
                    last_source,
                } if self.config.watchdog.applies_to(task.size) => Some(Watched {
                    config: self.config.watchdog,
                    switches,
                    last_source,
                }),
                _ => None,
            },
        };
        let assembled = match transfer {
            Transfer::Chunked { total } => {
                self.download_chunked(url, job, total, &mut landing).await?
            }
            Transfer::Whole => Assembled {
                len: self.download_stream(url, job, &mut landing).await?,
                parts: Vec::new(),
            },
        };

        self.finalize(task, assembled, landing).await
    }

    /// 单流下载：一次 GET 流式落到临时文件，返回写入字节数。用于小文件或大小未知的文件。
    ///
    /// 看门狗判慢时向原地址重新取终点，在新终点上从头重下：单流没有续传，半截临时文件已在失败时删掉。
    async fn download_stream<'a>(
        &self,
        url: &str,
        job: Job<'a>,
        landing: &mut Landing<'a>,
    ) -> Result<u64> {
        let temp = temp_path(&job.task.dest);
        let route = self.route_for(job)?;
        let durable = landing.durable();
        let mut target = url.to_owned();
        loop {
            let mut armed = job.arm();
            // 跟随跳转之后真正送数据的终点，响应头到了才知道；之前按请求地址算。
            let mut endpoint = target.clone();
            let result: Result<u64> = async {
                let resp = route
                    .get(
                        &target,
                        None,
                        armed.as_ref().map(Armed::token).or(job.cancel),
                    )
                    .await?;
                endpoint = resp.url().as_str().to_owned();
                if job.nowhere_to_switch(url, &endpoint) {
                    // 连同令牌一起撤掉，响应体改看用户令牌：撤掉前一刻判的慢没人接，不能被读成用户取消。
                    armed = None;
                }
                let net = armed.as_ref().map(Armed::token).or(job.cancel);
                let status = resp.status();
                if !status.is_success() {
                    return Err(Error::Status {
                        url: target.clone(),
                        status: status.as_u16(),
                    });
                }
                let mut from = Resume {
                    route: &route,
                    origin: url,
                    endpoint: endpoint.clone(),
                    start: 0,
                    end: job.task.size.and_then(|size| size.checked_sub(1)),
                    whole: true,
                    swap: armed
                        .is_none()
                        .then_some(self.config.watchdog)
                        .filter(|config| config.enabled),
                    swaps: 0,
                };
                let streamed = stream_to_file(
                    resp,
                    &mut from,
                    &temp,
                    job.file,
                    net,
                    Some(&mut *landing),
                    stream_cap_for(job.task),
                    durable,
                )
                .await;
                // 暂停后续传时可能换过终点，看门狗判慢要算在真正送数据的那个头上。
                endpoint = from.endpoint;
                match streamed {
                    Ok(len) => Ok(len),
                    Err(err) => {
                        // 单流不做续传，失败即清掉半截临时文件，下次从头再来。
                        let _ = tokio::fs::remove_file(&temp).await;
                        Err(err)
                    }
                }
            }
            .await;
            let fired = armed.and_then(Armed::disarm);
            let err = match result {
                Ok(len) => return Ok(len),
                Err(err) => err,
            };
            if job.user_cancelled() {
                return Err(Error::Cancelled);
            }
            let (Some(verdict), Some(watched)) = (fired, job.watchdog) else {
                return Err(err);
            };
            target = self
                .next_endpoint(url, &endpoint, job, watched, verdict)
                .await?
                .url;
            // 新终点上从头重下：摘要与已计入的字节都作废。
            *landing = Landing::for_task(job.task);
            job.file.reset();
        }
    }

    /// 分块下载的入口：先把跳转解干净，再对最终地址发 Range，失败按阶段落日志。
    ///
    /// 看门狗判慢时等在途分片都停下，向原地址重新取终点，在新终点上续传：已完整的分片一律保留，
    /// 只对没下完的发 Range。分片全部收齐才合并，合并不计时：大文件合并的磁盘时间不能被当成慢。
    async fn download_chunked<'a>(
        &self,
        url: &str,
        job: Job<'a>,
        total: u64,
        landing: &mut Landing<'a>,
    ) -> Result<Assembled> {
        let task = job.task;
        let route = self.route_for(job)?;
        let probed = match probe_final_url(&route, url, job.cancel).await {
            Ok(resolved) => resolved,
            Err(err) => {
                if !err.is_cancelled() {
                    tracing::warn!(
                        stage = "probe",
                        file = %task.dest.display(),
                        %url,
                        http_status = ?err.http_status(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "探测最终下载地址失败"
                    );
                }
                return Err(err);
            }
        };
        if probed.url != url {
            tracing::debug!(
                file = %task.dest.display(),
                %url,
                final_url = %probed.url,
                "下载地址存在跳转，分片请求改打最终地址"
            );
        }
        let job = if job.nowhere_to_switch(url, &probed.url) {
            Job {
                watchdog: None,
                ..job
            }
        } else {
            job
        };

        let mut endpoint = probed;
        let fetched = loop {
            let armed = job.arm();
            let net = armed.as_ref().map(Armed::token).or(job.cancel);
            let result = self
                .fetch_chunks(url, &endpoint, job, net, total, landing)
                .await;
            let fired = armed.and_then(Armed::disarm);
            let err = match result {
                Ok(fetched) => break fetched,
                Err(err) => err,
            };
            if job.user_cancelled() {
                return Err(Error::Cancelled);
            }
            if let (Some(verdict), Some(watched)) = (fired, job.watchdog) {
                endpoint = self
                    .next_endpoint(url, &endpoint.url, job, watched, verdict)
                    .await?;
                // 在途分片都已停下，此刻退回不会与分片记账赛跑；续传时完整的分片重新计入。
                job.file.reset();
                // 忽略 Range 的整体 200 会边写合并临时文件边算摘要，换终点后两者都作废。
                *landing = Landing::for_task(task);
                remove_if_present(&temp_path(&task.dest)).await;
                continue;
            }
            if !err.is_cancelled() {
                tracing::warn!(
                    stage = "chunk",
                    file = %task.dest.display(),
                    %url,
                    final_url = %endpoint.url,
                    http_status = ?err.http_status(),
                    error = %error_with_causes(&err),
                    remote = err.remote_addr().map(tracing::field::display),
                    remote_kind = err.remote_kind(),
                    "分片下载失败"
                );
            }
            return Err(err);
        };

        match fetched {
            // 这个源不认 Range，先前的源留着供续传的分片用不上了，同样在落位后清掉。
            Fetched::Whole(len) => Ok(Assembled {
                len,
                parts: self.part_paths(task),
            }),
            Fetched::Parts(plan) => {
                let temp = temp_path(&task.dest);
                let durable = landing.durable();
                let len =
                    concat_parts(&plan, &task.dest, &temp, Some(&mut *landing), durable).await?;
                Ok(Assembled {
                    len,
                    parts: plan
                        .chunks
                        .iter()
                        .map(|chunk| part_path(&task.dest, chunk.index))
                        .collect(),
                })
            }
        }
    }

    /// 在一个终点上把分片收齐，不合并。
    ///
    /// `endpoint` 必须是 [`probe_final_url`] 解出的终点：所有请求都直接打在源站上，不再经过任何跳转。
    /// `origin` 是解出它之前的地址，暂停之后终点不认续传时回那里重新解。
    /// `cancel` 是网络操作观察的令牌，武装看门狗时是它的子令牌。
    ///
    /// 终点认分段时各分片一视同仁：完整的跳过，没完整的一律要求 206；解终点时 `0-0` 回了 206、真分片却回 200 的，
    /// 报 [`Error::RangeUnsupported`] 交给整文件回退。终点不认分段时整个文件一次取，落到合并临时文件。
    ///
    /// 带校验值的任务，没下完的分片从断点接着下，见 [`resume_point`]；接错了由合并后的校验兜底，
    /// 校验不过时 [`Downloader::finalize`] 清掉全部分片从头来。
    async fn fetch_chunks(
        &self,
        origin: &str,
        endpoint: &Probed,
        job: Job<'_>,
        cancel: Option<&CancellationToken>,
        total: u64,
        landing: &mut Landing<'_>,
    ) -> Result<Fetched> {
        let task = job.task;
        let file = job.file;
        let temp = temp_path(&task.dest);
        let durable = landing.durable();
        let plan = ChunkPlan::compute(
            total,
            self.config.chunk.chunk_size,
            self.config.chunk.max_chunks,
        );
        let route = self.route_for(job)?;
        let url = endpoint.url.as_str();

        if !endpoint.ranged {
            let resp = route.get(url, None, cancel).await?;
            let status = resp.status();
            if status != reqwest::StatusCode::OK {
                return Err(Error::Status {
                    url: url.to_owned(),
                    status: status.as_u16(),
                });
            }
            let mut whole = Resume {
                route: &route,
                origin,
                endpoint: url.to_owned(),
                start: 0,
                end: total.checked_sub(1),
                whole: true,
                swap: route.swap,
                swaps: 0,
            };
            return match stream_to_file(
                resp,
                &mut whole,
                &temp,
                file,
                cancel,
                Some(&mut *landing),
                Some(StreamCap::Exact(total)),
                durable,
            )
            .await
            {
                Ok(len) => Ok(Fetched::Whole(len)),
                Err(err) => {
                    let _ = tokio::fs::remove_file(&temp).await;
                    Err(err)
                }
            };
        }

        let resumable = has_hash(task);
        // 分片并发下载，已完成的分片（尺寸吻合）跳过——这是断点续传的落点。
        // 分片不算摘要：合并时按序读回来一次性算，乱序到达的分片没法边写边算。
        //
        // 本文件没有在下的分片时下一片照常派；已有在下的，要多开一路得先从闸上拿到富余名额（合计在途请求低于
        // `split_below_requests`），理由见 [`crate::chunk::SPLIT_BELOW_REQUESTS`]。等的同时本文件的分片下完了照常
        // 收；收完一片还有别的在下时接着等富余：合计没有富余时多开的路数随分片下完逐个退回一路。
        let concurrency = self.config.chunk.chunk_concurrency.max(1);
        let split_below = self.config.chunk.split_below_requests;
        let owned_cancel = cancel.cloned();
        let mut set: JoinSet<Result<()>> = JoinSet::new();
        let mut first_err: Option<Error> = None;
        let note = |first_err: &mut Option<Error>, joined: std::result::Result<Result<()>, _>| {
            let err = match joined {
                Ok(Ok(())) => return,
                Ok(Err(err)) => err,
                Err(join) => Error::TaskJoin(join),
            };
            first_err.get_or_insert(err);
        };
        'dispatch: for chunk in plan.chunks.iter().copied() {
            let part = part_path(&task.dest, chunk.index);
            if part_complete(&part, chunk.byte_len()).await {
                file.reused(chunk.byte_len());
                continue;
            }
            let mut handed = None;
            let spare = route.spare(split_below, cancel);
            let mut spare = std::pin::pin!(spare);
            while !set.is_empty() {
                if set.len() >= concurrency {
                    if let Some(joined) = set.join_next().await {
                        note(&mut first_err, joined);
                    }
                    continue;
                }
                tokio::select! {
                    seat = spare.as_mut() => match seat {
                        Ok(seat) => {
                            handed = Some(seat);
                            break;
                        }
                        // 被取消也不能直接返回，已派出的分片要等它们写完再交给外层清理。
                        Err(err) => {
                            first_err.get_or_insert(err);
                            break 'dispatch;
                        }
                    },
                    Some(joined) = set.join_next() => note(&mut first_err, joined),
                }
            }
            // 每片各取一次路由：分片轮到不同的客户端，才落在不同的连接上并行。开头已取过一次，这里不会失败；
            // 真失败也不能直接返回，理由同上。
            let route = match self.route_for(job) {
                Ok(route) => route,
                Err(err) => {
                    first_err = Some(err);
                    break;
                }
            };
            if let Some(seat) = handed {
                route.hand(seat);
            }
            let url = url.to_owned();
            let origin = origin.to_owned();
            let chunk_file = file.clone();
            let token = owned_cancel.clone();
            set.spawn(async move {
                download_one_chunk(
                    &route,
                    &origin,
                    &url,
                    chunk,
                    &part,
                    &chunk_file,
                    token.as_ref(),
                    durable,
                    resumable,
                )
                .await
            });
        }

        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
                Err(join) => {
                    if first_err.is_none() {
                        first_err = Some(Error::TaskJoin(join));
                    }
                }
            }
        }
        if let Some(err) = first_err {
            // 网络类失败：保留已完成分片，交由外层重试断点续传，不在此清理。
            return Err(err);
        }
        Ok(Fetched::Parts(plan))
    }

    /// 看门狗判慢后向原地址重新取终点。BMCLAPI 这类分发入口每次请求都可能跳到不同节点，再问一次
    /// 往往就能换到快的；节点地址带签名与过期参数，只在这一次尝试里用，不跨文件留存。
    ///
    /// 换出了新终点就返回它。原地址仍跳回同一个节点（见 [`same_node`]；没有跳转的源就是这样）
    /// 或换终点次数已用尽，返回 [`Error::SlowEndpoint`] 交给换源；重新取终点本身失败，原样返回那个错误。
    async fn next_endpoint(
        &self,
        origin: &str,
        slow: &str,
        job: Job<'_>,
        watched: Watched<'_>,
        verdict: Slow,
    ) -> Result<Probed> {
        let Watched {
            config, switches, ..
        } = watched;
        let Slow {
            bytes_per_sec,
            cause,
        } = verdict;
        let dest = job.task.dest.display();
        let window_secs = config.window.as_secs();
        tracing::warn!(
            file = %dest,
            endpoint = %slow,
            bytes_per_sec,
            window_secs,
            ?cause,
            "下载终点吞吐过低，放弃该终点"
        );
        let slow_endpoint = || Error::SlowEndpoint {
            url: slow.to_owned(),
            bytes_per_sec,
            threshold: config.min_bytes_per_sec,
            window_secs,
            cause,
        };
        let used = switches.load(Ordering::Relaxed);
        if used >= config.max_endpoint_switches {
            tracing::warn!(
                file = %dest,
                url = %origin,
                switches = used,
                "换终点次数已用尽，换下一个下载源"
            );
            return Err(slow_endpoint());
        }
        let route = self.route_for(job)?;
        let next: Probed = match probe_final_url(&route, origin, job.cancel).await {
            Ok(next) => next,
            Err(err) => {
                if !err.is_cancelled() {
                    tracing::warn!(
                        stage = "probe",
                        file = %dest,
                        url = %origin,
                        http_status = ?err.http_status(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "探测最终下载地址失败"
                    );
                }
                return Err(err);
            }
        };
        if same_node(&next.url, slow) {
            tracing::warn!(
                file = %dest,
                url = %origin,
                endpoint = %slow,
                "原地址没有换出新终点，换下一个下载源"
            );
            return Err(slow_endpoint());
        }
        switches.store(used + 1, Ordering::Relaxed);
        tracing::info!(
            file = %dest,
            from = %slow,
            to = %next.url,
            switches = used + 1,
            "向原地址重新取到新终点，接着续传"
        );
        Ok(next)
    }

    /// 合并后校验并原子落位，返回文件实际大小。大小/哈希不符视为损坏：清掉临时文件与分片，
    /// 让外层重下。
    async fn finalize(
        &self,
        task: &DownloadTask,
        assembled: Assembled,
        landing: Landing<'_>,
    ) -> Result<u64> {
        let temp = temp_path(&task.dest);
        let Assembled { len, parts } = assembled;
        if let Some(expected) = task.size
            && len != expected
        {
            cleanup(&temp, &parts).await;
            return Err(Error::SizeMismatch {
                url: task.url.clone(),
                expected,
                actual: len,
            });
        }
        if let Err(err) = landing.verify() {
            // 哈希不符 -> 分片产出了错误内容，必须删除分片，否则续传会一直复用坏数据。
            cleanup(&temp, &parts).await;
            return Err(err.into());
        }
        tokio::fs::rename(&temp, &task.dest)
            .await
            .map_err(|source| io_error(&task.dest, source))?;
        for part in &parts {
            let _ = tokio::fs::remove_file(part).await;
        }
        Ok(len)
    }

    /// 取消后清掉该文件的全部中间产物：合并临时文件与按分块计划能推出的所有分片。
    ///
    /// 分片计划由「大小 + 分块配置」确定性算出，无需记账即可定位每个分片；大小未知的任务
    /// 从不走分块，只有临时文件。取消意味着放弃，断点续传用的分片也一并删掉。
    async fn discard_leftovers(&self, task: &DownloadTask) {
        remove_if_present(&temp_path(&task.dest)).await;
        self.remove_parts(task).await;
    }

    /// 删掉该任务按分块计划能推出的全部分片。用于取消、放弃分片路径与换源前的清理。
    async fn remove_parts(&self, task: &DownloadTask) {
        for part in self.part_paths(task) {
            remove_if_present(&part).await;
        }
    }

    /// 该任务按分块计划能推出的全部分片路径，不管在不在盘上；大小未知的任务没有分片。
    fn part_paths(&self, task: &DownloadTask) -> Vec<PathBuf> {
        let Some(total) = task.size else {
            return Vec::new();
        };
        ChunkPlan::compute(
            total,
            self.config.chunk.chunk_size,
            self.config.chunk.max_chunks,
        )
        .chunks
        .iter()
        .map(|chunk| part_path(&task.dest, chunk.index))
        .collect()
    }

    /// 这个任务的下一个请求怎么发：普通任务走共享客户端，带凭据走不自动跳转的客户端，
    /// 带主机策略走受守卫的不自动跳转客户端。拿着的是那一整组，每个请求发时才按名额的号选，见
    /// [`Downloader::with_lanes`]。
    fn route_for(&self, job: Job<'_>) -> Result<Route> {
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
    fn check_routable(&self, task: &DownloadTask) -> Result<()> {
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

    fn manual_lanes(&self) -> Result<&Arc<[reqwest::Client]>> {
        self.manual_clients.as_ref().ok_or(Error::Internal {
            what: "带下载凭据的任务需要不自动跳转的客户端",
        })
    }

    fn guarded_lanes(&self, allow_lan: bool) -> Result<&Arc<[reqwest::Client]>> {
        let slot = if allow_lan {
            &self.guarded_lan
        } else {
            &self.guarded_public
        };
        if let Some(clients) = slot.get() {
            return Ok(clients);
        }
        let built = petalfall_base::http::build_guarded_client_with(&self.guarded_http, allow_lan)?;
        Ok(slot.get_or_init(|| Arc::from([built])))
    }

    /// 目标是否已存在且满足完整性契约：声明了大小先比大小，有 sha256 / sha1 则全部校验，
    /// 大小与哈希都没有则不认为完整（仅设 `size_limit` 不算完整性契约）。完整时返回文件大小，供进度计入。
    ///
    /// 先比大小是为了省哈希：补全与修复要对成千个已存在的资源对象逐个判定，大小不符的必然不完整，
    /// 不必再把它整份读一遍。
    async fn already_complete(&self, task: &DownloadTask) -> Result<Option<u64>> {
        let len = match tokio::fs::metadata(&task.dest).await {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(&task.dest, source)),
        };
        if task.size.is_some_and(|size| size != len) {
            return Ok(None);
        }
        if task.size.is_none() && !has_hash(task) {
            return Ok(None);
        }
        if let Some(sha256) = &task.sha256 {
            match petalfall_base::fs::verify_sha256(&task.dest, sha256).await {
                Ok(()) => {}
                Err(petalfall_base::Error::HashMismatch { .. }) => return Ok(None),
                Err(err) => return Err(err.into()),
            }
        }
        if let Some(sha1) = &task.sha1 {
            match petalfall_base::fs::verify_sha1(&task.dest, sha1).await {
                Ok(()) => {}
                Err(petalfall_base::Error::HashMismatch { .. }) => return Ok(None),
                Err(err) => return Err(err.into()),
            }
        }
        if let Some(md5) = &task.md5 {
            match petalfall_base::fs::verify_md5(&task.dest, md5).await {
                Ok(()) => {}
                Err(petalfall_base::Error::HashMismatch { .. }) => return Ok(None),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(Some(len))
    }
}

/// 本次调用是否让吞吐看门狗盯着大文件。
#[derive(Debug, Clone, Copy)]
enum Watch<'a> {
    /// 盯着，带上这个源已用掉的换终点次数。用原子量只为让跨 await 的下载 future 能 Send，
    /// 同一个文件的换终点永远一个接一个发生。
    On {
        switches: &'a AtomicU32,
        /// 后面已没有源可换：判慢只剩换终点一条路，终点与原地址同一个节点时就不值得盯。
        last_source: bool,
    },
    /// 已是最后一个源时用：没有别的源可换，慢也得装上。
    Off,
}

/// 看门狗盯着一次尝试时用到的东西。
#[derive(Clone, Copy)]
struct Watched<'a> {
    config: WatchdogConfig,
    switches: &'a AtomicU32,
    last_source: bool,
}

/// 一个文件在一次尝试里不变的几样东西。
#[derive(Clone, Copy)]
struct Job<'a> {
    task: &'a DownloadTask,
    file: &'a FileProgress,
    /// 用户的取消令牌。
    cancel: Option<&'a CancellationToken>,
    /// 本次尝试要武装的看门狗；不盯时为 `None`。
    watchdog: Option<Watched<'a>>,
}

impl Job<'_> {
    /// 为一个终点武装看门狗，每个终点各开一个新窗口；不盯时为 `None`，网络操作直接观察用户令牌。
    fn arm(&self) -> Option<Armed> {
        self.watchdog
            .map(|watched| Armed::arm(watched.config, self.file, self.cancel))
    }

    /// 用户是否已取消。看门狗的令牌是用户令牌的子令牌，两者都会让网络操作返回取消，
    /// 先看这里才分得清是谁停的。
    fn user_cancelled(&self) -> bool {
        self.cancel.is_some_and(CancellationToken::is_cancelled)
    }

    /// 送数据的终点是否没有可换的余地：后面没有源，终点又与原地址同一个节点（原地址不跳转就是这样）。
    /// 这时判慢后向原地址重新取到的还是它，换源又无源可换，掐断只会白扔在途字节，这次传输不盯。
    fn nowhere_to_switch(&self, origin: &str, endpoint: &str) -> bool {
        self.watchdog.is_some_and(|watched| watched.last_source) && same_node(origin, endpoint)
    }
}

/// 一个终点上把分片收齐的结果。
enum Fetched {
    /// 服务器忽略 Range 回了整体 200，合并临时文件已是完整文件，值为其字节数。
    Whole(u64),
    /// 各分片都已完整落盘，待合并。
    Parts(ChunkPlan),
}

/// 一次尝试落到临时文件的结果。
struct Assembled {
    /// 临时文件的字节数（写入时计数，不再回头 stat）。
    len: u64,
    /// 落位后要清理的分片；从没走分片路径的整文件下载为空。
    parts: Vec<PathBuf>,
}

/// 任务是否带了至少一种内容哈希（sha1、sha256 或 md5）。
fn has_hash(task: &DownloadTask) -> bool {
    task.sha1.is_some() || task.sha256.is_some() || task.md5.is_some()
}

/// 一次尝试的落盘约定，由任务有没有哈希（sha1 / sha256 / md5）决定。
///
/// 带哈希：边写边算摘要，合并后直接比对，不再把刚写完的文件整份读回来；也不 fsync——掉电后
/// 留下的残缺文件会在下次 `already_complete` 的哈希校验里被识破并重下，不依赖掉电一致性。
/// 没有哈希：只能靠大小判定完整，掉电留下「大小对、内容是空洞」的文件识别不出来，必须 fsync。
/// SSD 上实测逐个 fsync 每个小文件多约 0.28 ms，资源对象几千个时累计接近一秒。
struct Landing<'a> {
    sha1: Option<(&'a str, Sha1Hasher)>,
    sha256: Option<(&'a str, Sha256Hasher)>,
    md5: Option<(&'a str, Md5Hasher)>,
}

impl<'a> Landing<'a> {
    fn for_task(task: &'a DownloadTask) -> Self {
        Self {
            sha1: task
                .sha1
                .as_deref()
                .map(|expected| (expected, Sha1Hasher::new())),
            sha256: task
                .sha256
                .as_deref()
                .map(|expected| (expected, Sha256Hasher::new())),
            md5: task
                .md5
                .as_deref()
                .map(|expected| (expected, Md5Hasher::new())),
        }
    }

    /// 落盘后是否需要 fsync。
    fn durable(&self) -> bool {
        self.sha1.is_none() && self.sha256.is_none() && self.md5.is_none()
    }

    /// 把刚写入临时文件的一段字节同时喂给启用的摘要计算器。
    fn update(&mut self, bytes: &[u8]) {
        if let Some((_, hasher)) = &mut self.sha1 {
            hasher.update(bytes);
        }
        if let Some((_, hasher)) = &mut self.sha256 {
            hasher.update(bytes);
        }
        if let Some((_, hasher)) = &mut self.md5 {
            hasher.update(bytes);
        }
    }

    /// 从头再写同一个文件：已喂进去的字节作废。
    fn restart(&mut self) {
        if let Some((_, hasher)) = &mut self.sha1 {
            *hasher = Sha1Hasher::new();
        }
        if let Some((_, hasher)) = &mut self.sha256 {
            *hasher = Sha256Hasher::new();
        }
        if let Some((_, hasher)) = &mut self.md5 {
            *hasher = Md5Hasher::new();
        }
    }

    /// 比对全部已启用的摘要；提供了几种就几种都必须匹配。
    fn verify(self) -> petalfall_base::Result<()> {
        if let Some((expected, hasher)) = self.sha1 {
            hasher.verify(expected)?;
        }
        if let Some((expected, hasher)) = self.sha256 {
            hasher.verify(expected)?;
        }
        if let Some((expected, hasher)) = self.md5 {
            hasher.verify(expected)?;
        }
        Ok(())
    }
}

/// 两个下载地址是否落在同一个节点上：比协议、主机与端口，不比路径和查询串。
///
/// BMCLAPI 每次跳转都给节点地址签上新的签名与过期时间，同一个节点两次跳出来的完整地址也不一样，
/// 逐字比较认不出「节点没换」，会在同一个慢节点上再白等一个窗口。解析不了的地址只能逐字比。
fn same_node(a: &str, b: &str) -> bool {
    match (reqwest::Url::parse(a), reqwest::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => a == b,
    }
}

/// 又一个源失败之后，多源耗尽时该报哪一个错误：一般报最近的。前面有源的内容已经下到、却因磁盘写满落不了盘时
/// 报那一次：后面的源（国内连不上的官方源常排在最后）连不连得上都改变不了它，换成「连不上」会让人去查网络，
/// 上层还会把它当成没能从下载源拿到、可以先放过的文件。
fn telling_failure(previous: Option<Error>, latest: Error) -> Error {
    match previous {
        Some(previous) if previous.is_storage_full() => previous,
        _ => latest,
    }
}

/// 换源、回退都救不回来的失败：取消、密钥被拒、主机策略拒收、硬上限超限与策略冲突。
fn ends_the_download(err: &Error) -> bool {
    err.is_cancelled()
        || matches!(
            err,
            Error::CredentialRejected { .. }
                | Error::HostRefused { .. }
                | Error::TooLarge { .. }
                | Error::PolicyConflict { .. }
        )
}

/// 逐跳跟随时引擎最多跟随的跳数，与 reqwest 默认跳转策略的上限相同。
const MAX_REDIRECTS: usize = 10;

/// 一个任务的请求怎么发，以及发之前要看的暂停开关与要占名额的下载闸。克隆只是增加引用计数，分片任务各持一份。
#[derive(Clone)]
struct Route {
    via: Via,
    /// 任务的暂停开关，见 [`Downloader::with_pause`]。
    pause: Option<Arc<PauseSwitch>>,
    /// 每个请求发之前在这里占一个连接名额，见 [`DownloadGate::seat`]。
    gate: Arc<DownloadGate>,
    /// 这个文件排队等名额的计数（[`FileProgress::seat_queue`]），看门狗凭它不把排队的那几拍算到终点头上。
    queued: Arc<AtomicUsize>,
    /// 派分片时从闸上拿到的富余名额（[`DownloadGate::spare`]），留给这一路的第一个请求直接用。
    handed: Arc<Mutex<Option<Seat>>>,
    /// 单条响应流慢得离谱时换连接用的门槛；文件级看门狗武装着（由它换终点）或总开关关着时为 `None`。
    swap: Option<WatchdogConfig>,
    /// 换连接时现建与这一组同类的客户端，见 [`Downloader::with_fresh_clients`]；没装为 `None`。
    fresh: Option<ClientFactory>,
}

/// 换慢连接时现建的客户端，只给一条响应流用，流读完就随它丢掉。
struct FreshClient {
    client: reqwest::Client,
    lane: Lane,
}

/// 占着连接名额的响应：名额跟着它走，响应体读完放下或中途放下时一起让出。
struct Reply {
    resp: reqwest::Response,
    /// 发出这个请求的客户端，看门狗凭它认出 HTTP/2 下共用的连接。
    lane: Lane,
    _seat: Seat,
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
enum Via {
    /// 共享客户端，跳转由 reqwest 自动跟随。`manual` 是 Downloader 不自动跳转的那组（没装为 `None`），
    /// 解终点时要看某一跳自己回什么，见 [`probe_final_url`]。
    Auto {
        clients: Arc<[reqwest::Client]>,
        manual: Option<Arc<[reqwest::Client]>>,
    },
    /// 不自动跳转的客户端加凭据：跳转由引擎逐跳跟随，见 [`follow_redirects`]。
    Credentialed {
        clients: Arc<[reqwest::Client]>,
        credential: DownloadCredential,
    },
    /// 不自动跳转的受守卫客户端加主机策略：每一跳按 [`HostPolicy`] 与局域网规则核对，见 [`follow_guarded_redirects`]。
    Guarded {
        clients: Arc<[reqwest::Client]>,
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
    async fn get(
        &self,
        url: &str,
        range: Option<&str>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Reply> {
        self.send(url, range, true, None, cancel).await
    }

    /// 同 [`Route::get`]，`fresh` 有值时用这个现建的客户端发，不按名额的号选组内客户端；名额照占。
    async fn get_with(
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
    async fn get_unfollowed(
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
    async fn send(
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
    fn hand(&self, seat: Seat) {
        *self.handed.lock().unwrap_or_else(PoisonError::into_inner) = Some(seat);
    }

    fn take_handed(&self) -> Option<Seat> {
        self.handed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// 等一个富余名额，见 [`DownloadGate::spare`]。暂停期间不排：暂停的任务不占名额，也不排在别的任务前面。
    async fn spare(&self, cap: usize, cancel: Option<&CancellationToken>) -> Result<Seat> {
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
    fn fresh_client(&self) -> Option<FreshClient> {
        let build = self.fresh.as_ref()?;
        match build() {
            Ok(client) => Some(FreshClient {
                client,
                lane: Lane::fresh(),
            }),
            Err(err) => {
                tracing::warn!(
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
    fn clients(&self, follow: bool) -> Option<&Arc<[reqwest::Client]>> {
        match self {
            Via::Auto { clients, .. } if follow => Some(clients),
            Via::Auto { manual, .. } => manual.as_ref(),
            Via::Credentialed { clients, .. } | Via::Guarded { clients, .. } => Some(clients),
        }
    }

    /// 组内第 `index` 个客户端是哪一个：每个客户端各有连接池，看门狗靠它认出 HTTP/2 下共用的连接。
    fn lane(&self, index: usize, follow: bool) -> Lane {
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
    async fn get(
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
async fn follow_guarded_redirects(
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
                tracing::warn!(%url, last_hop = %hop, "受守卫下载跳转超过上限");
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
fn map_guarded_request_error(url: &str, source: reqwest::Error) -> Error {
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
async fn follow_redirects(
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
                tracing::warn!(%url, last_hop = %hop, "下载跳转超过上限");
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
fn is_followed_redirect(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// 在取消令牌下等待一个网络 future：令牌先触发即返回 [`Error::Cancelled`]。
///
/// 只用于发请求、读响应体这类无落盘副作用的等待，丢弃它们不会留下半截文件。
async fn until_cancelled<F: Future>(
    cancel: Option<&CancellationToken>,
    fut: F,
) -> Result<F::Output> {
    match cancel {
        Some(token) => token.run_until_cancelled(fut).await.ok_or(Error::Cancelled),
        None => Ok(fut.await),
    }
}

/// 正在下载或排队的目标路径。表里只留进行中的目标，几千个资源对象下完也不会堆积。
static DESTINATIONS: PathLocks = PathLocks::new();

/// 占住一个目标路径，同一路径上的下载在进程内一个接一个来。
///
/// 临时文件与分片按目标路径确定性命名（断点续传靠它找回分片）。两次安装同时落同一个共享文件——
/// 两个实例同时装同一游戏版本或同一加载器，库与资源对象就是这样——会往同一批临时文件里交错写入，
/// 拼出坏文件，或在改名落位时互相踩踏。等待期间照样响应取消。
async fn lock_dest(
    dest: &Path,
    cancel: Option<&CancellationToken>,
) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    until_cancelled(cancel, DESTINATIONS.slot(dest).lock_owned()).await
}

/// 删除一个可能不存在的中间文件。不存在是常态（该分片还没开始）；其余失败记日志，
/// 不让清理失败盖过本来要返回的结果（已取消、换源、回退成功）。
async fn remove_if_present(path: &Path) {
    match tokio::fs::remove_file(path).await {
        Ok(()) => tracing::debug!(path = %path.display(), "已清理下载中间文件"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "清理下载中间文件失败")
        }
    }
}

/// 一次下载尝试的传输方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transfer {
    /// 整文件单请求。
    Whole,
    /// Range 分片并发，`total` 为声明的文件大小。
    Chunked { total: u64 },
}

/// 该 URL 上的这个任务走哪种传输：分块总开关打开、大小已知且达到拆分阈值、host 不在禁用名单里，
/// 三者齐备才分片。
fn transfer_for(config: &ChunkConfig, url: &str, size: Option<u64>) -> Transfer {
    match size {
        Some(total)
            if config.enabled
                && total >= config.min_split_size
                && !config.is_host_excluded(url) =>
        {
            Transfer::Chunked { total }
        }
        _ => Transfer::Whole,
    }
}

/// [`probe_final_url`] 解出的终点。
#[derive(Debug, Clone)]
struct Probed {
    /// 跳转链末端的地址，分片与整文件请求都直接打在这里。
    url: String,
    /// 终点对 `bytes=0-0` 回了 206：认分段，可以分片。
    ranged: bool,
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
async fn probe_final_url(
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
            tracing::warn!(%url, last_hop = %current, "解下载终点跳转超过上限");
            return Err(Error::TooManyRedirects {
                url: url.to_owned(),
            });
        }
        followed += 1;
        current = next;
    }
}

/// 发起一次 Range 请求。仅放行 206（分块命中）与 200（服务器忽略 Range 的整体响应）两种成功形态。
async fn ranged_get(
    route: &Route,
    url: &str,
    start: u64,
    end: u64,
    cancel: Option<&CancellationToken>,
) -> Result<Reply> {
    let value = format!("bytes={start}-{end}");
    let resp = route.get(url, Some(&value), cancel).await?;
    let status = resp.status();
    if status == reqwest::StatusCode::PARTIAL_CONTENT || status == reqwest::StatusCode::OK {
        Ok(resp)
    } else {
        Err(Error::Status {
            url: url.to_owned(),
            status: status.as_u16(),
        })
    }
}

/// 下载单个分片到其分片文件，并校验落盘字节数与区间长度一致。
/// `origin` 是解出终点 `url` 之前的地址，见 [`Resume::origin`]。
#[allow(clippy::too_many_arguments)]
async fn download_one_chunk(
    route: &Route,
    origin: &str,
    url: &str,
    chunk: Chunk,
    part: &Path,
    file: &FileProgress,
    cancel: Option<&CancellationToken>,
    durable: bool,
    resumable: bool,
) -> Result<()> {
    let have = resume_point(part, chunk.byte_len(), resumable).await;
    let (resp, have) = request_chunk(route, url, chunk, part, have, cancel).await?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        // 分片却收到 200，意味着该源不支持 Range：上抛以触发换源，而非把整文件塞进某一分片。
        return Err(Error::RangeUnsupported {
            url: url.to_owned(),
        });
    }
    write_chunk(
        resp, route, origin, url, chunk, part, have, file, cancel, durable,
    )
    .await
}

/// 分片文件里可以接着续的字节数。按文件的实际长度算：写盘缓冲里还没落下去的字节在失败时已丢掉，本就不在
/// 文件里。没有任何校验值的任务（`resumable` 为假）不续：接错了没有东西认得出来。没有文件、已经写满
/// （完整的分片由调用方决定跳过还是重下）或长出分片的，都从头下。
async fn resume_point(part: &Path, len: u64, resumable: bool) -> u64 {
    if !resumable {
        return 0;
    }
    match tokio::fs::metadata(part).await {
        Ok(meta) if meta.len() < len => meta.len(),
        _ => 0,
    }
}

/// 对分片发 Range。分片文件里已有 `have` 字节时只要断点之后的部分；回来的 206 的 Content-Range 起点不是
/// 断点时，送来的字节接不上已有的，这一片清空从头要。返回响应与接着写的位置（从头要时为 0）；
/// 200 原样返回，由调用方判断。
async fn request_chunk(
    route: &Route,
    url: &str,
    chunk: Chunk,
    part: &Path,
    have: u64,
    cancel: Option<&CancellationToken>,
) -> Result<(Reply, u64)> {
    if have > 0 {
        let from = chunk.start + have;
        let resp = ranged_get(route, url, from, chunk.end, cancel).await?;
        if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT
            || content_range_start(&resp) == Some(from)
        {
            return Ok((resp, have));
        }
        tracing::warn!(
            part = %part.display(),
            %url,
            requested = from,
            content_range = ?resp.headers().get(reqwest::header::CONTENT_RANGE),
            "续传回的分段起点与请求的不符，这一片从头下载"
        );
        drop(resp);
        remove_if_present(part).await;
    }
    let resp = ranged_get(route, url, chunk.start, chunk.end, cancel).await?;
    Ok((resp, 0))
}

/// 206 响应的 Content-Range（`bytes a-b/total`）里的起点 `a`；没有或认不出为 `None`。
fn content_range_start(resp: &reqwest::Response) -> Option<u64> {
    let value = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    let (start, _) = value.trim().strip_prefix("bytes ")?.split_once('-')?;
    start.trim().parse().ok()
}

/// 把分片的 206 响应体接在分片文件已有的 `have` 字节之后写下，核对整片写满；已有的字节计作复用。
/// 写到一半断开时已落盘的字节留在分片文件里，下一次从那里接着要。
#[allow(clippy::too_many_arguments)]
async fn write_chunk(
    resp: Reply,
    route: &Route,
    origin: &str,
    url: &str,
    chunk: Chunk,
    part: &Path,
    have: u64,
    file: &FileProgress,
    cancel: Option<&CancellationToken>,
    durable: bool,
) -> Result<()> {
    let len = chunk.byte_len();
    file.reused(have);
    let mut from = Resume {
        route,
        origin,
        endpoint: url.to_owned(),
        start: chunk.start + have,
        end: Some(chunk.end),
        whole: false,
        swap: route.swap,
        swaps: 0,
    };
    let written = stream_into(
        resp,
        &mut from,
        part,
        have,
        file,
        cancel,
        None,
        Some(StreamCap::Exact(len - have)),
        durable,
    )
    .await?;
    // 超长的已在读的时候截下；到这里不等只可能是短了。
    if have + written != len {
        return Err(Error::IncompleteBody {
            url: url.to_owned(),
            expected: len,
            actual: have + written,
        });
    }
    Ok(())
}

/// 每个写入流前面的缓冲。tokio 的 File 每次写都要交给阻塞线程池走一趟，响应体按十几 KiB 一段到达，
/// 不攒一攒的话一个百来 KiB 的资源对象就是十来趟；攒满再写，多数资源对象一趟落盘。
const WRITE_BUFFER: usize = 128 * 1024;

/// 流式写盘时的截断上限种类。
#[derive(Debug, Clone, Copy)]
enum StreamCap {
    /// 声明了精确大小（整文件的 `size` 或分片的区间长度）：写超报 [`Error::SizeMismatch`]。
    Exact(u64),
    /// 大小未知时的硬上限（`size_limit`）：声明长度或累计字节超出即中止并报 [`Error::TooLarge`]。
    Limit(u64),
}

/// 单流下载的截断上限：声明了 `size` 时按 `size` 截断，否则按 `size_limit` 截断。
fn stream_cap_for(task: &DownloadTask) -> Option<StreamCap> {
    match (task.size, task.size_limit) {
        (Some(size), _) => Some(StreamCap::Exact(size)),
        (None, Some(limit)) => Some(StreamCap::Limit(limit)),
        (None, None) => None,
    }
}

/// 一条响应体从哪来。任务暂停时这条连接要断开，继续后按它从断点接着取：先在原终点上发 Range，终点不认了
/// （带签名的节点地址过期、节点下线）就向原地址重新解一次终点再发。
struct Resume<'a> {
    /// 发出这条请求的路由，续传的请求也走它。
    route: &'a Route,
    /// 解出终点之前的地址：分发入口这类每次跳转都给新节点的，要回这里重新要一个。
    origin: &'a str,
    /// 这条响应体此刻所在的终点（跳转之后的那个）；续传时换过终点就跟着换。
    endpoint: String,
    /// 这条响应体的第一个字节在文件里的位置：整文件为 0，分片为区间起点。
    start: u64,
    /// 最后一个字节在文件里的位置（含）；大小未知的整文件为 `None`，取到末尾。
    end: Option<u64>,
    /// 这条是整个文件：服务器不给分段时可以从头再取；分片不能，只能报错交给外层。
    whole: bool,
    /// 慢得离谱时换连接的门槛（见 [`StreamPace`]）；文件级看门狗武装着时为 `None`，由它换终点。
    swap: Option<WatchdogConfig>,
    /// 已经换过几次连接。
    swaps: u32,
}

impl Resume<'_> {
    /// 这条响应体已写下 `written` 字节时是不是已经取全：暂停恰好落在最后一块之后、读到结尾之前。
    fn covered(&self, written: u64) -> bool {
        self.end
            .is_some_and(|end| self.start.saturating_add(written) > end)
    }

    /// 暂停之后或换连接时从这条响应体的第 `written` 字节接着取，发请求前等到继续、再占名额（见 [`Route::get`]）。
    /// 返回从断点接着的 206，或整文件从头来的 200，后者带着 `true`。换连接时 `fresh` 是现建的客户端，续传的请求
    /// 用它发（见 [`Downloader::with_fresh_clients`]）。
    async fn reopen(
        &mut self,
        written: u64,
        fresh: Option<&FreshClient>,
        cancel: Option<&CancellationToken>,
    ) -> Result<(Reply, bool)> {
        let from = self.start.saturating_add(written);
        let range = match self.end {
            Some(end) => format!("bytes={from}-{end}"),
            None => format!("bytes={from}-"),
        };
        let resp = self
            .route
            .get_with(fresh, &self.endpoint, Some(&range), cancel)
            .await?;
        let status = resp.status();
        if let Some(found) = self.accept(resp)? {
            return Ok(found);
        }
        tracing::info!(
            endpoint = %self.endpoint,
            origin = %self.origin,
            http_status = status.as_u16(),
            "暂停前的下载终点不再接受续传，向原地址重新解终点"
        );
        // 新终点认不认分段不在这里判：续传请求本身就带 Range，回什么由 accept 照常分辨。
        self.endpoint = probe_final_url(self.route, self.origin, cancel).await?.url;
        let resp = self
            .route
            .get_with(fresh, &self.endpoint, Some(&range), cancel)
            .await?;
        let status = resp.status();
        self.accept(resp)?.ok_or_else(|| Error::Status {
            url: self.endpoint.clone(),
            status: status.as_u16(),
        })
    }

    /// 续传请求的回应用不用得上：206 从断点接着；整文件的 200 从头来；分片的 200 说明终点不认 Range；
    /// 别的状态为 `None`，交给调用方换终点或报错；用不上的响应连同名额就地放下。
    fn accept(&self, resp: Reply) -> Result<Option<(Reply, bool)>> {
        match resp.status() {
            reqwest::StatusCode::PARTIAL_CONTENT => Ok(Some((resp, false))),
            reqwest::StatusCode::OK if self.whole => Ok(Some((resp, true))),
            reqwest::StatusCode::OK => Err(Error::RangeUnsupported {
                url: self.endpoint.clone(),
            }),
            _ => Ok(None),
        }
    }
}

/// 流式把响应体写入文件，先清空文件，见 [`stream_into`]。
#[allow(clippy::too_many_arguments)]
async fn stream_to_file(
    resp: Reply,
    from: &mut Resume<'_>,
    path: &Path,
    progress: &FileProgress,
    cancel: Option<&CancellationToken>,
    landing: Option<&mut Landing<'_>>,
    cap: Option<StreamCap>,
    durable: bool,
) -> Result<u64> {
    stream_into(resp, from, path, 0, progress, cancel, landing, cap, durable).await
}

/// 流式把响应体写入文件：文件只留前 `keep` 字节，响应体接在后面写，逐段累加进度；`landing` 提供时同时喂给
/// 启用的摘要（sha1 / sha256），
/// `durable` 时写完 fsync。返回这次写入的字节数，不含留下的 `keep`。`from` 是这条响应体的来处，暂停后据它续传。
///
/// 任务暂停时断开这条连接（已写下的字节留在文件里，不算失败），连接名额一起让出，等到继续再按 `from` 从断点
/// 接着取；服务器不给分段的整文件把已写的清掉从头再写，摘要与已计入的字节一并作废。响应体读完就让出名额，
/// 不等落盘。
///
/// `cap` 是这条响应体最多该有的字节数：
/// - [`StreamCap::Exact`]：整文件为任务声明的大小，分片为区间长度；超出时这一段不写盘、不计进度，
///   放弃写入器、删掉已写的文件，报 [`Error::SizeMismatch`]。
/// - [`StreamCap::Limit`]：大小未知任务的硬上限（[`DownloadTask::size_limit`]）；响应头声明的
///   `Content-Length` 超限时立即拒收，未声明或解压后累计超限时同样中途截断并删掉已写文件，报
///   [`Error::TooLarge`]。
/// - `None` 不截断。
///
/// 读每一段之前先过下载闸（见 [`crate::gate`]），读到即记账；在闸前等着时照样响应取消。
///
/// 取消只在过闸、读下一段响应体与暂停后等着续传时观察；返回任何错误前都先等在途的写完成，半截文件交给调用方
/// 清理时不会与那次写赛跑。
#[allow(clippy::too_many_arguments)]
async fn stream_into(
    resp: Reply,
    from: &mut Resume<'_>,
    path: &Path,
    keep: u64,
    progress: &FileProgress,
    cancel: Option<&CancellationToken>,
    mut landing: Option<&mut Landing<'_>>,
    cap: Option<StreamCap>,
    durable: bool,
) -> Result<u64> {
    check_declared(&resp, cap)?;
    let pause = from.route.pause.clone();
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(keep == 0)
        .open(path)
        .await
        .map_err(|source| io_error(path, source))?;
    if keep > 0 {
        file.set_len(keep)
            .await
            .map_err(|source| io_error(path, source))?;
        file.seek(std::io::SeekFrom::Start(keep))
            .await
            .map_err(|source| io_error(path, source))?;
    }
    let mut writer = BufWriter::with_capacity(WRITE_BUFFER, file);
    let mut written = 0u64;
    let pumped: Result<()> = async {
        let mut resp = resp;
        // 换连接时现建的客户端，跟着续传的那条流活到下一次断开。
        let mut fresh: Option<FreshClient>;
        loop {
            let url = resp.url().as_str().to_owned();
            let remote = resp.remote_addr();
            // 落盘时的 fsync 不占带宽，这条连接只算到响应体读完；暂停断开时也随之下线。
            let reading = progress.open_stream(Carrier::of(&resp, resp.lane));
            // 每条响应各开一个观察窗口；大小未知的不换：剩多少算不出，也就判断不了值不值得换。
            let (start, end) = (from.start, from.end);
            let mut pace = from
                .swap
                .filter(|config| end.is_some() && from.swaps < config.max_stream_swaps)
                .map(|config| {
                    // 零周期会让 interval 直接 panic；配置给 0 时按 1 毫秒采样。
                    let tick = config.tick.max(Duration::from_millis(1));
                    let mut ticker =
                        tokio::time::interval_at(tokio::time::Instant::now() + tick, tick);
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    let judge = StreamPace::new(Instant::now(), written, progress.held());
                    (config, ticker, judge)
                });
            let stop = loop {
                let read = async {
                    until_cancelled(cancel, reading.ticket().admit()).await?;
                    until_cancelled(cancel, resp.chunk()).await
                };
                let paused = async {
                    match &pause {
                        Some(pause) => pause.paused().await,
                        None => std::future::pending().await,
                    }
                };
                let lagging = async {
                    let Some((config, ticker, judge)) = pace.as_mut() else {
                        return std::future::pending().await;
                    };
                    loop {
                        ticker.tick().await;
                        let share = progress.link_share_peak(config.tick, config.share_horizon);
                        let remaining = end
                            .map_or(0, |end| end + 1)
                            .saturating_sub(start.saturating_add(written));
                        if let Some(laggard) = judge.judge(
                            Instant::now(),
                            written,
                            progress.held(),
                            remaining,
                            share,
                            config,
                        ) {
                            return laggard;
                        }
                    }
                };
                let next = tokio::select! {
                    biased;
                    () = paused => break Stop::Pause,
                    laggard = lagging => break Stop::Swap(laggard),
                    next = read => next?,
                };
                match next {
                    Ok(Some(bytes)) => {
                        // 读到就记账，下面截断报错的那一段也算：它同样占了带宽。
                        reading.ticket().charge(bytes.len() as u64);
                        let reached = written + bytes.len() as u64;
                        match cap {
                            Some(StreamCap::Exact(limit)) if reached > limit => {
                                return Err(Error::SizeMismatch {
                                    url: url.clone(),
                                    expected: limit,
                                    actual: reached,
                                });
                            }
                            Some(StreamCap::Limit(limit)) if reached > limit => {
                                return Err(Error::TooLarge {
                                    url: url.clone(),
                                    limit,
                                });
                            }
                            _ => {}
                        }
                        writer
                            .write_all(&bytes)
                            .await
                            .map_err(|source| io_error(path, source))?;
                        if let Some(landing) = &mut landing {
                            landing.update(&bytes);
                        }
                        written = reached;
                        progress.transferred(bytes.len() as u64);
                    }
                    Ok(None) => break Stop::End,
                    Err(source) => {
                        return Err(Error::Request {
                            url: url.clone(),
                            source,
                            remote,
                        });
                    }
                }
            };
            drop(pace);
            let swapped = match stop {
                Stop::End => {
                    // 响应体读完就让出连接名额，落盘不占连接。
                    drop(resp);
                    break;
                }
                Stop::Pause => false,
                Stop::Swap(laggard) => {
                    from.swaps += 1;
                    tracing::info!(
                        file = %path.display(),
                        endpoint = %url,
                        bytes_per_sec = laggard.bytes_per_sec,
                        link_share_bytes_per_sec = laggard.share,
                        offset = start.saturating_add(written),
                        swap = from.swaps,
                        "下载连接慢得离谱，从断点换一条连接接着下"
                    );
                    true
                }
            };
            // 暂停或换连接：断开这条连接，连同名额一起让出，已写下的留在文件里。
            drop(reading);
            drop(resp);
            if from.covered(written) {
                break;
            }
            // 现建的客户端只给续传的那条流用，上一个随它的流一起放下。换连接再建一个：按号换到组内别的客户端可能
            // 又是一条慢的，现建的才确定是新连接。暂停后的续传不是嫌连接慢，照常用组内的。
            fresh = if swapped {
                from.route.fresh_client()
            } else {
                tracing::debug!(file = %path.display(), written, "任务已暂停，断开下载连接");
                None
            };
            let (next, restart) = from.reopen(written, fresh.as_ref(), cancel).await?;
            if restart && swapped {
                // 从头再来已经丢了全部在途字节，再换只会再丢一遍。
                from.swap = None;
            }
            if restart {
                // 服务器不给分段：已写下的作废，整个文件从头再取。
                tracing::info!(file = %path.display(), written, "续传的终点不支持分段，这个文件从头下载");
                check_declared(&next, cap)?;
                restart_file(&mut writer, path).await?;
                written = 0;
                if let Some(landing) = &mut landing {
                    landing.restart();
                }
                progress.reset();
            }
            resp = next;
        }
        flush_all(&mut writer, path).await
    }
    .await;
    if let Err(err) = pumped {
        abandon(writer).await;
        if matches!(err, Error::SizeMismatch { .. } | Error::TooLarge { .. }) {
            remove_if_present(path).await;
        }
        return Err(err);
    }
    if durable {
        sync_to_disk(writer.get_ref(), path).await?;
    }
    Ok(written)
}

/// 一条响应体为什么停下来读。
enum Stop {
    /// 读完了。
    End,
    /// 任务暂停。
    Pause,
    /// 慢得离谱，换一条连接接着下。
    Swap(Laggard),
}

/// 大小未知时的硬上限（[`StreamCap::Limit`]）下，响应头声明的长度已经超出：不读响应体就拒收。
fn check_declared(resp: &reqwest::Response, cap: Option<StreamCap>) -> Result<()> {
    if let Some(StreamCap::Limit(limit)) = cap
        && let Some(declared) = resp.content_length()
        && declared > limit
    {
        return Err(Error::TooLarge {
            url: resp.url().as_str().to_owned(),
            limit,
        });
    }
    Ok(())
}

/// 清空写了一半的文件，写入位置回到开头：续传的终点不给分段，只能从头再写。
async fn restart_file(writer: &mut BufWriter<tokio::fs::File>, path: &Path) -> Result<()> {
    flush_all(writer, path).await?;
    let file = writer.get_mut();
    file.set_len(0)
        .await
        .map_err(|source| io_error(path, source))?;
    file.seek(std::io::SeekFrom::Start(0))
        .await
        .map_err(|source| io_error(path, source))?;
    Ok(())
}

/// 按序号顺序把分片拼接进合并临时文件，同时喂给摘要；`durable` 时写完 fsync。返回合并后的字节数。
async fn concat_parts(
    plan: &ChunkPlan,
    dest: &Path,
    temp: &Path,
    mut landing: Option<&mut Landing<'_>>,
    durable: bool,
) -> Result<u64> {
    let out = tokio::fs::File::create(temp)
        .await
        .map_err(|source| io_error(temp, source))?;
    let mut writer = BufWriter::with_capacity(WRITE_BUFFER, out);
    let mut buf = vec![0u8; WRITE_BUFFER];
    let mut written = 0u64;
    let copied: Result<()> = async {
        for chunk in &plan.chunks {
            let part = part_path(dest, chunk.index);
            let mut input = tokio::fs::File::open(&part)
                .await
                .map_err(|source| io_error(&part, source))?;
            loop {
                let read = input
                    .read(&mut buf)
                    .await
                    .map_err(|source| io_error(&part, source))?;
                if read == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..read])
                    .await
                    .map_err(|source| io_error(temp, source))?;
                if let Some(landing) = &mut landing {
                    landing.update(&buf[..read]);
                }
                written += read as u64;
            }
        }
        flush_all(&mut writer, temp).await
    }
    .await;
    if let Err(err) = copied {
        abandon(writer).await;
        return Err(err);
    }
    if durable {
        sync_to_disk(writer.get_ref(), temp).await?;
    }
    Ok(written)
}

/// 把缓冲写下去并等在途的写完成。tokio 的 File 把最后一次写的错误推迟到 flush 才报，
/// 不 flush 就关闭会把磁盘写满之类的失败吞掉。
async fn flush_all(writer: &mut BufWriter<tokio::fs::File>, path: &Path) -> Result<()> {
    writer
        .flush()
        .await
        .map_err(|source| io_error(path, source))
}

/// fsync：让 rename 之前数据已真正落盘。
async fn sync_to_disk(file: &tokio::fs::File, path: &Path) -> Result<()> {
    file.sync_all()
        .await
        .map_err(|source| io_error(path, source))
}

/// 放弃写了一半的文件：丢掉缓冲里还没写下去的数据，只等在途的那次写结束。
///
/// tokio 的 File 把写交给阻塞线程池，不等它结束就去删文件，删除会与那次写赛跑。
async fn abandon(writer: BufWriter<tokio::fs::File>) {
    let mut file = writer.into_inner();
    // 文件随即被删除或覆盖，在途写成功与否都不改变结果，这里只需要它结束。
    let _ = file.flush().await;
}

/// 分片是否已完整下载：文件存在且尺寸恰等于该分块应有长度。
async fn part_complete(path: &Path, expected: u64) -> bool {
    matches!(tokio::fs::metadata(path).await, Ok(meta) if meta.len() == expected)
}

/// 删除合并临时文件与全部分片（用于损坏后彻底重下）。
async fn cleanup(temp: &Path, parts: &[PathBuf]) {
    let _ = tokio::fs::remove_file(temp).await;
    for part in parts {
        let _ = tokio::fs::remove_file(part).await;
    }
}

/// 把 IO 错误包成携带路径的 crate 错误。
fn io_error(path: &Path, source: std::io::Error) -> Error {
    Error::Base(petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    })
}

/// 在目标路径尾部追加后缀，得到同目录的辅助文件路径（保证 rename 同卷原子）。
fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

/// 合并临时文件的后缀。公开只为让上层用例能拼出这类名字；判断一个名字是不是中间文件用
/// [`is_download_scratch`]，不要自己比后缀。
pub const SCRATCH_TEMP_SUFFIX: &str = concat!(".", petalfall_base::app_slug!(), "-tmp");
/// 分块文件的后缀，后面紧跟分块序号。公开的理由同 [`SCRATCH_TEMP_SUFFIX`]。
pub const SCRATCH_PART_SUFFIX: &str = concat!(".", petalfall_base::app_slug!(), "-part");

/// 合并临时文件路径：`<dest>.petalfall-tmp`。
fn temp_path(dest: &Path) -> PathBuf {
    append_suffix(dest, SCRATCH_TEMP_SUFFIX)
}

/// 分片文件路径：`<dest>.petalfall-partN`（确定性命名，供断点续传定位）。
fn part_path(dest: &Path, index: usize) -> PathBuf {
    append_suffix(dest, &format!("{SCRATCH_PART_SUFFIX}{index}"))
}

/// 文件名是不是下载引擎留在目标旁边的合并临时文件或分块文件。下载把重试用完仍没成、或进程被杀时，
/// 分块文件留在资源包、光影等目录里供下次续传，进程被杀时合并临时文件也可能留下；导出整合包这类按目录
/// 收文件的地方要靠它把它们挑出去。判断与上面的命名放在一处，命名改了判断跟着改，别的 crate 不必知道
/// 后缀长什么样。
pub fn is_download_scratch(file_name: &str) -> bool {
    file_name.ends_with(SCRATCH_TEMP_SUFFIX)
        || file_name
            .rsplit_once(SCRATCH_PART_SUFFIX)
            .is_some_and(|(_, index)| {
                !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 取消后的清理按分块计划推出每个分片：已完成的分片（续传用）与临时文件一并删掉，
    /// 计划之外的同目录文件不受影响。
    #[tokio::test]
    async fn discard_leftovers_removes_temp_and_every_planned_part() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("big.jar");
        let config = DownloadConfig {
            chunk: ChunkConfig {
                enabled: true,
                min_split_size: 10,
                chunk_size: 100,
                max_chunks: 4,
                chunk_concurrency: 2,
                split_below_requests: crate::chunk::SPLIT_BELOW_REQUESTS,
                excluded_hosts: Vec::new(),
            },
            ..DownloadConfig::default()
        };
        let downloader = Downloader::new(reqwest::Client::new(), config);
        let task = DownloadTask::new("http://127.0.0.1/big.jar", &dest).with_size(350);
        // 350 字节按 100 一块切成 4 块：part0..part3。
        tokio::fs::write(temp_path(&dest), b"partial")
            .await
            .unwrap();
        for index in [0usize, 1, 3] {
            tokio::fs::write(part_path(&dest, index), b"chunk")
                .await
                .unwrap();
        }
        let bystander = dir.path().join("other.jar");
        tokio::fs::write(&bystander, b"keep").await.unwrap();

        downloader.discard_leftovers(&task).await;

        assert!(!temp_path(&dest).exists());
        for index in 0..4 {
            assert!(!part_path(&dest, index).exists(), "part{index} 应被清理");
        }
        assert_eq!(tokio::fs::read(&bystander).await.unwrap(), b"keep");
    }

    /// 同一目标的下载一个接一个：排在后面的在前一个落位前一直等着，取消照样能让它马上放弃；
    /// 前一个放手后它才拿得到。
    #[tokio::test]
    async fn downloads_of_the_same_destination_take_turns() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("shared.jar");
        let other = dir.path().join("other.jar");
        let held = lock_dest(&dest, None).await.unwrap();

        let token = CancellationToken::new();
        let waiter = {
            let (dest, token) = (dest.clone(), token.clone());
            tokio::spawn(async move { lock_dest(&dest, Some(&token)).await.map(|_| ()) })
        };
        // 别的目标不受影响。
        drop(lock_dest(&other, None).await.unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!waiter.is_finished(), "前一个还没放手时不该拿到");
        token.cancel();
        let err = waiter.await.unwrap().unwrap_err();
        assert!(err.is_cancelled(), "实际：{err:?}");

        let next = {
            let dest = dest.clone();
            tokio::spawn(async move { lock_dest(&dest, None).await.map(|_| ()) })
        };
        drop(held);
        next.await.unwrap().unwrap();
    }

    /// 已取消的令牌在文件开始前就挡住：不发请求、不建任何文件。
    #[tokio::test]
    async fn run_with_cancelled_token_touches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("never.jar");
        let downloader = Downloader::with_defaults(reqwest::Client::new());
        let task = DownloadTask::new("http://127.0.0.1:9/never.jar", &dest);
        let token = CancellationToken::new();
        token.cancel();

        let err = downloader.run(&task, None, Some(&token)).await.unwrap_err();
        assert!(err.is_cancelled(), "实际：{err:?}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// 完整性判定：大小不符直接判不完整（即便 sha1 对得上，说明没有走到哈希那一步），
    /// 大小对上才看 sha1；只有大小时以大小为准，两者都没有则不认。
    #[tokio::test]
    async fn already_complete_rejects_size_mismatch_before_hashing() {
        const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("abc.bin");
        tokio::fs::write(&dest, b"abc").await.unwrap();
        let downloader = Downloader::with_defaults(reqwest::Client::new());
        let task = |size: Option<u64>, sha1: Option<&str>| {
            let mut task = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest);
            task.size = size;
            task.sha1 = sha1.map(str::to_owned);
            task
        };
        let check = |task: DownloadTask| {
            let downloader = downloader.clone();
            async move { downloader.already_complete(&task).await.unwrap() }
        };

        assert_eq!(check(task(Some(5), Some(ABC_SHA1))).await, None);
        assert_eq!(check(task(Some(2), None)).await, None);
        assert_eq!(check(task(Some(3), Some(ABC_SHA1))).await, Some(3));
        assert_eq!(check(task(None, Some(ABC_SHA1))).await, Some(3));
        assert_eq!(check(task(Some(3), Some(&"0".repeat(40)))).await, None);
        assert_eq!(check(task(Some(3), None)).await, Some(3));
        assert_eq!(check(task(None, None)).await, None);

        let missing = DownloadTask::new("http://127.0.0.1:9/x", dir.path().join("missing.bin"))
            .with_size(3)
            .with_sha1(ABC_SHA1);
        assert_eq!(check(missing).await, None);
    }

    /// sha256 完整性判定：单 sha256、size + sha256、sha1 + sha256 双校验，以及仅设 size_limit 不算完整。
    #[tokio::test]
    async fn already_complete_verifies_sha256_and_both_hashes() {
        const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
        const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("abc.bin");
        tokio::fs::write(&dest, b"abc").await.unwrap();
        let downloader = Downloader::with_defaults(reqwest::Client::new());

        let only_sha256 =
            DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_sha256(ABC_SHA256);
        assert_eq!(
            downloader.already_complete(&only_sha256).await.unwrap(),
            Some(3)
        );

        let wrong_sha256 =
            DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_sha256("0".repeat(64));
        assert_eq!(
            downloader.already_complete(&wrong_sha256).await.unwrap(),
            None
        );

        let size_mismatch = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
            .with_size(5)
            .with_sha256(ABC_SHA256);
        assert_eq!(
            downloader.already_complete(&size_mismatch).await.unwrap(),
            None
        );

        let both_ok = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
            .with_sha1(ABC_SHA1)
            .with_sha256(ABC_SHA256);
        assert_eq!(
            downloader.already_complete(&both_ok).await.unwrap(),
            Some(3)
        );

        let sha1_bad = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
            .with_sha1("0".repeat(40))
            .with_sha256(ABC_SHA256);
        assert_eq!(downloader.already_complete(&sha1_bad).await.unwrap(), None);

        let sha256_bad = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
            .with_sha1(ABC_SHA1)
            .with_sha256("f".repeat(64));
        assert_eq!(
            downloader.already_complete(&sha256_bad).await.unwrap(),
            None
        );

        // MD5("abc")
        let only_md5 = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest)
            .with_md5("900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            downloader.already_complete(&only_md5).await.unwrap(),
            Some(3)
        );
        let md5_bad =
            DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_md5("0".repeat(32));
        assert_eq!(downloader.already_complete(&md5_bad).await.unwrap(), None);

        let only_limit = DownloadTask::new("http://127.0.0.1:9/abc.bin", &dest).with_size_limit(10);
        assert_eq!(
            downloader.already_complete(&only_limit).await.unwrap(),
            None
        );
    }

    #[test]
    fn landing_verifies_sha1_and_sha256_together() {
        const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
        const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

        let plain = DownloadTask::new("http://127.0.0.1/a", "a");
        assert!(Landing::for_task(&plain).durable());

        let with_sha256 = DownloadTask::new("http://127.0.0.1/a", "a").with_sha256(ABC_SHA256);
        let mut landing = Landing::for_task(&with_sha256);
        assert!(!landing.durable());
        landing.update(b"a");
        landing.update(b"bc");
        landing.verify().unwrap();

        let both = DownloadTask::new("http://127.0.0.1/a", "a")
            .with_sha1(ABC_SHA1)
            .with_sha256("0".repeat(64));
        let mut landing = Landing::for_task(&both);
        landing.update(b"abc");
        match landing.verify() {
            Err(petalfall_base::Error::HashMismatch { algorithm, .. }) => {
                assert_eq!(algorithm, "SHA-256");
            }
            other => panic!("sha1 通过但 sha256 不符时应报 SHA-256 校验失败：{other:?}"),
        }

        let with_md5 = DownloadTask::new("http://127.0.0.1/a", "a").with_md5("0".repeat(32));
        let mut landing = Landing::for_task(&with_md5);
        assert!(!landing.durable());
        landing.update(b"abc");
        match landing.verify() {
            Err(petalfall_base::Error::HashMismatch { algorithm, .. }) => {
                assert_eq!(algorithm, "MD5");
            }
            other => panic!("md5 不符时应报 MD5 校验失败：{other:?}"),
        }
    }

    fn split_config() -> ChunkConfig {
        ChunkConfig {
            enabled: true,
            min_split_size: 1024,
            ..ChunkConfig::default()
        }
    }

    #[test]
    fn chunking_requires_known_size_at_or_above_threshold() {
        let config = split_config();
        let url = "https://edge.forgecdn.net/files/1/2/big.jar";
        assert_eq!(transfer_for(&config, url, None), Transfer::Whole);
        // 差 1 字节到阈值不切；恰好达到阈值就切。
        assert_eq!(transfer_for(&config, url, Some(1023)), Transfer::Whole);
        assert_eq!(
            transfer_for(&config, url, Some(1024)),
            Transfer::Chunked { total: 1024 }
        );
    }

    #[test]
    fn chunking_respects_switch_and_host_exclusion() {
        let disabled = ChunkConfig {
            enabled: false,
            ..split_config()
        };
        assert_eq!(
            transfer_for(&disabled, "https://cdn.modrinth.com/a.jar", Some(1 << 20)),
            Transfer::Whole
        );

        let excluded = ChunkConfig {
            excluded_hosts: vec!["edge.forgecdn.net".into()],
            ..split_config()
        };
        assert_eq!(
            transfer_for(&excluded, "https://edge.forgecdn.net/b.jar", Some(1 << 20)),
            Transfer::Whole
        );
        assert_eq!(
            transfer_for(&excluded, "https://cdn.modrinth.com/a.jar", Some(1 << 20)),
            Transfer::Chunked { total: 1 << 20 }
        );
    }

    #[test]
    fn same_node_compares_scheme_host_and_port_only() {
        let node = "https://bmclapi1.sakura.sld.tw/maven/a.jar?s=first&e=100";
        assert!(
            same_node(
                node,
                "https://bmclapi1.sakura.sld.tw/maven/a.jar?s=second&e=200"
            ),
            "重签的地址仍是同一个节点"
        );
        assert!(
            same_node(node, "https://bmclapi1.sakura.sld.tw:443/other/b.jar"),
            "默认端口写不写都一样，路径不同也是同一个节点"
        );
        assert!(!same_node(
            node,
            "https://bmclapi3.hurtmc.com/maven/a.jar?s=first&e=100"
        ));
        assert!(!same_node(
            node,
            "https://bmclapi1.sakura.sld.tw:4000/maven/a.jar"
        ));
        assert!(!same_node(
            node,
            "http://bmclapi1.sakura.sld.tw/maven/a.jar"
        ));
        assert!(same_node("not a url", "not a url"), "解析不了时逐字比");
        assert!(!same_node("not a url", "not a url?s=2"));
    }

    #[test]
    fn part_and_temp_paths_are_siblings_of_dest() {
        let dest = Path::new("C:/data/lib.jar");
        assert_eq!(
            temp_path(dest),
            PathBuf::from("C:/data/lib.jar.petalfall-tmp")
        );
        assert_eq!(
            part_path(dest, 3),
            PathBuf::from("C:/data/lib.jar.petalfall-part3")
        );
    }

    /// 磁盘写满的那次失败不被后面连不上的源盖掉；别的失败照旧报最近的一个。
    #[test]
    fn a_full_disk_is_not_hidden_by_the_sources_tried_after_it() {
        let io = |kind: std::io::ErrorKind| io_error(Path::new("C:/mc/a.ogg"), kind.into());
        let refused = || Error::Status {
            url: "https://resources.download.minecraft.net/00/0".to_owned(),
            status: 503,
        };

        let kept = telling_failure(Some(io(std::io::ErrorKind::StorageFull)), refused());
        assert!(kept.is_storage_full(), "实际：{kept:?}");
        let while_chunking = Error::ChunkedFallbackFailed {
            url: "https://bmclapi2.bangbang93.com/assets/00/0".to_owned(),
            chunked: Box::new(io(std::io::ErrorKind::StorageFull)),
            fallback: Box::new(refused()),
        };
        assert!(!while_chunking.is_source_fault());
        assert!(telling_failure(Some(while_chunking), refused()).is_storage_full());

        for previous in [None, Some(io(std::io::ErrorKind::PermissionDenied))] {
            let latest = telling_failure(previous, refused());
            assert_eq!(latest.http_status(), Some(503));
            assert!(latest.is_source_fault());
        }
    }

    /// 上层（导出整合包）靠它认出引擎留在目标旁边的中间文件：命名函数写出的名字都要认，
    /// 正常文件和只是长得像的名字都不能认，否则导出会漏掉用户自己的文件。
    #[test]
    fn download_scratch_matches_exactly_the_names_the_engine_writes() {
        let dest = Path::new("C:/data/Foo.zip");
        let name = |path: PathBuf| path.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(is_download_scratch(&name(temp_path(dest))));
        for index in [0usize, 1, 37, usize::MAX] {
            assert!(
                is_download_scratch(&name(part_path(dest, index))),
                "part{index}"
            );
        }
        for kept in [
            "Foo.zip".to_owned(),
            format!("Foo.zip{SCRATCH_PART_SUFFIX}x"),
            format!("Foo.zip{SCRATCH_PART_SUFFIX}"),
            format!("Foo.zip{SCRATCH_PART_SUFFIX}1x"),
            format!("Foo.zip{SCRATCH_TEMP_SUFFIX}.zip"),
        ] {
            assert!(!is_download_scratch(&kept), "{kept}");
        }
    }
}
