//! 下载闸：引擎每发一个下载请求、每一路读下一块响应体之前都经过这里。
//!
//! 眼下它只管限速：全部下载连接共用一个总量（每秒多少字节），设置页改了限额，正在读的各路立刻按新限额排。
//! 读之前要等的条件都收在 [`GateTicket::admit`] 里。任务暂停不在这里：暂停要断开连接，而闸只让读取等着，见
//! [`crate::pause`]。
//!
//! 记账是先读后付：读之前只等前面记下的账还清，读到多少再记多少。读之前不知道这一块有多大（HTTP/1.1 一次能
//! 读出几十上百 KB，HTTP/2 一帧不超过 16 KB），先付再读只能按猜的大小付，猜错了还得找补。代价是每一路都可能
//! 先多读一块，总量在几秒之内会略超限额，长期平均不超过。
//!
//! 各路排同一条队：一路读完一块就把字节记进总账，记账后的总数就是它的号，额度涨到这个号才放它读下一块；新开的
//! 一路拿发票那一刻的总账当号，第一块同样要排。号按记账先后排，所以各路轮流读，谁也不会一直排不上；同时读的
//! 路数越多，每一路两次读取之间隔得越久。读取超时只在等下一块的时候计时，在闸前排队不算。
//!
//! 额度按限额匀速涨，用不完的最多攒一秒的量：空闲一阵之后不会一口气放出很多，也不至于每读一块都要等。
//!
//! 限得低时同时占着的连接也要跟着压：几十路分一点额度，同一条连接要隔几分钟才轮到下一次读，服务器会按发送超时
//! 把它断开；自更新包的下载排在这么多路后面，也会等满读取超时。所以引擎每发一个请求先在闸上占一个连接名额
//! （`DownloadGate::seat`），响应体读完或放下时让出。限速时名额不超过限额除以 [`CONNECTION_FLOOR_BYTES_PER_SEC`]，
//! 至少 1 个；名额按请求算，大文件的每个分片、探测跳转的那一次请求各占一个，同一个闸上跑着的全部任务合计。
//! 只按文件数封顶的话，大文件按分片各占一条连接，下载队列同时跑着几个任务时还要再乘上任务数。
//!
//! 暂停的任务不占名额：发请求之前先等到继续，在读的那一路一暂停就连同名额一起放下。名额按来的先后发，后来的
//! 不插队，等着的被取消、被暂停时让出位置。不限速时照样记数、不拦，转为限速时才知道已经占了多少。
//! 批量池派文件时另按同一个数封顶，见 [`DownloadGate::capped_concurrency`]：排着等名额的文件不必一下子派出几十个。
//!
//! 看门狗与卡死检测要分清慢是谁造成的：闸前有读取在等的时长累计在 [`DownloadGate::held`] 里，等过就说明
//! 那一段是落樱自己在限速。等名额的不算进去：占着名额的连接在按限额读时，闸前本来就有读取在等；它们一个字节都
//! 收不到时（线路挂着），排队等名额的再多也不是限速造成的，算进去的话只要有请求在排队，停滞截止与卡死检测就
//! 永远不判。排队的那个文件自己不该因此被判慢，看门狗按文件另算（见 `crate::watchdog`）。

use std::collections::BTreeSet;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// 一秒的纳秒数。额度以「字节 × 纳秒数」为单位记，按纳秒累加也不丢零头。
const NANOS_PER_SEC: u128 = 1_000_000_000;

/// 限速时每条连接至少分到的速度，字节/秒；同时占着的连接与批量池同时下载的文件数都按限额除以它封顶。
///
/// HTTP/1.1 下读取被闸拦住时，内核缓冲里攒满了数据，hyper 的读缓冲随之涨到约 400 KB，一次就读这么多。按这个速度，
/// 同一条连接十几秒就能读一次，远在常见的发送超时（nginx 默认 60 秒）之内；HTTP/2 一帧不超过 16 KB，读得更勤。
pub const CONNECTION_FLOOR_BYTES_PER_SEC: u64 = 32 * 1024;

/// 全部下载共用的闸。以 `Arc` 共享：门面一个进程只有一个，各批下载与自更新都经它读。
#[derive(Debug, Default)]
pub struct DownloadGate {
    state: Mutex<GateState>,
    /// 限额改了就叫醒所有在等的：按新限额算，要等的时长、能占的名额都不一样了。
    changed: Notify,
    /// 有连接让出名额、或等名额的不等了，叫醒等名额的：排在后面的可能轮到了。
    freed: Notify,
}

#[derive(Debug)]
struct GateState {
    /// 每秒放行的字节；`None` 不限速。
    rate: Option<NonZeroU64>,
    /// 限速期间记过账的字节总数。不限速时不记：没有要等的账。
    charged: u64,
    /// 截至 `at` 额度涨到了哪里，单位同 [`NANOS_PER_SEC`]。
    allowance: u128,
    at: Instant,
    /// 此刻在闸前等着的读取数。
    waiting: usize,
    /// 从什么时候起闸前一直有读取在等；`waiting` 为 0 时没有意义。
    since: Instant,
    /// 闸前有读取在等的累计时长，不含正在进行的这一段。
    held: Duration,
    /// 此刻占着的名额各自的号，个数就是占着名额的连接数。不限速时照记不拦：转为限速时要知道已经占了多少。
    seated: BTreeSet<usize>,
    /// 等名额的请求各自的号，号小的先来。
    queue: BTreeSet<u64>,
    /// 等富余名额的分片各自的号，与 `queue` 共用号码：号小的先来。
    spare_queue: BTreeSet<u64>,
    /// 下一个来排队的请求拿的号。
    next_number: u64,
}

impl Default for GateState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            rate: None,
            charged: 0,
            allowance: 0,
            at: now,
            waiting: 0,
            since: now,
            held: Duration::ZERO,
            seated: BTreeSet::new(),
            queue: BTreeSet::new(),
            spare_queue: BTreeSet::new(),
            next_number: 0,
        }
    }
}

impl GateState {
    /// 把额度涨到 `now`，攒下的最多一秒的量。
    fn accrue(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.at).as_nanos();
        self.at = self.at.max(now);
        let Some(rate) = self.rate else {
            return;
        };
        let rate = u128::from(rate.get());
        let cap = (u128::from(self.charged) + rate) * NANOS_PER_SEC;
        self.allowance = self.allowance.saturating_add(rate * elapsed).min(cap);
    }

    /// 号为 `due` 的那一路还要等多久；不用等时为 `None`。
    fn wait_for(&mut self, due: u64, now: Instant) -> Option<Duration> {
        let rate = self.rate?;
        self.accrue(now);
        let owed = u128::from(due) * NANOS_PER_SEC;
        let short = owed
            .checked_sub(self.allowance)
            .filter(|short| *short > 0)?;
        let nanos = short.div_ceil(u128::from(rate.get()));
        Some(Duration::from_nanos(
            u64::try_from(nanos).unwrap_or(u64::MAX),
        ))
    }

    /// 号为 `number` 的请求（还没排队的为 `None`）此刻能不能占到名额：不限速时都能；限速时还有空名额，
    /// 且排在它前面等着的比空出的少。还没排队的排在所有等着的后面。
    fn may_seat(&self, number: Option<u64>) -> bool {
        let Some(rate) = self.rate else {
            return true;
        };
        let free = connection_cap(rate).saturating_sub(self.seated.len());
        let ahead = match number {
            Some(number) => self.queue.range(..number).count(),
            None => self.queue.len(),
        };
        ahead < free
    }

    /// 号为 `number` 的富余请求此刻能不能占到名额：占着的连接低于 `cap`（限速时再按限额封顶），且空出的位置
    /// 先给等名额的正常请求、再给排在它前面的富余请求，轮到它时还有剩。
    fn may_spare(&self, number: u64, cap: usize) -> bool {
        let cap = match self.rate {
            Some(rate) => cap.min(connection_cap(rate)),
            None => cap,
        };
        let free = cap.saturating_sub(self.seated.len());
        let ahead = self.queue.len() + self.spare_queue.range(..number).count();
        ahead < free
    }

    /// 占上一个名额，拿此刻没人用的最小号。
    fn take_seat(&mut self) -> usize {
        let number = (0..)
            .zip(&self.seated)
            .find(|(free, taken)| free != *taken)
            .map_or(self.seated.len(), |(free, _)| free);
        self.seated.insert(number);
        number
    }
}

/// 限额 `rate` 下最多同时占着几条连接：限额除以 [`CONNECTION_FLOOR_BYTES_PER_SEC`]，至少 1 条。
fn connection_cap(rate: NonZeroU64) -> usize {
    usize::try_from(rate.get() / CONNECTION_FLOOR_BYTES_PER_SEC)
        .unwrap_or(usize::MAX)
        .max(1)
}

impl DownloadGate {
    /// 不限速的闸。
    pub fn new() -> Self {
        Self::default()
    }

    /// 按 `rate`（字节/秒，`None` 不限速）新建。
    pub fn with_limit(rate: Option<NonZeroU64>) -> Self {
        let gate = Self::new();
        gate.set_limit(rate);
        gate
    }

    /// 当前限额，字节/秒；不限速时为 `None`。
    pub fn limit(&self) -> Option<NonZeroU64> {
        self.lock().rate
    }

    /// 按当前限额，同时下载的文件最多几个：不限速时就是 `wanted`，限速时不超过限额除以
    /// [`CONNECTION_FLOOR_BYTES_PER_SEC`]，至少 1 个。
    ///
    /// 限速本来就是瓶颈，压下来总速度不变，每一路分到的额度多了，两次读取之间隔得也短了。这里只管派多少个文件；
    /// 分片与别的任务占的连接由连接名额（`DownloadGate::seat`）一起算。
    pub fn capped_concurrency(&self, wanted: usize) -> usize {
        match self.limit() {
            Some(rate) => wanted.min(connection_cap(rate)),
            None => wanted,
        }
    }

    /// 发一个请求之前占一个连接名额，等到占上为止；名额随返回的 [`Seat`] 放下而让出。不限速时立刻占上。
    ///
    /// 名额按来的先后发：后来的排在所有等着的后面，限额改高、有连接让出时排在前面的先占。可以随时丢弃：
    /// 等着的请求被取消或暂停时就这样不等了，排在它后面的随之往前挪。
    ///
    /// 等着的时长不计入 [`held`](Self::held)，理由见模块文档；排队期间 `queued` 加一，占上或不等了时减回，
    /// 看门狗凭它认出一个文件此刻在排队等名额。立刻占上的不算排队。
    pub(crate) async fn seat(self: &Arc<Self>, queued: &AtomicUsize) -> Seat {
        let mut place: Option<Place<'_>> = None;
        loop {
            // 先登记再看数：看完、开始等之前有连接让出或限额改了，也叫得醒。
            let changed = self.changed.notified();
            let freed = self.freed.notified();
            {
                let mut state = self.lock();
                let number = place.as_ref().map(|place| place.number);
                if state.may_seat(number) {
                    if let Some(number) = number {
                        state.queue.remove(&number);
                    }
                    return Seat {
                        gate: self.clone(),
                        number: state.take_seat(),
                    };
                }
                if place.is_none() {
                    let number = state.next_number;
                    state.next_number += 1;
                    state.queue.insert(number);
                    queued.fetch_add(1, Ordering::Relaxed);
                    place = Some(Place {
                        gate: self,
                        number,
                        queued,
                    });
                }
            }
            tokio::select! {
                () = changed => {}
                () = freed => {}
            }
        }
    }

    /// 一个文件已有分片在下、想再多开一路时，等一个富余名额：此刻占着名额的连接（全部下载合计）低于 `cap` 才给，
    /// 限速时 `cap` 再按限额封顶。拿到的名额直接交给那一路的请求用，不放下再重新 [`seat`](Self::seat)：几个文件
    /// 同时拿到富余、各自再去占的话，会一起冲过上限。
    ///
    /// 富余只拿正常请求用剩的：限速时等名额的正常请求排在所有等富余的前面，等富余的不挡它们。几个等富余的按
    /// 来的先后发。可以随时丢弃，丢弃即出队；不计入 `queued`：等富余的文件本来就有分片在下，不是在排队。
    pub(crate) async fn spare(self: &Arc<Self>, cap: usize) -> Seat {
        let number = {
            let mut state = self.lock();
            let number = state.next_number;
            state.next_number += 1;
            state.spare_queue.insert(number);
            number
        };
        let _place = SparePlace { gate: self, number };
        loop {
            // 先登记再看数，理由同 `seat`。
            let changed = self.changed.notified();
            let freed = self.freed.notified();
            {
                let mut state = self.lock();
                if state.may_spare(number, cap) {
                    state.spare_queue.remove(&number);
                    return Seat {
                        gate: self.clone(),
                        number: state.take_seat(),
                    };
                }
            }
            tokio::select! {
                () = changed => {}
                () = freed => {}
            }
        }
    }

    /// 此刻占着名额的连接数，不限速时照样记。
    #[cfg(test)]
    pub(crate) fn connections(&self) -> usize {
        self.lock().seated.len()
    }

    /// 限额改了时完成。要按限额重新算并发的人先拿到它、再读限额：读完到开始等之间改了也叫得醒。
    pub(crate) fn limit_changed(&self) -> tokio::sync::futures::Notified<'_> {
        self.changed.notified()
    }

    /// 改限额，正在闸前等的各路按新限额重新算要等多久、等名额的按新限额重新算能不能占上，不限速了就立刻放行。
    /// 改低时已经占着的名额不收回，等它们让出到新限额以下才再发。
    pub fn set_limit(&self, rate: Option<NonZeroU64>) {
        {
            let mut state = self.lock();
            let now = Instant::now();
            state.accrue(now);
            if state.rate.is_none()
                && let Some(next) = rate
            {
                // 从不限速转为限速：此前没有记账，先前的号都算已还清，另给满一秒的额度起步。
                state.allowance =
                    (u128::from(state.charged) + u128::from(next.get())) * NANOS_PER_SEC;
            }
            state.rate = rate;
        }
        self.changed.notify_waiters();
    }

    /// 闸前有读取在等的累计时长，含此刻仍在进行的这一段。只增不减，两次读数相减即得这段时间里等了多久；不为 0
    /// 说明这段时间里落樱的限速拦住过读取。等连接名额的不算，见模块文档。
    pub fn held(&self) -> Duration {
        let state = self.lock();
        if state.waiting == 0 {
            return state.held;
        }
        state.held + Instant::now().saturating_duration_since(state.since)
    }

    /// 给一路新的读取发一张票：同一条响应体从头到尾用同一张。
    ///
    /// 新票的号是此刻的总账，第一块也排在别人已经读的后面：号从 0 起的话每一路的第一块都不用等，一块就读完的
    /// 小文件（资源文件、库、小 Mod）成批下载时完全不受限。
    pub fn ticket(self: &Arc<Self>) -> GateTicket {
        let due = self.lock().charged;
        GateTicket {
            gate: self.clone(),
            due: AtomicU64::new(due),
        }
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        // 里面只有计数，持锁的人中途 panic 也不会留下拼了一半的结构。
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 一路读取在闸上的票：读下一块之前 [`admit`](Self::admit)，读到之后 [`charge`](Self::charge)。
///
/// 号用原子量存，方法都只要共享引用：自更新的下载由插件自己读，读到一块经回调告知，回调与包着下载的
/// [`pace`](Self::pace) 要同时拿着这张票。
#[derive(Debug)]
pub struct GateTicket {
    gate: Arc<DownloadGate>,
    /// 上一次记账后的总数，额度涨到它才放这一路读下一块；还没记过账时是发票那一刻的总数。
    due: AtomicU64,
}

impl GateTicket {
    /// 等到这一路可以读下一块。不限速时立刻返回。
    ///
    /// 可以随时丢弃：网络操作要响应取消，外层用取消令牌包着它。
    pub async fn admit(&self) {
        let mut holding: Option<Holding<'_>> = None;
        loop {
            // 先登记再看账：看完账、开始等之前限额改了，也叫得醒。
            let changed = self.gate.changed.notified();
            let mut changed = std::pin::pin!(changed);
            changed.as_mut().enable();
            let wait = self
                .gate
                .lock()
                .wait_for(self.due.load(Ordering::Relaxed), Instant::now());
            let Some(wait) = wait else {
                return;
            };
            if holding.is_none() {
                holding = Some(Holding::start(&self.gate));
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = changed => {}
            }
        }
    }

    /// 这一路刚读到 `bytes` 字节。
    pub fn charge(&self, bytes: u64) {
        let mut state = self.gate.lock();
        if state.rate.is_none() {
            return;
        }
        state.accrue(Instant::now());
        state.charged = state.charged.saturating_add(bytes);
        self.due.store(state.charged, Ordering::Relaxed);
    }

    /// 包住一个自己读响应体、每读一块经回调告知字节数的下载（自更新插件就是这样），回调里调
    /// [`charge`](Self::charge)：每次推进 `download` 之前先过闸，限速时就晚一点再推进它，它也就晚一点再读。
    ///
    /// 推进一次可能连读好几块（手头有数据时插件不让出），所以这样接上的下载比经引擎读的那些更容易先多读几块。
    pub fn pace<F: Future>(&self, download: F) -> Paced<'_, F> {
        Paced {
            ticket: self,
            download: Box::pin(download),
            admit: None,
        }
    }
}

/// [`GateTicket::pace`] 包好的下载。
pub struct Paced<'a, F> {
    ticket: &'a GateTicket,
    download: Pin<Box<F>>,
    /// 正在等的那一次过闸；推进过一次下载就作废，下次重新过闸。
    admit: Option<Pin<Box<dyn Future<Output = ()> + Send + 'a>>>,
}

impl<F: Future> Future for Paced<'_, F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.get_mut();
        let ticket = this.ticket;
        let admit = this.admit.get_or_insert_with(|| Box::pin(ticket.admit()));
        ready!(admit.as_mut().poll(cx));
        this.admit = None;
        this.download.as_mut().poll(cx)
    }
}

/// 一个请求占着的连接名额，放下即让出。引擎让它跟着响应走，响应体读完或放下时一起放下。
///
/// 名额带号：占上时拿此刻没人用的最小号，放下时归还。闸一个进程只有一个，号在全部在途请求里不重复，引擎按号
/// 选客户端（见 `Downloader::with_lanes`），各个在途请求就落在各自的连接上；请求少时号都小，只用到前几个客户端。
#[derive(Debug)]
pub(crate) struct Seat {
    gate: Arc<DownloadGate>,
    number: usize,
}

impl Seat {
    /// 这个名额的号。
    pub(crate) fn number(&self) -> usize {
        self.number
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.gate.lock().seated.remove(&self.number);
        self.gate.freed.notify_waiters();
    }
}

/// 一个请求在名额队列里的位置。放下即出队：等着的那一路被取消、被暂停而丢弃时也不会占着队头。
struct Place<'a> {
    gate: &'a DownloadGate,
    number: u64,
    /// 请求方排队的计数，排上时已加一，见 [`DownloadGate::seat`]。
    queued: &'a AtomicUsize,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.queued.fetch_sub(1, Ordering::Relaxed);
        // 占上名额时已经出队，不用再叫醒谁；没占上就不等了的，排在后面的可能因此轮到。
        let left = self.gate.lock().queue.remove(&self.number);
        if left {
            self.gate.freed.notify_waiters();
        }
    }
}

/// 一个富余请求在等富余的队列里的位置。放下即出队，排在后面的可能因此轮到。
struct SparePlace<'a> {
    gate: &'a DownloadGate,
    number: u64,
}

impl Drop for SparePlace<'_> {
    fn drop(&mut self) {
        let left = self.gate.lock().spare_queue.remove(&self.number);
        if left {
            self.gate.freed.notify_waiters();
        }
    }
}

/// 一路读取正在闸前等着。释放即不再等，所以等的那一路被取消、future 被丢弃时也记得准。
struct Holding<'a> {
    gate: &'a DownloadGate,
}

impl<'a> Holding<'a> {
    fn start(gate: &'a DownloadGate) -> Self {
        let mut state = gate.lock();
        if state.waiting == 0 {
            state.since = Instant::now();
        }
        state.waiting += 1;
        Self { gate }
    }
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        state.waiting -= 1;
        if state.waiting == 0 {
            let stretch = Instant::now().saturating_duration_since(state.since);
            state.held += stretch;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIB: u64 = 1024;

    /// 按限额约一秒读完时允许的耗时：下限守住限速，上限只排除完全没在限的情形，给忙碌的机器留足余量。
    const ABOUT_A_SECOND: std::ops::Range<Duration> =
        Duration::from_millis(900)..Duration::from_millis(2500);

    fn limited(rate: u64) -> Arc<DownloadGate> {
        Arc::new(DownloadGate::with_limit(NonZeroU64::new(rate)))
    }

    /// 读 `chunks` 块、每块 `size` 字节要多久：每块读之前过闸，读到即记账。每读一块让出一次，
    /// 真实的读取等网络时也会让出，几路才轮得开。
    async fn read(ticket: &GateTicket, chunks: u64, size: u64) -> Duration {
        let started = Instant::now();
        for _ in 0..chunks {
            ticket.admit().await;
            tokio::task::yield_now().await;
            ticket.charge(size);
        }
        started.elapsed()
    }

    #[tokio::test]
    async fn an_unlimited_gate_never_waits_or_holds() {
        let gate = Arc::new(DownloadGate::new());
        let ticket = gate.ticket();
        let took = read(&ticket, 1000, 1 << 20).await;
        assert!(took < Duration::from_millis(100), "{took:?}");
        assert_eq!(gate.held(), Duration::ZERO);
        assert_eq!(gate.limit(), None);
    }

    /// 起步有一秒的额度，之后按限额放行：限额 400 KiB/s 时读 800 KiB 约一秒（多读的最后一块不等）。
    #[tokio::test]
    async fn reads_are_paced_to_the_limit_after_the_first_second() {
        let gate = limited(400 * KIB);
        let ticket = gate.ticket();
        let took = read(&ticket, 50, 16 * KIB).await;
        assert!(ABOUT_A_SECOND.contains(&took), "800 KiB 用了 {took:?}");
        assert!(
            gate.held() > Duration::from_millis(800),
            "{:?}",
            gate.held()
        );
    }

    /// 一块就读完的小文件每个都拿一张新票，同样按总量走：限额 400 KiB/s 时 50 个 16 KiB 的文件约一秒。
    #[tokio::test]
    async fn fresh_tickets_queue_behind_earlier_reads() {
        let gate = limited(400 * KIB);
        let started = Instant::now();
        for _ in 0..50 {
            read(&gate.ticket(), 1, 16 * KIB).await;
        }
        let took = started.elapsed();
        assert!(
            ABOUT_A_SECOND.contains(&took),
            "50 个文件共 800 KiB 用了 {took:?}"
        );
    }

    /// 几路共用一个总量：两路各读 800 KiB，总共 1600 KiB，限额 800 KiB/s 时同样约一秒；各路轮流读，
    /// 不会一路读完另一路才开始。
    #[tokio::test]
    async fn concurrent_readers_share_one_total() {
        let gate = limited(800 * KIB);
        let first = gate.ticket();
        let second = gate.ticket();
        let started = Instant::now();
        let (a, b) = tokio::join!(read(&first, 50, 16 * KIB), read(&second, 50, 16 * KIB));
        let took = started.elapsed();
        assert!(
            ABOUT_A_SECOND.contains(&took),
            "两路合计 1600 KiB 用了 {took:?}"
        );
        let gap = a.abs_diff(b);
        assert!(gap < Duration::from_millis(200), "两路先后差了 {gap:?}");
    }

    /// 限额改宽或取消时，正在等的立刻按新限额走，不必等完旧限额算出的时长。
    #[tokio::test]
    async fn changing_the_limit_wakes_waiting_readers() {
        let gate = limited(16 * KIB);
        let ticket = gate.ticket();
        // 一秒的起步额度用掉，再欠下 64 KiB：按 16 KiB/s 要等四秒。
        ticket.admit().await;
        ticket.charge(80 * KIB);
        let started = Instant::now();
        let waiting = tokio::spawn({
            let ticket = gate.ticket();
            async move {
                ticket.charge(0);
                ticket.admit().await;
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiting.is_finished(), "限额改之前应在等");
        gate.set_limit(None);
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("取消限速后应立即放行")
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(gate.limit(), None);
    }

    /// 限得低时同时下载的文件数按限额除以每条连接的最低速度封顶：设置页最低的 0.1 MB/s 只剩 3 个，限得再低也
    /// 留 1 个；限额够宽或不限速时按原样。
    #[test]
    fn a_low_limit_caps_how_many_files_download_at_once() {
        assert_eq!(limited(104_858).capped_concurrency(64), 3);
        assert_eq!(limited(1).capped_concurrency(64), 1);
        assert_eq!(limited(KIB << 10).capped_concurrency(64), 32);
        assert_eq!(limited(4 * (KIB << 10)).capped_concurrency(64), 64);
        assert_eq!(DownloadGate::new().capped_concurrency(64), 64);
    }

    /// 立刻占得上的名额；要等就是有错。
    async fn seat_now(gate: &Arc<DownloadGate>) -> Seat {
        let queued = AtomicUsize::new(0);
        let seat = tokio::time::timeout(Duration::from_millis(100), gate.seat(&queued))
            .await
            .expect("应立刻占上名额");
        assert_eq!(queued.load(Ordering::Relaxed), 0, "立刻占上的不算排队");
        seat
    }

    /// 在后台等一个名额，占上后交回；等到之前任务一直没完成。
    fn wait_for_seat(gate: &Arc<DownloadGate>) -> tokio::task::JoinHandle<Seat> {
        queue_for_seat(gate, Arc::default())
    }

    /// 同 [`wait_for_seat`]，排队期间记在 `queued` 上。
    fn queue_for_seat(
        gate: &Arc<DownloadGate>,
        queued: Arc<AtomicUsize>,
    ) -> tokio::task::JoinHandle<Seat> {
        let gate = gate.clone();
        tokio::spawn(async move { gate.seat(&queued).await })
    }

    /// 最多等一秒拿到后台等着的那个名额。
    async fn seated(waiting: tokio::task::JoinHandle<Seat>, why: &str) -> Seat {
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect(why)
            .expect("等名额的任务不该失败")
    }

    /// 限速时同时占着的连接按限额除以每条连接的最低速度封顶，名额按来的先后发：两个名额占满时后来的两个排队，
    /// 让出一个只放排在前面的那个进来。
    #[tokio::test]
    async fn seats_are_capped_and_handed_out_in_arrival_order() {
        let gate = limited(2 * CONNECTION_FLOOR_BYTES_PER_SEC);
        let first = seat_now(&gate).await;
        let second = seat_now(&gate).await;
        let third = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let fourth = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(gate.connections(), 2);
        assert!(
            !third.is_finished() && !fourth.is_finished(),
            "名额占满时后来的要等"
        );

        drop(first);
        let third = seated(third, "让出的名额应给排在前面的").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!fourth.is_finished(), "只让出一个名额，排在后面的接着等");
        assert_eq!(gate.connections(), 2);

        drop(second);
        let fourth = seated(fourth, "再让出一个就轮到它").await;
        drop((third, fourth));
        assert_eq!(gate.connections(), 0);
    }

    /// 排在前面的不等了（请求被取消、任务暂停），后面的照样轮得到，不会被一个空位置挡住。
    #[tokio::test]
    async fn a_waiter_that_gives_up_does_not_block_the_queue() {
        let gate = limited(CONNECTION_FLOOR_BYTES_PER_SEC);
        let only = seat_now(&gate).await;
        let quitter = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let next = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(20)).await;
        quitter.abort();
        assert!(quitter.await.unwrap_err().is_cancelled());

        drop(only);
        let next = seated(next, "不等了的那个让出了队头").await;
        assert_eq!(gate.connections(), 1);
        drop(next);
    }

    /// 取消限速时等名额的立刻都放进来；不限速时名额照记不拦，转为限速后先前占着的照样算数，让出到限额以下才再发。
    #[tokio::test]
    async fn seats_follow_limit_changes_and_count_while_unlimited() {
        let gate = limited(CONNECTION_FLOOR_BYTES_PER_SEC);
        let only = seat_now(&gate).await;
        let waiting = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        gate.set_limit(None);
        let mut seats = vec![only, seated(waiting, "取消限速后应立刻占上").await];
        for _ in 0..3 {
            seats.push(seat_now(&gate).await);
        }
        assert_eq!(gate.connections(), 5, "不限速时照样记数");

        gate.set_limit(NonZeroU64::new(2 * CONNECTION_FLOOR_BYTES_PER_SEC));
        let late = wait_for_seat(&gate);
        seats.truncate(2);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !late.is_finished(),
            "不限速时占上的照样算数，没让出到限额以下不再发"
        );
        seats.pop();
        let late = seated(late, "让出到限额以下就轮到它").await;
        assert_eq!(gate.connections(), 2);
        drop((seats, late));
    }

    /// 占着名额的连接一个字节都没读、别的请求排着队时，闸前等着的累计时长不涨：没有读取被限速拦住，停滞截止与
    /// 卡死检测照常判。排队的请求记在请求方给的计数上，占上或不等了就减回。
    #[tokio::test]
    async fn waiting_for_a_seat_is_not_held() {
        let gate = limited(CONNECTION_FLOOR_BYTES_PER_SEC);
        let only = seat_now(&gate).await;
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));
        let waiting = queue_for_seat(&gate, first.clone());
        let quitter = queue_for_seat(&gate, second.clone());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(gate.held(), Duration::ZERO, "排队等名额不算在闸前等");
        assert_eq!(
            (
                first.load(Ordering::Relaxed),
                second.load(Ordering::Relaxed)
            ),
            (1, 1)
        );

        quitter.abort();
        assert!(quitter.await.unwrap_err().is_cancelled());
        assert_eq!(second.load(Ordering::Relaxed), 0, "不等了就不算排队");
        drop(only);
        let _seat = seated(waiting, "让出后应轮到它").await;
        assert_eq!(first.load(Ordering::Relaxed), 0, "占上了就不算排队");
        assert_eq!(gate.held(), Duration::ZERO);
    }

    /// 立刻拿得到的富余名额；要等就是有错。
    async fn spare_now(gate: &Arc<DownloadGate>, cap: usize) -> Seat {
        tokio::time::timeout(Duration::from_millis(100), gate.spare(cap))
            .await
            .expect("应立刻拿到富余名额")
    }

    /// 在后台等一个富余名额。
    fn wait_for_spare(gate: &Arc<DownloadGate>, cap: usize) -> tokio::task::JoinHandle<Seat> {
        let gate = gate.clone();
        tokio::spawn(async move { gate.spare(cap).await })
    }

    /// 富余名额给到占着的连接合计到上限为止，正常请求照样占得上；有连接让出就按来的先后叫醒等富余的。
    #[tokio::test]
    async fn spare_seats_stop_at_the_cap_and_wake_in_order() {
        let gate = Arc::new(DownloadGate::new());
        let normal = seat_now(&gate).await;
        let spare = spare_now(&gate, 2).await;
        assert_eq!(gate.connections(), 2);
        let first = wait_for_spare(&gate, 2);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let second = wait_for_spare(&gate, 2);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !first.is_finished() && !second.is_finished(),
            "合计到上限时不再给富余"
        );
        let extra = seat_now(&gate).await;
        assert_eq!(gate.connections(), 3, "等富余的不挡正常请求");

        drop((normal, extra));
        let first = seated(first, "让出后先来的拿到富余").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!second.is_finished(), "合计又到上限，后来的接着等");
        drop(spare);
        let second = seated(second, "再让出一个就轮到它").await;
        drop((first, second));
        assert_eq!(gate.connections(), 0);
    }

    /// 等富余的被丢弃不留痕迹：不占名额、不挡排在后面的，也不算进文件排队等名额的计数。
    #[tokio::test]
    async fn a_dropped_spare_wait_leaves_no_trace() {
        let gate = Arc::new(DownloadGate::new());
        let held = seat_now(&gate).await;
        let quitter = wait_for_spare(&gate, 1);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let next = wait_for_spare(&gate, 1);
        tokio::time::sleep(Duration::from_millis(20)).await;
        quitter.abort();
        assert!(quitter.await.unwrap_err().is_cancelled());
        assert_eq!(gate.connections(), 1);

        drop(held);
        let next = seated(next, "丢弃的那个让出了队头").await;
        assert_eq!(gate.connections(), 1);
        drop(next);
        assert_eq!(gate.connections(), 0);
        assert!(gate.lock().spare_queue.is_empty());
    }

    /// 限速时富余上限再按限额封顶，等名额的正常请求排在等富余的前面。
    #[tokio::test]
    async fn a_limit_caps_spare_seats_and_normal_waiters_go_first() {
        let gate = limited(2 * CONNECTION_FLOOR_BYTES_PER_SEC);
        let first = seat_now(&gate).await;
        let second = seat_now(&gate).await;
        let spare = wait_for_spare(&gate, 64);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let normal = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!spare.is_finished(), "限额只容两条连接");

        drop(first);
        let normal = seated(normal, "让出的名额先给正常请求").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!spare.is_finished(), "正常请求后来也排在等富余的前面");
        drop(second);
        let spare = seated(spare, "再让出一个才轮到富余").await;
        drop((normal, spare));
    }

    /// 名额的号取此刻没人用的最小号，放下的号给下一个来占的复用。
    #[tokio::test]
    async fn seats_take_the_lowest_free_number_and_reuse_released_ones() {
        let gate = Arc::new(DownloadGate::new());
        let first = seat_now(&gate).await;
        let second = seat_now(&gate).await;
        let third = seat_now(&gate).await;
        assert_eq!((first.number(), second.number(), third.number()), (0, 1, 2));

        drop(second);
        let refill = seat_now(&gate).await;
        assert_eq!(refill.number(), 1, "放下的 1 号是最小的空号");
        drop((first, third));
        let low = seat_now(&gate).await;
        assert_eq!(low.number(), 0);
        drop((refill, low));
        assert_eq!(seat_now(&gate).await.number(), 0);
    }

    /// 限速时排队等到的名额、富余名额与立刻占上的名额共用一套号，同时占着的号不重复。
    #[tokio::test]
    async fn queued_and_spare_seats_share_one_set_of_numbers() {
        let gate = limited(3 * CONNECTION_FLOOR_BYTES_PER_SEC);
        let first = seat_now(&gate).await;
        let spare = spare_now(&gate, 64).await;
        let third = seat_now(&gate).await;
        let waiting = wait_for_seat(&gate);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "限额只容三条连接");

        drop(first);
        let queued = seated(waiting, "让出后应轮到它").await;
        let mut numbers = vec![spare.number(), third.number(), queued.number()];
        numbers.sort_unstable();
        assert_eq!(numbers, vec![0, 1, 2]);
        assert_eq!(queued.number(), 0, "排队等到的拿让出的 0 号");
    }

    /// 从不限速转为限速时，不限速期间读的字节不追账。
    #[tokio::test]
    async fn turning_the_limit_on_does_not_bill_earlier_reads() {
        let gate = Arc::new(DownloadGate::new());
        let ticket = gate.ticket();
        read(&ticket, 100, 1 << 20).await;
        gate.set_limit(NonZeroU64::new(16 * KIB));
        let took = read(&ticket, 1, 16 * KIB).await;
        assert!(took < Duration::from_millis(100), "{took:?}");
    }

    /// 在等的那一路被丢弃，等的时长照样收尾，不会一直算下去。
    #[tokio::test]
    async fn a_dropped_wait_stops_counting_as_held() {
        let gate = limited(16 * KIB);
        let ticket = gate.ticket();
        ticket.admit().await;
        ticket.charge(160 * KIB);
        let _ = tokio::time::timeout(Duration::from_millis(100), ticket.admit()).await;
        let held = gate.held();
        assert!(held >= Duration::from_millis(90), "{held:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(gate.held(), held, "没人在等时累计时长不再涨");
    }

    /// 包住一个自己读的下载：推进它之前先过闸，回调里记账，整体同样按限额走。
    #[tokio::test]
    async fn paced_downloads_are_held_back_between_polls() {
        let gate = limited(400 * KIB);
        let ticket = gate.ticket();
        let started = Instant::now();
        let download = async {
            for _ in 0..50 {
                // 每一块都要让出一次，才轮得到外面的闸：真实的下载在等网络时也会让出。
                tokio::task::yield_now().await;
                ticket.charge(16 * KIB);
            }
        };
        ticket.pace(download).await;
        let took = started.elapsed();
        assert!(ABOUT_A_SECOND.contains(&took), "800 KiB 用了 {took:?}");
    }
}
