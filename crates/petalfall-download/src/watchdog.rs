//! 吞吐看门狗：大文件下载中途变慢时，判定当前下载终点不值得再等。
//!
//! HTTP 客户端只有连接超时与读间隔超时，一个每秒只吐几 KB 的终点永远触发不了它们，一个几十 MB
//! 的文件能被拖上几个小时。BMCLAPI 这类分发入口每次请求都会跳到不同的节点，换一个节点往往立刻
//! 恢复正常速度，所以值得盯着吞吐：最近一个窗口的平均速度低于阈值就放弃当前终点，由引擎向原地址
//! 重新要一个终点接着续传。
//!
//! 换不出终点时文件级不盯：后面已没有源可换、终点又与原地址同一个节点（原地址直接送数据、不跳转）时，
//! 重新要到的还是这个节点，引擎这次传输不武装看门狗。慢的可能只是那一条连接：这时由读响应体的循环按
//! [`StreamPace`] 盯每条响应流，慢得离谱就丢下这条连接、从断点用现建的客户端另起一条接着下，已写下的字节不丢
//! （见 `Downloader::with_fresh_clients`）。
//!
//! 低于阈值不一定是终点的错：一批几十个文件同时下时，带宽被大家分走，每个文件分到的速度都可能
//! 低于阈值。这时放弃终点只会白丢在途分片，还把正常的主机记成故障，最后全落到恰恰更慢的源上。
//! 所以 `LinkMeter` 记下整条链路的总字节与各传输占着的连接，判慢前先分清这笔账算谁的（见 `Tally::blame`）。
//!
//! 慢也可能是落樱自己限速限出来的：窗口里有读取在下载闸前等过（[`crate::gate`]），这个窗口就不判慢。
//! 限速占满时总速率本来就到不了链路下限，各条的份额也由闸上的排队而不是链路决定，哪一条都算不到终点头上。
//! 本文件一路也没在读、又有请求在排队等连接名额的窗口同样不判：那时等的是落樱自己的名额。只看本文件自己排没
//! 排队，别的文件在排队不算：占着名额的连接一个字节都收不到时，排队的再多也不是限速造成的。
//!
//! 只盯声明大小超过 [`WATCHDOG_MIN_FILE_SIZE`] 的文件：小文件一个往返就下完了，窗口都攒不满，
//! 判慢只会白白多发请求。大小未知的文件同样不盯，因为无法排除它是小文件。

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::progress::FileProgress;

/// 只看声明大小严格大于这个值的文件。
pub const WATCHDOG_MIN_FILE_SIZE: u64 = 1 << 20;

/// 单条传输的判慢阈值，字节/秒。取得很低：独占线路时正常速度比它快两个数量级，低于它说明终点几乎
/// 不在送数据，宁可漏判也不误伤只是偏慢的终点（误判的代价是丢掉在途分片重下）。并发分摊时单条低于它
/// 很常见，所以它只是判慢的必要条件，见 [`LINK_FLOOR_BYTES_PER_SEC`]。
pub const SLOW_BYTES_PER_SEC: u64 = 32 * 1024;

/// 总速率低于它才算链路确实带不动，字节/秒（约 1 Mbit/s）。默认 64 并发时总速率约 2 MiB/s 就会把
/// 每条摊到单条阈值以下，这里取得比那低一个数量级：带宽被摊薄是常态，只有总量也见底才值得折腾。
pub const LINK_FLOOR_BYTES_PER_SEC: u64 = 128 * 1024;

/// 平均速度的观察窗口。足够长，抹平 TCP 慢启动与偶发的几秒卡顿；又远短于读间隔超时之后
/// 那种分钟级的拖延。
pub const SLOW_WINDOW: Duration = Duration::from_secs(15);

/// 采样间隔。
pub const WATCHDOG_TICK: Duration = Duration::from_secs(1);

/// 每个源、每次尝试最多换几次终点。再换不好多半是源整体慢，交给换源。
pub const MAX_ENDPOINT_SWITCHES: u32 = 2;

/// 吞吐看门狗的参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogConfig {
    /// 总开关。
    pub enabled: bool,
    /// 只看声明大小严格大于它的文件。
    pub min_file_size: u64,
    /// 窗口平均速度严格低于它才可能判慢，字节/秒。
    pub min_bytes_per_sec: u64,
    /// 总速率严格低于它算链路确实带不动，字节/秒。
    pub link_floor_bytes_per_sec: u64,
    /// 平均速度的观察窗口；一个终点被观察满一个窗口之前永不判慢。
    pub window: Duration,
    /// 采样间隔。
    pub tick: Duration,
    /// 每个源、每次尝试最多换几次终点。
    pub max_endpoint_switches: u32,
    /// 单条响应流换连接：照现在的速度这么久内能读完的不换，换一次的握手与慢启动不值。
    pub stream_finish_within: Duration,
    /// 单条响应流最多换几次连接，用完照旧读到底。
    pub max_stream_swaps: u32,
    /// 线路每条连接分到的速度取最近这么久里的峰值。
    pub share_horizon: Duration,
}

/// 见 [`WatchdogConfig::stream_finish_within`]。
pub const STREAM_FINISH_WITHIN: Duration = Duration::from_secs(5);

/// 见 [`WatchdogConfig::max_stream_swaps`]。每次换的都是现建的连接，连着几次都落到慢连接上的机会随次数很快变小，
/// 次数给得宽些。
pub const MAX_STREAM_SWAPS: u32 = 8;

/// 见 [`WatchdogConfig::share_horizon`]。
pub const SHARE_HORIZON: Duration = Duration::from_secs(180);

/// 每条连接分到的速度抹平几个采样。
const SHARE_SMOOTHING: usize = 3;

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_file_size: WATCHDOG_MIN_FILE_SIZE,
            min_bytes_per_sec: SLOW_BYTES_PER_SEC,
            link_floor_bytes_per_sec: LINK_FLOOR_BYTES_PER_SEC,
            window: SLOW_WINDOW,
            tick: WATCHDOG_TICK,
            max_endpoint_switches: MAX_ENDPOINT_SWITCHES,
            stream_finish_within: STREAM_FINISH_WITHIN,
            max_stream_swaps: MAX_STREAM_SWAPS,
            share_horizon: SHARE_HORIZON,
        }
    }
}

impl WatchdogConfig {
    /// 这个声明大小的文件要不要盯。大小未知不盯：无法排除它是小文件。
    pub fn applies_to(&self, size: Option<u64>) -> bool {
        self.enabled && size.is_some_and(|size| size > self.min_file_size)
    }
}

/// 判慢这笔账算谁的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlowCause {
    /// 问题在这个终点：总速率正常而它连份额的一半都不到，或者根本没有别的传输可比。
    Endpoint,
    /// 总速率见了底：可能是链路，也可能是这批都在用的源，分不清，不记主机的账。
    Link,
}

/// 发请求的客户端在哪一组：各组的序号都从 0 起，不分组会把两组里同一序号的客户端认成一条连接。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LaneGroup {
    /// 普通下载用的共享客户端。
    Shared,
    /// 带凭据的下载用的不跳转客户端。
    Credentialed,
    /// 带主机策略、拒绝局域网地址的受守卫客户端。
    GuardedPublic,
    /// 带主机策略、放行局域网地址的受守卫客户端。
    GuardedLan,
    /// 换慢连接时现建、只给一条响应流用的客户端，见 `Downloader::with_fresh_clients`。每个都有自己的连接池，
    /// 不与哪一组的哪一个客户端共用连接。
    Fresh,
}

/// 发请求的是哪个客户端。下载引擎每个请求按名额的号在组内选客户端，换慢连接的那个请求用现建的，每个客户端有
/// 自己的连接池，见 `Downloader::with_lanes` 与 `Downloader::with_fresh_clients`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Lane {
    pub(crate) group: LaneGroup,
    /// 组内第几个；现建的客户端是进程里建出来的序号，各不相同。
    pub(crate) index: usize,
}

impl Lane {
    /// 给一个现建的客户端编号。
    pub(crate) fn fresh() -> Self {
        static BUILT: AtomicUsize = AtomicUsize::new(0);
        Self {
            group: LaneGroup::Fresh,
            index: BUILT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

/// 一条 HTTP/2 连接：哪个客户端连的哪个源站。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Connection {
    pub(crate) lane: Lane,
    /// 协议、主机与端口。
    pub(crate) origin: String,
}

/// 一条响应体走在哪条连接上，算份额用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Carrier {
    /// 独占一条连接：HTTP/1.1 的连接同一时刻只答一个请求。
    Dedicated,
    /// HTTP/2 连接，可能与别的传输多路共用。
    Multiplexed(Connection),
}

impl Carrier {
    /// `response` 的响应体走在哪条连接上；`lane` 是发出这个请求的客户端。
    ///
    /// 连接池不报告连接数，这里按它的建连规则推：hyper-util 的连接池以协议加主机端口为键，对 HTTP/2
    /// 同一时刻只让一条连接在建，建好后这个键上的请求都在它上面多路复用；HTTP/1.1 则每个在途请求各占
    /// 一条。所以 HTTP/2 的响应由「哪个客户端」加「哪个源站」认出连接。跟随跳转时真正送数据的是最后
    /// 一跳，取响应自己的地址。
    pub(crate) fn of(response: &reqwest::Response, lane: Lane) -> Self {
        if response.version() == reqwest::Version::HTTP_2 {
            Carrier::Multiplexed(Connection {
                lane,
                origin: response.url().origin().ascii_serialization(),
            })
        } else {
            Carrier::Dedicated
        }
    }
}

/// 一个文件此刻在链路上占的连接。份额按 TCP 连接分：拥塞控制是在连接之间分带宽的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Occupancy {
    /// 本文件在读的响应体条数。
    pub(crate) streams: u64,
    /// 只有本文件在用的连接数。
    ///
    /// 与别的传输多路共用的 HTTP/2 连接一份也不算：同一条连接上几路怎么分带宽由服务端调度，协议不要求
    /// 平分。RFC 9218 建议同一紧急度的非增量响应一个接一个发，不带优先级信号的请求默认就是这一级；
    /// 排在后面的那一路可能整个窗口一个字节都拿不到，终点却一直在满速给同一条连接上的别人送数据。
    /// 只跑着本文件自己几路的连接整条归它，按一条算。
    pub(crate) own: u64,
    /// 整条链路的连接数：独占的一路一条，HTTP/2 连接不论跑着几路都只算一条。
    pub(crate) link: u64,
}

/// 整条下载链路的吞吐计量。所有传输共用一份，不起后台任务：每个看门狗按自己的窗口采样，
/// 总速率与本传输的速度就落在同一段时间上。
///
/// 几个引擎共用一份计量时，连接按客户端在组内的序号认：门面给每批引擎装的是同一组客户端。
#[derive(Debug, Default)]
pub(crate) struct LinkMeter {
    wire: AtomicU64,
    /// 发给下一个文件的编号：共用连接上的几路靠它分清是谁的。
    next_file: AtomicU64,
    riders: Mutex<Riders>,
    share: Mutex<ShareMeter>,
}

/// 线路上每条在读的连接分到的速度：总速率除以在读的连接数，按采样间隔取样，抹平几个采样后记下，供取最近一段
/// 时间里的峰值。取峰值而不取当前值：一批快下完时大家都在拖尾，当前值本身就被拖慢的连接拉低了。
#[derive(Debug, Default)]
pub(crate) struct ShareMeter {
    last: Option<(Instant, u64)>,
    recent: VecDeque<u64>,
    smoothed: VecDeque<(Instant, u64)>,
}

impl ShareMeter {
    /// 到 `now` 为止线路读到 `wire` 字节、此刻 `conns` 条连接在读；距上一个采样不足 `every` 时不记。
    pub(crate) fn record(&mut self, now: Instant, wire: u64, conns: u64, every: Duration) {
        let Some((at, bytes)) = self.last else {
            self.last = Some((now, wire));
            return;
        };
        let elapsed = now.saturating_duration_since(at);
        if elapsed < every || elapsed.is_zero() {
            return;
        }
        self.last = Some((now, wire));
        // 没人在读的那段不算份额：总速率为零不说明线路慢。
        if conns == 0 {
            self.recent.clear();
            return;
        }
        let rate = u128::from(wire.saturating_sub(bytes)) * 1_000_000_000 / elapsed.as_nanos();
        let per = u64::try_from(rate / u128::from(conns)).unwrap_or(u64::MAX);
        self.recent.push_back(per);
        if self.recent.len() > SHARE_SMOOTHING {
            self.recent.pop_front();
        }
        let sum: u128 = self.recent.iter().map(|&rate| u128::from(rate)).sum();
        let smooth = u64::try_from(sum / self.recent.len() as u128).unwrap_or(u64::MAX);
        self.smoothed.push_back((now, smooth));
    }

    /// 最近 `horizon` 里抹平后的峰值，字节/秒；还没有采样时为 `None`。
    pub(crate) fn peak(&mut self, now: Instant, horizon: Duration) -> Option<u64> {
        if let Some(cutoff) = now.checked_sub(horizon) {
            while self.smoothed.front().is_some_and(|(at, _)| *at < cutoff) {
                self.smoothed.pop_front();
            }
        }
        self.smoothed.iter().map(|(_, rate)| *rate).max()
    }
}

/// 此刻在读的响应体占着哪些连接，按文件编号记路数。只留在读的：读完最后一路即移除。
#[derive(Debug, Default)]
struct Riders {
    dedicated: HashMap<u64, u64>,
    multiplexed: HashMap<Connection, HashMap<u64, u64>>,
}

impl LinkMeter {
    /// 网络上读到 `n` 字节。
    pub(crate) fn transferred(&self, n: u64) {
        self.wire.fetch_add(n, Ordering::Relaxed);
    }

    /// 迄今读到的原始字节，只增不减。
    pub(crate) fn wire_bytes(&self) -> u64 {
        self.wire.load(Ordering::Relaxed)
    }

    /// 给一个新文件发编号。
    pub(crate) fn enroll(&self) -> u64 {
        self.next_file.fetch_add(1, Ordering::Relaxed)
    }

    /// 文件 `file` 开始在 `carrier` 上读一条响应体。
    pub(crate) fn stream_opened(&self, file: u64, carrier: &Carrier) {
        let mut riders = self.riders();
        let counts = match carrier {
            Carrier::Dedicated => &mut riders.dedicated,
            Carrier::Multiplexed(connection) => {
                riders.multiplexed.entry(connection.clone()).or_default()
            }
        };
        *counts.entry(file).or_default() += 1;
    }

    /// 文件 `file` 在 `carrier` 上读完或放弃了一条响应体。
    pub(crate) fn stream_closed(&self, file: u64, carrier: &Carrier) {
        let mut riders = self.riders();
        match carrier {
            Carrier::Dedicated => alight(&mut riders.dedicated, file),
            Carrier::Multiplexed(connection) => {
                let Some(files) = riders.multiplexed.get_mut(connection) else {
                    unreachable!("先上车才有守卫，下车时连接一定在表里");
                };
                alight(files, file);
                if files.is_empty() {
                    riders.multiplexed.remove(connection);
                }
            }
        }
    }

    /// 文件 `file` 此刻占着的连接，与整条链路的连接数。
    pub(crate) fn occupancy(&self, file: u64) -> Occupancy {
        let riders = self.riders();
        let mut seen = Occupancy {
            streams: 0,
            own: 0,
            link: riders.dedicated.values().sum::<u64>() + riders.multiplexed.len() as u64,
        };
        if let Some(&streams) = riders.dedicated.get(&file) {
            seen.streams += streams;
            seen.own += streams;
        }
        for files in riders.multiplexed.values() {
            if let Some(&streams) = files.get(&file) {
                seen.streams += streams;
                if files.len() == 1 {
                    seen.own += 1;
                }
            }
        }
        seen
    }

    /// 线路最近 `horizon` 里每条连接分到的速度峰值，顺手按 `every` 采一个样；见 [`ShareMeter`]。
    pub(crate) fn share_peak(&self, every: Duration, horizon: Duration) -> Option<u64> {
        let conns = {
            let riders = self.riders();
            riders.dedicated.values().sum::<u64>() + riders.multiplexed.len() as u64
        };
        let now = Instant::now();
        let mut share = self.share.lock().unwrap_or_else(PoisonError::into_inner);
        share.record(now, self.wire_bytes(), conns, every);
        share.peak(now, horizon)
    }

    fn riders(&self) -> MutexGuard<'_, Riders> {
        // 表里只有计数，持锁的人中途 panic 也不会留下拼了一半的结构。
        self.riders.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 文件 `file` 在这里少读一路，读完最后一路就把它移出去。
fn alight(counts: &mut HashMap<u64, u64>, file: u64) {
    let Entry::Occupied(mut riding) = counts.entry(file) else {
        unreachable!("先上车才有守卫，下车时文件一定在表里");
    };
    *riding.get_mut() -= 1;
    if *riding.get() == 0 {
        riding.remove();
    }
}

/// 一次判慢的结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Slow {
    /// 判慢那一刻测得的窗口平均速度，字节/秒。
    pub(crate) bytes_per_sec: u64,
    pub(crate) cause: SlowCause,
}

/// 采样累计值，字段都只增不减，两次采样相减即得这段时间内的增量。
///
/// 连接数按采样累加而不取当前值：别的文件在窗口后半段刚下完时，当前连接数已经掉下去了，总速率
/// 却还算着它们的字节，这样算出的份额会虚高，把还在跑的传输误判成掉队。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Tally {
    /// 本传输读到的字节。
    own: u64,
    /// 整条链路读到的字节。
    link: u64,
    /// 只有本传输在用的连接数之和，见 [`Occupancy::own`]。
    own_conns: u64,
    /// 整条链路的连接数之和，见 [`Occupancy::link`]。
    link_conns: u64,
    /// 下载闸前有读取在等的时长（见 [`crate::gate::DownloadGate::held`]），加上本传输一路也没在读、又有请求在
    /// 排队等连接名额的时长，纳秒。
    held: u64,
}

impl Tally {
    fn since(&self, anchor: &Tally) -> Tally {
        Tally {
            own: self.own.saturating_sub(anchor.own),
            link: self.link.saturating_sub(anchor.link),
            own_conns: self.own_conns.saturating_sub(anchor.own_conns),
            link_conns: self.link_conns.saturating_sub(anchor.link_conns),
            held: self.held.saturating_sub(anchor.held),
        }
    }

    /// 本传输已低于单条阈值时，这笔账算谁的；`None` 是带宽被大家分走了，谁的账都不算。
    ///
    /// 份额按连接数分而不按文件数分：TCP 公平的单位是连接，开八条连接的大文件会挤掉单连接的小文件，
    /// 按文件数算，1 到 4 MiB 的单连接文件在大文件旁边永远拿不到「文件数份额」的一半，又成了误判。
    /// 连接也不按路数算：HTTP/2 下几路共用一条 TCP 连接，链路上的份额是按连接分的，一条连接上的几路
    /// 再怎么分由服务端定。本传输独占几条连接就该分几份；它的几路全挤在与别人共用的连接上时份额为零，
    /// 份额判定不到它头上，只剩总速率见底这一条。
    fn blame(&self, elapsed: Duration, link_floor: u64) -> Option<SlowCause> {
        // 窗口里只有它自己：没有可比的对象，只能按它自己判。
        if self.link_conns <= self.own_conns {
            return Some(SlowCause::Endpoint);
        }
        // 总量见底时先算链路的账：这种线路上各条的份额抖得厉害，谁落后都说明不了主机的好坏。
        if below_rate(self.link, elapsed, link_floor) {
            return Some(SlowCause::Link);
        }
        // 用乘法比较而不先除出份额：整除取整会把恰好等于一半的情形算成「不到一半」。
        let entitled = u128::from(self.link) * u128::from(self.own_conns);
        (2 * u128::from(self.own) * u128::from(self.link_conns) < entitled)
            .then_some(SlowCause::Endpoint)
    }
}

/// `elapsed` 内读到 `bytes` 字节的平均速度是否严格低于 `rate`。
///
/// 用乘法比较而不先除出速度：整除取整会让恰好等于阈值的速度在某些时长下被截成「低于」。
fn below_rate(bytes: u64, elapsed: Duration, rate: u64) -> bool {
    u128::from(bytes) * 1_000_000_000 < u128::from(rate) * elapsed.as_nanos()
}

/// 一个采样点：时刻与那一刻为止的累计读数。
#[derive(Debug, Clone, Copy)]
struct Sample {
    at: Instant,
    tally: Tally,
}

/// 滑动窗口内的吞吐测算。纯计算，不读时钟：时刻都由调用方传入，便于逐点验证判定边界。
///
/// 累计读数从构造那一刻的 0 起算，调用方负责扣掉武装前已有的量。
#[derive(Debug)]
pub(crate) struct ThroughputWindow {
    window: Duration,
    samples: VecDeque<Sample>,
}

impl ThroughputWindow {
    /// 从 `started` 开始观察，窗口长度 `window`。
    pub(crate) fn new(started: Instant, window: Duration) -> Self {
        Self {
            window,
            samples: VecDeque::from([Sample {
                at: started,
                tally: Tally::default(),
            }]),
        }
    }

    /// 记一个样本，并丢掉不再可能成为窗口起点的旧样本：只留不晚于 `now - window` 的最新那一个。
    pub(crate) fn record(&mut self, now: Instant, tally: Tally) {
        self.samples.push_back(Sample { at: now, tally });
        let Some(cutoff) = now.checked_sub(self.window) else {
            return;
        };
        while self.samples.len() >= 2 && self.samples[1].at <= cutoff {
            self.samples.pop_front();
        }
    }

    /// 窗口起点（不晚于 `now - window` 的最新样本）到最新样本之间的增量与经过时长；
    /// 还没观察满一个窗口时为 `None`。
    fn span(&self, now: Instant) -> Option<(Tally, Duration)> {
        let cutoff = now.checked_sub(self.window)?;
        let anchor = self
            .samples
            .iter()
            .rev()
            .find(|sample| sample.at <= cutoff)?;
        let latest = self.samples.back()?;
        Some((
            latest.tally.since(&anchor.tally),
            now.saturating_duration_since(anchor.at),
        ))
    }

    /// 观察满一个窗口且本传输的窗口平均速度严格低于 `min_bytes_per_sec` 时为真。
    pub(crate) fn stalled(&self, now: Instant, min_bytes_per_sec: u64) -> bool {
        self.span(now)
            .is_some_and(|(seen, elapsed)| below_rate(seen.own, elapsed, min_bytes_per_sec))
    }

    /// 观察满一个窗口后的判定：本传输低于单条阈值，窗口里没有读取在下载闸前等过，且账能算到谁头上才判慢。
    pub(crate) fn verdict(&self, now: Instant, config: &WatchdogConfig) -> Option<Slow> {
        if !self.stalled(now, config.min_bytes_per_sec) {
            return None;
        }
        let (seen, elapsed) = self.span(now)?;
        if seen.held > 0 {
            return None;
        }
        let cause = seen.blame(elapsed, config.link_floor_bytes_per_sec)?;
        Some(Slow {
            bytes_per_sec: self.bytes_per_sec(now)?,
            cause,
        })
    }

    /// 本传输的窗口平均速度，字节/秒（向下取整）；还没观察满一个窗口时为 `None`。
    /// 只用于日志与错误信息。
    pub(crate) fn bytes_per_sec(&self, now: Instant) -> Option<u64> {
        let (seen, elapsed) = self.span(now)?;
        let nanos = elapsed.as_nanos().max(1);
        Some(u64::try_from(u128::from(seen.own) * 1_000_000_000 / nanos).unwrap_or(u64::MAX))
    }
}

/// 单条响应流换连接的判定。文件级看门狗没武装时由读响应体的循环每个采样间隔问一次：这条流最近一个窗口慢得
/// 离谱、线路又不是人人都慢，就丢下这条连接从断点另起一条。纯计算，时刻由调用方传入。
#[derive(Debug)]
pub(crate) struct StreamPace {
    /// 时刻、这条流已读到的字节、[`FileProgress::held`] 的读数。
    samples: VecDeque<(Instant, u64, Duration)>,
}

/// 一次换连接的判定结论，记日志用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Laggard {
    /// 这条流窗口内的平均速度，字节/秒。
    pub(crate) bytes_per_sec: u64,
    /// 线路每条连接分到的速度峰值，字节/秒。
    pub(crate) share: u64,
}

impl StreamPace {
    /// 从 `started` 起观察，那一刻已读 `read` 字节、闸前与暂停累计 `held`。
    pub(crate) fn new(started: Instant, read: u64, held: Duration) -> Self {
        Self {
            samples: VecDeque::from([(started, read, held)]),
        }
    }

    /// 记一个样本并判定：观察满一个窗口，窗口内没在闸前等过也没暂停过，平均速度低于单条阈值且不到线路份额
    /// 峰值 `share` 的一半，照这个速度 `remaining` 字节也读不完于 [`WatchdogConfig::stream_finish_within`]，才换。
    /// `share` 为 `None`（线路还没有份额可比）时不换：分不清是不是整条线路都慢。
    pub(crate) fn judge(
        &mut self,
        now: Instant,
        read: u64,
        held: Duration,
        remaining: u64,
        share: Option<u64>,
        config: &WatchdogConfig,
    ) -> Option<Laggard> {
        self.samples.push_back((now, read, held));
        let cutoff = now.checked_sub(config.window)?;
        while self.samples.len() >= 2 && self.samples[1].0 <= cutoff {
            self.samples.pop_front();
        }
        let &(at, from, held_from) = self.samples.front()?;
        if at > cutoff || held > held_from {
            return None;
        }
        let elapsed = now.saturating_duration_since(at);
        let got = read.saturating_sub(from);
        if !below_rate(got, elapsed, config.min_bytes_per_sec) {
            return None;
        }
        let share = share?;
        if u128::from(got) * 2 * 1_000_000_000 >= u128::from(share) * elapsed.as_nanos() {
            return None;
        }
        let bytes_per_sec =
            u64::try_from(u128::from(got) * 1_000_000_000 / elapsed.as_nanos().max(1))
                .unwrap_or(u64::MAX);
        let finish = u128::from(bytes_per_sec) * config.stream_finish_within.as_nanos();
        if u128::from(remaining) * 1_000_000_000 <= finish {
            return None;
        }
        Some(Laggard {
            bytes_per_sec,
            share,
        })
    }
}

/// 一个终点上武装着的看门狗。
///
/// 网络操作改用 [`token`](Self::token) 观察取消：用户取消经父子关系传进来，判慢由后台采样任务
/// 取消它。不用 `select!` 包住网络 future，是因为 `stream_to_file` 已经保证只在读下一段响应体时
/// 响应取消，不会在落盘中途丢 future；令牌正好复用这条路径。
///
/// 释放即解除：后台采样任务随之 abort，之后的合并、校验、落位不再计时。
pub(crate) struct Armed {
    token: CancellationToken,
    fired: Arc<OnceLock<Slow>>,
    ticker: tokio::task::JoinHandle<()>,
}

impl Armed {
    /// 从此刻起盯住 `file` 的原始字节计数。`user` 是用户的取消令牌，有则派生子令牌。
    pub(crate) fn arm(
        config: WatchdogConfig,
        file: &FileProgress,
        user: Option<&CancellationToken>,
    ) -> Self {
        let token = user.map_or_else(CancellationToken::new, CancellationToken::child_token);
        let fired = Arc::new(OnceLock::new());
        let ticker = tokio::spawn(watch(config, file.clone(), token.clone(), fired.clone()));
        Self {
            token,
            fired,
            ticker,
        }
    }

    /// 网络操作该观察的取消令牌。
    pub(crate) fn token(&self) -> &CancellationToken {
        &self.token
    }

    /// 解除看门狗；判过慢时返回判慢那一刻的结论。
    pub(crate) fn disarm(self) -> Option<Slow> {
        self.fired.get().copied()
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        self.ticker.abort();
    }
}

/// 采样循环：每个 tick 记一次本传输与整条链路的读数，判慢即记下结论并取消令牌，然后退出。
async fn watch(
    config: WatchdogConfig,
    file: FileProgress,
    token: CancellationToken,
    fired: Arc<OnceLock<Slow>>,
) {
    let baseline = file.wire_bytes();
    let link_baseline = file.link_bytes();
    let held_baseline = file.held();
    // 本文件一路也没在读、又有请求在排队等连接名额的那几拍，按采样间隔累计。
    let mut queued = Duration::ZERO;
    let mut tally = Tally::default();
    let mut window = ThroughputWindow::new(Instant::now(), config.window);
    // 零周期会让 interval 直接 panic；配置给 0 时按 1 毫秒采样。
    let tick = config.tick.max(Duration::from_millis(1));
    let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + tick, tick);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        if token.is_cancelled() {
            return;
        }
        let now = Instant::now();
        let seen = file.occupancy();
        // 还没有在读的响应体时算它独占一条：响应头迟迟不回的终点还没有连接在读响应体，它照样在占着
        // 这个文件。在读却全挤在共用连接上的不补这一条，见 [`Occupancy::own`]。
        let own_conns = if seen.streams == 0 { 1 } else { seen.own };
        tally.own = file.wire_bytes().saturating_sub(baseline);
        tally.link = file.link_bytes().saturating_sub(link_baseline);
        tally.own_conns += own_conns;
        tally.link_conns += seen.link.max(own_conns);
        // 等的是落樱自己的名额，算不到终点头上；只看本文件，理由见模块文档。
        if seen.streams == 0 && file.queued_for_seat() {
            queued += tick;
        }
        let held = file.held().saturating_sub(held_baseline) + queued;
        tally.held = u64::try_from(held.as_nanos()).unwrap_or(u64::MAX);
        window.record(now, tally);
        if let Some(slow) = window.verdict(now, &config) {
            // 先记结论再取消：观察到取消的一方读 fired 时它一定已经写好。
            let _ = fired.set(slow);
            token.cancel();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::OpenStream;

    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// 只有本传输时的累计读数。
    fn alone(total: u64) -> Tally {
        Tally {
            own: total,
            link: total,
            ..Tally::default()
        }
    }

    /// 窗口内的读数：本传输 `own` 字节、独占 `own_conns` 条连接，整条链路 `link` 字节、`link_conns` 条连接。
    fn seen(own: u64, own_conns: u64, link: u64, link_conns: u64) -> Tally {
        Tally {
            own,
            link,
            own_conns,
            link_conns,
            held: 0,
        }
    }

    /// 15 秒窗口下，按平均速度与平均连接数算账。
    fn blame(own_rate: u64, own_conns: u64, link_rate: u64, link_conns: u64) -> Option<SlowCause> {
        const WINDOW: u64 = 15;
        seen(
            own_rate * WINDOW,
            own_conns * WINDOW,
            link_rate * WINDOW,
            link_conns * WINDOW,
        )
        .blame(secs(WINDOW), LINK_FLOOR_BYTES_PER_SEC)
    }

    #[test]
    fn defaults_match_the_named_constants() {
        let config = WatchdogConfig::default();
        assert!(config.enabled);
        assert_eq!(config.min_file_size, 1 << 20);
        assert_eq!(config.min_bytes_per_sec, 32 * 1024);
        assert_eq!(config.link_floor_bytes_per_sec, 128 * 1024);
        assert_eq!(config.window, secs(15));
        assert_eq!(config.tick, secs(1));
        assert_eq!(config.max_endpoint_switches, 2);
    }

    #[test]
    fn applies_only_to_files_strictly_larger_than_the_floor() {
        let config = WatchdogConfig::default();
        assert!(!config.applies_to(None), "大小未知不盯");
        assert!(!config.applies_to(Some(0)));
        assert!(
            !config.applies_to(Some(WATCHDOG_MIN_FILE_SIZE)),
            "恰 1 MiB 不盯"
        );
        assert!(config.applies_to(Some(WATCHDOG_MIN_FILE_SIZE + 1)));
        let off = WatchdogConfig {
            enabled: false,
            ..config
        };
        assert!(!off.applies_to(Some(1 << 30)), "总开关关掉时一律不盯");
    }

    #[test]
    fn never_stalls_before_a_full_window_is_observed() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(10));
        // 一个字节都没收到，但还没看满 10 秒。
        for n in 1..10 {
            window.record(t0 + secs(n), alone(0));
            assert!(!window.stalled(t0 + secs(n), 32 * KIB), "第 {n} 秒不该判慢");
            assert_eq!(window.bytes_per_sec(t0 + secs(n)), None);
        }
        window.record(t0 + secs(10), alone(0));
        assert!(
            window.stalled(t0 + secs(10), 32 * KIB),
            "看满一个窗口零字节即判慢"
        );
        assert_eq!(window.bytes_per_sec(t0 + secs(10)), Some(0));
    }

    #[test]
    fn average_exactly_at_threshold_is_not_slow() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(10));
        let threshold = 32 * KIB;
        for n in 1..=10 {
            window.record(t0 + secs(n), alone(threshold * n));
        }
        let now = t0 + secs(10);
        assert_eq!(window.bytes_per_sec(now), Some(threshold));
        assert!(!window.stalled(now, threshold), "恰等于阈值不判慢");
        assert!(window.stalled(now, threshold + 1), "阈值高一字节即判慢");
    }

    #[test]
    fn average_below_threshold_is_slow() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(10));
        let threshold = 32 * KIB;
        // 十秒少一个字节。
        for n in 1..=9 {
            window.record(t0 + secs(n), alone(threshold * n));
        }
        window.record(t0 + secs(10), alone(threshold * 10 - 1));
        let now = t0 + secs(10);
        assert!(window.stalled(now, threshold));
        assert_eq!(window.bytes_per_sec(now), Some(threshold - 1));
    }

    #[test]
    fn burst_then_silence_stalls_only_after_the_burst_leaves_the_window() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(10));
        let burst = 64 << 20;
        // 第 1 秒内猛冲 64 MiB，之后一个字节都不来。
        window.record(t0 + secs(1), alone(burst));
        for n in 2..=10 {
            window.record(t0 + secs(n), alone(burst));
            assert!(
                !window.stalled(t0 + secs(n), 32 * KIB),
                "第 {n} 秒猛冲还在窗口里"
            );
        }
        window.record(t0 + secs(11), alone(burst));
        assert!(
            window.stalled(t0 + secs(11), 32 * KIB),
            "窗口起点越过猛冲之后才判慢"
        );
        assert_eq!(window.bytes_per_sec(t0 + secs(11)), Some(0));
    }

    #[test]
    fn record_keeps_only_one_sample_older_than_the_window() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(3));
        for n in 1..=100 {
            window.record(t0 + secs(n), alone(n * KIB));
        }
        // 起点（第 97 秒）加窗口内的 98、99、100 秒。
        assert_eq!(window.samples.len(), 4);
        assert_eq!(window.samples[0].at, t0 + secs(97));
        assert_eq!(window.bytes_per_sec(t0 + secs(100)), Some(KIB));
    }

    #[test]
    fn zero_threshold_never_stalls() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(1));
        window.record(t0 + secs(5), alone(0));
        assert!(!window.stalled(t0 + secs(5), 0));
    }

    #[test]
    fn a_lone_transfer_is_judged_on_its_own() {
        assert_eq!(blame(10 * KIB, 1, 10 * KIB, 1), Some(SlowCause::Endpoint));
        assert_eq!(
            blame(10 * KIB, 8, 10 * KIB, 8),
            Some(SlowCause::Endpoint),
            "连接都是自己的也算独自一个"
        );
        // 总速率下限配得再低，也不能放过独自一条的慢终点。
        assert_eq!(
            seen(10 * KIB, 1, 10 * KIB, 1).blame(secs(1), 0),
            Some(SlowCause::Endpoint)
        );
    }

    #[test]
    fn equal_shares_at_a_healthy_total_blame_nobody() {
        // 16 Mbit/s 摊给 64 条连接：每条约 30.5 KiB/s，都在单条阈值以下。
        let link = 2_000_000;
        assert_eq!(blame(link / 64, 1, link, 64), None);
        // 恰在下限上的总速率不算带不动。
        assert_eq!(
            blame(
                LINK_FLOOR_BYTES_PER_SEC / 16,
                1,
                LINK_FLOOR_BYTES_PER_SEC,
                16
            ),
            None
        );
    }

    #[test]
    fn a_transfer_under_half_of_its_share_is_blamed_on_its_endpoint() {
        // 公平份额 100 KiB/s，比一半少一个字节/秒。
        let link = 800 * KIB;
        assert_eq!(
            blame(50 * KIB - 1, 1, link, 8),
            Some(SlowCause::Endpoint),
            "不到一半"
        );
        assert_eq!(blame(50 * KIB, 1, link, 8), None, "恰好一半不算掉队");
    }

    #[test]
    fn everyone_slow_below_the_link_floor_is_blamed_on_the_link() {
        let link = LINK_FLOOR_BYTES_PER_SEC - 16;
        assert_eq!(blame(link / 16, 1, link, 16), Some(SlowCause::Link));
        // 总量见底时落后也不算主机的账：这种线路上份额本来就抖。
        assert_eq!(blame(KIB, 1, link, 16), Some(SlowCause::Link));
    }

    #[test]
    fn shares_follow_connections_not_files() {
        // 16 个大文件各开 8 条、48 个小文件各开 1 条，共 176 条分 2 MiB/s：每条约 11.6 KiB/s。
        // 按文件数算份额是 32 KiB/s，这些小文件都会被算成不到一半。
        let link = 2 * MIB;
        assert_eq!(blame(link / 176, 1, link, 176), None);
        // 开 8 条连接的文件只拿到 1 条的份额，才是真掉队。
        assert_eq!(blame(link / 176, 8, link, 176), Some(SlowCause::Endpoint));
    }

    /// 第 `index` 个客户端连到 `origin` 的 HTTP/2 连接。
    fn h2_at(group: LaneGroup, index: usize, origin: &str) -> Carrier {
        Carrier::Multiplexed(Connection {
            lane: Lane { group, index },
            origin: origin.to_owned(),
        })
    }

    /// 第 `index` 个共享客户端连到测试源站的 HTTP/2 连接。
    fn h2(index: usize) -> Carrier {
        h2_at(LaneGroup::Shared, index, "https://cdn.example")
    }

    /// 默认的 64 路并发、32 个客户端都打同一个 HTTP/2 源站：大文件的 8 个分片落在前 8 个客户端上，
    /// `others` 是另外 56 个单流文件各自落在第几个客户端上。返回大文件与全部守卫。
    fn chunks_among_others(
        link: &Arc<LinkMeter>,
        others: impl IntoIterator<Item = usize>,
    ) -> (FileProgress, Vec<OpenStream>) {
        let big = FileProgress::on_test_link(link.clone());
        let mut reading: Vec<_> = (0..8).map(|lane| big.open_stream(h2(lane))).collect();
        for lane in others {
            reading.push(FileProgress::on_test_link(link.clone()).open_stream(h2(lane)));
        }
        assert_eq!(reading.len(), 64);
        (big, reading)
    }

    #[test]
    fn chunks_sharing_connections_with_other_files_earn_no_share() {
        let link = Arc::new(LinkMeter::default());
        // 每个客户端上两路：前 8 个各是一个分片加一个别的文件，后 24 个各是两个别的文件。
        let others = (0..8).chain((8..32).flat_map(|lane| [lane, lane]));
        let (big, _reading) = chunks_among_others(&link, others);
        let seen = big.occupancy();
        assert_eq!(
            seen,
            Occupancy {
                streams: 8,
                own: 0,
                link: 32
            }
        );
        // 总速率 160 KiB/s，刚过 128 KiB/s 的下限；大文件 8 个分片合计 4 KiB/s。
        let (own_rate, link_rate) = (4 * KIB, 160 * KIB);
        // 按一路一条连接算：64 路里它占 8 路，份额 20 KiB/s，4 KiB/s 不到一半。
        assert_eq!(
            blame(own_rate, seen.streams, link_rate, 64),
            Some(SlowCause::Endpoint)
        );
        // 按实际连接算：32 条连接没有一条归它独占，几路之间怎么分是服务端的调度，不算终点的账。
        assert_eq!(blame(own_rate, seen.own, link_rate, seen.link), None);
    }

    #[test]
    fn connections_held_alone_earn_a_whole_connection_share_each() {
        let link = Arc::new(LinkMeter::default());
        // 前 8 个客户端只跑大文件的分片；56 个别的文件挤在后 24 个客户端上（16 个两路、8 个三路）。
        let others = (8..32).flat_map(|lane| [lane, lane]).chain(8..16);
        let (big, _reading) = chunks_among_others(&link, others);
        let seen = big.occupancy();
        assert_eq!(
            seen,
            Occupancy {
                streams: 8,
                own: 8,
                link: 32
            }
        );
        let link_rate = 160 * KIB;
        // 32 条里独占 8 条，份额 40 KiB/s：4 KiB/s 不到一半，确实是终点慢。
        assert_eq!(
            blame(4 * KIB, seen.own, link_rate, seen.link),
            Some(SlowCause::Endpoint)
        );
        // 15 KiB/s 够按路数算的份额（20 KiB/s）的一半，不够按连接算的（40 KiB/s）：别的文件几路挤一条
        // 连接，独占的连接各拿满一条的份额。
        assert_eq!(blame(15 * KIB, seen.streams, link_rate, 64), None);
        assert_eq!(
            blame(15 * KIB, seen.own, link_rate, seen.link),
            Some(SlowCause::Endpoint)
        );
    }

    #[test]
    fn an_http2_connection_counts_once_and_belongs_to_a_file_only_alone() {
        let link = Arc::new(LinkMeter::default());
        let file = FileProgress::on_test_link(link.clone());
        let other = FileProgress::on_test_link(link.clone());

        // 同一个文件的两个分片挤在一条连接上：整条归它，算一条。
        let first = file.open_stream(h2(0));
        let second = file.clone().open_stream(h2(0));
        assert_eq!(
            file.occupancy(),
            Occupancy {
                streams: 2,
                own: 1,
                link: 1
            }
        );

        // 别的文件也上了这条连接：谁都不独占它，链路上仍是一条。
        let shared = other.open_stream(h2(0));
        assert_eq!(
            file.occupancy(),
            Occupancy {
                streams: 2,
                own: 0,
                link: 1
            }
        );
        assert_eq!(
            other.occupancy(),
            Occupancy {
                streams: 1,
                own: 0,
                link: 1
            }
        );

        // 换个客户端、换个源站、别的几组里的同号客户端、HTTP/1.1，各是另一条连接。
        let elsewhere = [
            other.open_stream(h2(1)),
            other.open_stream(h2_at(LaneGroup::Shared, 0, "https://mirror.example")),
            other.open_stream(h2_at(LaneGroup::Credentialed, 0, "https://cdn.example")),
            other.open_stream(h2_at(LaneGroup::GuardedPublic, 0, "https://cdn.example")),
            other.open_stream(h2_at(LaneGroup::GuardedLan, 0, "https://cdn.example")),
            other.open_stream(Carrier::Dedicated),
        ];
        assert_eq!(
            other.occupancy(),
            Occupancy {
                streams: 7,
                own: 6,
                link: 7
            }
        );

        // 别的文件读完共用的那一路，这条连接又整条归本文件。
        drop(shared);
        assert_eq!(
            file.occupancy(),
            Occupancy {
                streams: 2,
                own: 1,
                link: 7
            }
        );
        drop(elsewhere);
        drop(first);
        drop(second);
        assert_eq!(
            file.occupancy(),
            Occupancy {
                streams: 0,
                own: 0,
                link: 0
            },
            "读完的连接都移出表"
        );
    }

    #[test]
    fn others_finishing_mid_window_do_not_inflate_the_share() {
        let t0 = Instant::now();
        let mut window = ThroughputWindow::new(t0, secs(10));
        let config = WatchdogConfig::default();
        let mut tally = Tally::default();
        // 前 8 秒 64 条连接平分 2 MiB/s，后 2 秒别的文件都下完了，只剩本传输一条。
        for n in 1..=10 {
            let (others_rate, streams) = if n <= 8 {
                (2 * MIB - 30 * KIB, 64)
            } else {
                (0, 1)
            };
            tally.own += 30 * KIB;
            tally.link += others_rate + 30 * KIB;
            tally.own_conns += 1;
            tally.link_conns += streams;
            window.record(t0 + secs(n), tally);
        }
        let now = t0 + secs(10);
        assert!(window.stalled(now, config.min_bytes_per_sec));
        assert_eq!(
            window.verdict(now, &config),
            None,
            "按此刻的 1 条算份额会是 1.6 MiB/s，把一直跟大家一样快的传输判成掉队"
        );
    }

    #[test]
    fn verdict_needs_the_transfer_itself_below_the_threshold() {
        let t0 = Instant::now();
        let config = WatchdogConfig::default();
        let min = config.min_bytes_per_sec;
        let mut window = ThroughputWindow::new(t0, secs(1));
        // 远低于公平份额，但自己不慢：大家都飞快时落后一点无所谓。
        window.record(t0 + secs(1), seen(min, 1, 100 * MIB, 2));
        assert_eq!(window.verdict(t0 + secs(1), &config), None);
        // 下一秒一个字节都没来：低于阈值，也远不到份额。
        window.record(t0 + secs(2), seen(min, 2, 200 * MIB, 4));
        assert_eq!(window.verdict(t0 + secs(2), &config), Some(silent()));
    }

    /// 窗口里有读取在下载闸前等过：总速率见底、独自一条都不判慢，那是落樱自己限出来的。等过的那一段滑出
    /// 窗口之后照常判。
    #[test]
    fn a_window_with_reads_held_at_the_gate_is_never_judged() {
        let t0 = Instant::now();
        let config = WatchdogConfig::default();
        let mut window = ThroughputWindow::new(t0, secs(10));
        let mut tally = Tally::default();
        for n in 1..=20 {
            // 独自一条、每秒只读到 1 KiB；前 3 秒一直有读取在闸前等着。
            tally.own += KIB;
            tally.link += KIB;
            tally.own_conns += 1;
            tally.link_conns += 1;
            if n <= 3 {
                tally.held += 1_000_000_000;
            }
            window.record(t0 + secs(n), tally);
            let verdict = window.verdict(t0 + secs(n), &config);
            if n <= 12 {
                assert_eq!(verdict, None, "第 {n} 秒窗口里还有等过的那一段");
            } else {
                assert_eq!(
                    verdict.map(|slow| slow.cause),
                    Some(SlowCause::Endpoint),
                    "第 {n} 秒等过的那一段已滑出窗口"
                );
            }
        }
    }

    /// 限速占满时，独自下载的大文件慢到判慢线以下也不开火。
    #[tokio::test]
    async fn reads_held_at_the_gate_keep_the_token_alive() {
        use crate::gate::DownloadGate;
        use std::num::NonZeroU64;

        let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(4 * KIB)));
        let file = FileProgress::on_link(None, Arc::default(), gate.clone(), None);
        let reading = file.open_stream(Carrier::Dedicated);
        let armed = Armed::arm(quick(Duration::from_millis(200)), &file, None);
        let reader = async {
            loop {
                reading.ticket().admit().await;
                reading.ticket().charge(KIB);
                file.transferred(KIB);
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(1500), reader).await;
        assert!(gate.held() > Duration::ZERO);
        assert!(
            !armed.token().is_cancelled(),
            "每秒 4 KiB 远低于判慢线，但慢在闸上"
        );
        assert_eq!(armed.disarm(), None);
    }

    /// 任务暂停着、一个字节都不流动时也不开火：停是玩家让停的，不是终点慢。
    #[tokio::test]
    async fn a_paused_task_is_never_judged_slow() {
        use crate::pause::PauseSwitch;

        let pause = Arc::new(PauseSwitch::new());
        pause.pause();
        let file = FileProgress::on_link(None, Arc::default(), Arc::default(), Some(pause.clone()));
        let armed = Armed::arm(quick(Duration::from_millis(200)), &file, None);
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert!(!armed.token().is_cancelled(), "暂停期间没有字节是应当的");
        assert_eq!(armed.disarm(), None);
    }

    /// 只有一个连接名额的闸。
    fn one_seat() -> Arc<crate::gate::DownloadGate> {
        Arc::new(crate::gate::DownloadGate::with_limit(
            std::num::NonZeroU64::new(crate::gate::CONNECTION_FLOOR_BYTES_PER_SEC),
        ))
    }

    /// 在后台替 `file` 排队等一个名额，占上后交回。
    fn queue_for_seat(
        gate: &Arc<crate::gate::DownloadGate>,
        file: &FileProgress,
    ) -> tokio::task::JoinHandle<crate::gate::Seat> {
        let gate = gate.clone();
        let queued = file.seat_queue();
        tokio::spawn(async move { gate.seat(&queued).await })
    }

    /// 本文件一路也没在读、请求在排队等连接名额时不开火：等的是落樱自己的名额。占着名额的那条一个字节都没读，
    /// 闸前没有读取在等，所以这里不是靠闸前等着的时长挡下的。
    #[tokio::test]
    async fn a_file_queued_for_a_connection_is_never_judged_slow() {
        let gate = one_seat();
        let link = Arc::new(LinkMeter::default());
        let holder = FileProgress::on_link(None, link.clone(), gate.clone(), None);
        let file = FileProgress::on_link(None, link, gate.clone(), None);
        let _taken = gate.seat(&holder.seat_queue()).await;
        let waiting = queue_for_seat(&gate, &file);
        let armed = Armed::arm(quick(Duration::from_millis(200)), &file, None);
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert!(file.queued_for_seat());
        assert_eq!(gate.held(), Duration::ZERO);
        assert!(!armed.token().is_cancelled(), "排队等名额不是终点慢");
        assert_eq!(armed.disarm(), None);
        waiting.abort();
    }

    /// 别的文件在排队等名额时，占着名额、一个字节都收不到的本文件照样判慢：慢的正是占着名额的这条。
    #[tokio::test]
    async fn others_queued_for_a_connection_do_not_shield_a_silent_reader() {
        let gate = one_seat();
        let link = Arc::new(LinkMeter::default());
        let file = FileProgress::on_link(None, link.clone(), gate.clone(), None);
        let other = FileProgress::on_link(None, link, gate.clone(), None);
        let _taken = gate.seat(&file.seat_queue()).await;
        let _reading = file.open_stream(Carrier::Dedicated);
        let waiting = queue_for_seat(&gate, &other);
        let armed = Armed::arm(quick(Duration::from_millis(100)), &file, None);
        tokio::time::timeout(secs(2), armed.token().cancelled())
            .await
            .expect("占着名额却一个字节都收不到，应判慢");
        assert!(other.queued_for_seat(), "判慢时别的文件一直在排队");
        assert_eq!(armed.disarm(), Some(silent()));
        waiting.abort();
    }

    fn quick(window: Duration) -> WatchdogConfig {
        WatchdogConfig {
            window,
            tick: Duration::from_millis(10),
            ..WatchdogConfig::default()
        }
    }

    /// 一个字节都没收到的判慢结论。
    fn silent() -> Slow {
        Slow {
            bytes_per_sec: 0,
            cause: SlowCause::Endpoint,
        }
    }

    /// 没有字节流动时，看满窗口后令牌被取消，判慢速度为 0。
    #[tokio::test]
    async fn armed_cancels_its_token_when_nothing_flows() {
        let file = FileProgress::new(None);
        let armed = Armed::arm(quick(Duration::from_millis(100)), &file, None);
        tokio::time::timeout(secs(2), armed.token().cancelled())
            .await
            .expect("看满窗口后应判慢");
        assert_eq!(armed.disarm(), Some(silent()));
    }

    /// 用户取消经子令牌传进来，但那不是判慢：fired 保持为空，用户令牌本身不受子令牌影响。
    #[tokio::test]
    async fn user_cancel_reaches_the_armed_token_without_firing() {
        let user = CancellationToken::new();
        let file = FileProgress::new(None);
        let armed = Armed::arm(quick(secs(60)), &file, Some(&user));
        user.cancel();
        assert!(armed.token().is_cancelled());
        assert_eq!(armed.disarm(), None);

        let user = CancellationToken::new();
        let armed = Armed::arm(quick(Duration::from_millis(50)), &file, Some(&user));
        tokio::time::timeout(secs(2), armed.token().cancelled())
            .await
            .expect("应判慢");
        assert!(!user.is_cancelled(), "判慢只取消子令牌，不替用户取消整批");
    }

    /// 武装前已有的字节不算进本终点的窗口。
    #[tokio::test]
    async fn bytes_before_arming_do_not_count() {
        let file = FileProgress::new(None);
        file.transferred(64 << 20);
        let armed = Armed::arm(quick(Duration::from_millis(100)), &file, None);
        tokio::time::timeout(secs(2), armed.token().cancelled())
            .await
            .expect("武装后没有新字节，应判慢");
        assert_eq!(armed.disarm(), Some(silent()));
    }

    /// 同一条链路上别的文件正常在送数据、本文件响应头迟迟不回：它没有在读响应体的连接，
    /// 也要按一条算份额，不能因为连接数为 0 就永远算不到它头上。
    #[tokio::test]
    async fn a_transfer_waiting_for_headers_still_counts_as_one_stream() {
        let link = Arc::new(LinkMeter::default());
        let file = FileProgress::on_test_link(link.clone());
        let other = FileProgress::on_test_link(link.clone());
        let _reading = other.open_stream(Carrier::Dedicated);
        let armed = Armed::arm(quick(Duration::from_millis(100)), &file, None);
        let feeder = tokio::spawn(async move {
            loop {
                other.transferred(MIB);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        tokio::time::timeout(secs(2), armed.token().cancelled())
            .await
            .expect("别的文件在跑时，一个字节没收到的文件应判慢");
        feeder.abort();
        assert_eq!(armed.disarm(), Some(silent()));
    }

    /// 链路上大家一样慢、总速率正常时，看门狗一直不开火。
    #[tokio::test]
    async fn sharing_the_link_equally_keeps_the_token_alive() {
        let link = Arc::new(LinkMeter::default());
        let files: Vec<_> = (0..4)
            .map(|_| FileProgress::on_test_link(link.clone()))
            .collect();
        let _reading: Vec<_> = files
            .iter()
            .map(|file| file.open_stream(Carrier::Dedicated))
            .collect();
        let config = WatchdogConfig {
            min_bytes_per_sec: 100 * MIB,
            link_floor_bytes_per_sec: KIB,
            ..quick(Duration::from_millis(200))
        };
        let armed = Armed::arm(config, &files[0], None);
        let feeders: Vec<_> = files
            .iter()
            .cloned()
            .map(|file| {
                tokio::spawn(async move {
                    loop {
                        file.transferred(KIB);
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(700)).await;
        for feeder in &feeders {
            feeder.abort();
        }
        assert!(!armed.token().is_cancelled(), "大家一样慢不该判慢");
        assert_eq!(armed.disarm(), None);
    }

    /// 一直往 `file` 灌字节，总速率远高于下限。
    fn feed(file: FileProgress) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                file.transferred(MIB);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }

    /// 两个文件挤在同一条 HTTP/2 连接上，服务端只给其中一个送数据：另一个一个字节都没收到，
    /// 但终点一直在满速送，这条连接也不归它独占，不判慢。
    #[tokio::test]
    async fn a_transfer_starved_on_a_shared_connection_is_not_fired() {
        let link = Arc::new(LinkMeter::default());
        let file = FileProgress::on_test_link(link.clone());
        let other = FileProgress::on_test_link(link.clone());
        let _starved = file.open_stream(h2(0));
        let _served = other.open_stream(h2(0));
        let armed = Armed::arm(quick(Duration::from_millis(200)), &file, None);
        let feeder = feed(other);
        tokio::time::sleep(Duration::from_millis(700)).await;
        feeder.abort();
        assert!(
            !armed.token().is_cancelled(),
            "共用连接上分不到字节不该判慢"
        );
        assert_eq!(armed.disarm(), None);
    }

    /// 同样一个字节没收到，连接却是它独占的：份额是一整条连接，终点不送就算终点的账。
    #[tokio::test]
    async fn a_transfer_starved_on_its_own_connection_is_fired() {
        let link = Arc::new(LinkMeter::default());
        let file = FileProgress::on_test_link(link.clone());
        let other = FileProgress::on_test_link(link.clone());
        let _starved = file.open_stream(h2(1));
        let _served = other.open_stream(h2(0));
        let armed = Armed::arm(quick(Duration::from_millis(200)), &file, None);
        let feeder = feed(other);
        tokio::time::timeout(secs(2), armed.token().cancelled())
            .await
            .expect("独占连接上一个字节没收到应判慢");
        feeder.abort();
        assert_eq!(armed.disarm(), Some(silent()));
    }

    async fn fetch(client: reqwest::Client, url: &str) -> reqwest::Response {
        client.get(url).send().await.expect("请求本地服务器")
    }

    /// HTTP/2 的响应认作这个客户端到这个源站的那条共用连接，HTTP/1.1 的认作独占一条。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn carrier_follows_the_negotiated_protocol() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 16]))
            .mount(&server)
            .await;
        let url = format!("{}/file", server.uri());
        let lane = Lane {
            group: LaneGroup::Credentialed,
            index: 5,
        };

        let h2 = reqwest::Client::builder()
            .no_proxy()
            .http2_prior_knowledge()
            .build()
            .expect("构建客户端");
        let response = fetch(h2, &url).await;
        assert_eq!(response.version(), reqwest::Version::HTTP_2);
        assert_eq!(
            Carrier::of(&response, lane),
            Carrier::Multiplexed(Connection {
                lane,
                origin: server.uri(),
            })
        );

        let h1 = reqwest::Client::builder()
            .no_proxy()
            .http1_only()
            .build()
            .expect("构建客户端");
        let response = fetch(h1, &url).await;
        assert_eq!(response.version(), reqwest::Version::HTTP_11);
        assert_eq!(Carrier::of(&response, lane), Carrier::Dedicated);
    }

    #[test]
    fn share_meter_keeps_smoothed_peak_within_horizon() {
        let mut meter = ShareMeter::default();
        let t0 = Instant::now();
        let s = Duration::from_secs(1);
        meter.record(t0, 0, 4, s);
        // 每秒 400 KiB 分给 4 条，每条 100 KiB/s，连着三秒。
        meter.record(t0 + s, 400 * 1024, 4, s);
        meter.record(t0 + 2 * s, 800 * 1024, 4, s);
        meter.record(t0 + 3 * s, 1200 * 1024, 4, s);
        // 拖尾：之后总速率掉到 40 KiB/s，峰值仍是 100 KiB/s。
        meter.record(t0 + 4 * s, 1240 * 1024, 4, s);
        assert_eq!(
            meter.peak(t0 + 4 * s, Duration::from_secs(60)),
            Some(100 * 1024)
        );
        // 距上一个采样不足一个间隔的不记。
        meter.record(t0 + 4 * s + Duration::from_millis(500), 9_999_999, 1, s);
        assert_eq!(
            meter.peak(t0 + 4 * s, Duration::from_secs(60)),
            Some(100 * 1024)
        );
        // 峰值滑出视野后只剩之后的低值。
        let late = t0 + Duration::from_secs(64);
        meter.record(late, 1240 * 1024 + 60 * 4 * 1024, 4, s);
        assert!(meter.peak(late, Duration::from_secs(3)).unwrap() < 100 * 1024);
    }

    fn pace_config() -> WatchdogConfig {
        WatchdogConfig {
            window: Duration::from_secs(15),
            ..WatchdogConfig::default()
        }
    }

    #[test]
    fn stream_pace_swaps_only_a_laggard_on_a_healthy_link() {
        let config = pace_config();
        let t0 = Instant::now();
        let end = t0 + Duration::from_secs(15);
        // 15 秒只读 15 KiB（1 KiB/s），线路每条连接 200 KiB/s，还剩 10 MiB：换。
        let mut pace = StreamPace::new(t0, 0, Duration::ZERO);
        let lag = pace.judge(
            end,
            15 * 1024,
            Duration::ZERO,
            10 << 20,
            Some(200 * 1024),
            &config,
        );
        assert_eq!(
            lag,
            Some(Laggard {
                bytes_per_sec: 1024,
                share: 200 * 1024
            })
        );
        // 整条线路都慢（每条只有 1.5 KiB/s）：不换。
        let mut pace = StreamPace::new(t0, 0, Duration::ZERO);
        assert_eq!(
            pace.judge(
                end,
                15 * 1024,
                Duration::ZERO,
                10 << 20,
                Some(1536),
                &config
            ),
            None
        );
        // 窗口里在闸前等过或暂停过：不换。
        let mut pace = StreamPace::new(t0, 0, Duration::ZERO);
        assert_eq!(
            pace.judge(
                end,
                15 * 1024,
                Duration::from_millis(1),
                10 << 20,
                Some(200 * 1024),
                &config
            ),
            None
        );
        // 照现在的速度 5 秒内读得完：不换。
        let mut pace = StreamPace::new(t0, 0, Duration::ZERO);
        assert_eq!(
            pace.judge(
                end,
                15 * 1024,
                Duration::ZERO,
                4 * 1024,
                Some(200 * 1024),
                &config
            ),
            None
        );
        // 没观察满一个窗口：不换。
        let mut pace = StreamPace::new(t0, 0, Duration::ZERO);
        assert_eq!(
            pace.judge(
                t0 + Duration::from_secs(14),
                0,
                Duration::ZERO,
                10 << 20,
                Some(200 * 1024),
                &config
            ),
            None
        );
    }
}
