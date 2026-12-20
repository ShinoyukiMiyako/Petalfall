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
use petalfall_base::http::{ClientLanes, HttpConfig};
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

mod chunks;
mod routing;
mod sources;
mod stream;

#[allow(unused_imports)]
use self::chunks::*;
pub use self::routing::credentialed_get;
#[allow(unused_imports)]
use self::routing::*;
#[allow(unused_imports)]
use self::sources::*;
#[allow(unused_imports)]
use self::stream::*;

// 子模块沿用原下载引擎的日志目标，保留已有的按模块过滤规则。
const ENGINE_TARGET: &str = module_path!();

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
    clients: ClientLanes,
    /// 不自动跟随跳转的客户端，带凭据的任务全靠它们发请求；没装时带凭据的任务直接报错。
    manual_clients: Option<ClientLanes>,
    /// 带主机策略（`allow_lan = false`）时轮流用的受守卫客户端；未显式装入时按 `guarded_http` 惰性构建一个。
    guarded_public: Arc<OnceLock<ClientLanes>>,
    /// 带主机策略（`allow_lan = true`）时轮流用的受守卫客户端；未显式装入时按 `guarded_http` 惰性构建一个。
    guarded_lan: Arc<OnceLock<ClientLanes>>,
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
            clients: [client].into(),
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
        self.manual_clients = Some([client].into());
        self
    }

    /// 装入两组受守卫客户端（`public` 拒绝局域网解析结果，`lan` 放行局域网）与构建它们所用的
    /// [`HttpConfig`]：与外部共用各通道的连接池，并按配置判定代理兜底行为。客户端应由
    /// [`petalfall_base::http::build_guarded_client_with`] 构建，两组都不能为空；请求按名额的号在组内选客户端，
    /// 要一组而不是一个的原因见 [`with_lanes`](Self::with_lanes)。
    pub fn with_guarded(
        mut self,
        http: Arc<HttpConfig>,
        public: impl Into<ClientLanes>,
        lan: impl Into<ClientLanes>,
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
        clients: impl Into<ClientLanes>,
        manual: impl Into<ClientLanes>,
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

/// 删除合并临时文件与全部分片（用于损坏后彻底重下）。
async fn cleanup(temp: &Path, parts: &[PathBuf]) {
    let _ = tokio::fs::remove_file(temp).await;
    for part in parts {
        let _ = tokio::fs::remove_file(part).await;
    }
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
mod tests;
