//! 下载进度上报。
//!
//! [`DownloadProgress`] 是暴露给前端进度条的快照结构；`ProgressReporter` 是引擎内部的
//! 累加器（原子计数 + 采样器），通过 [`tokio::sync::watch`] 把快照推给观察者。
//!
//! 字节有两套计数，各司其职：
//!
//! - 有效字节（快照里的 `bytes`）：一批里已经就绪的字节。成功或本就完整而跳过的文件按其实际
//!   大小计入，续传复用的分片计入；失败的尝试、被丢弃的分片一律退回。因此它不会因重传而虚高，
//!   一批全部成功时恰等于 `total_bytes`，用来画进度条与「已下载 / 总量」文案。
//! - 传输字节（快照里的 `transferred`）：网络上实际读到的字节，重试会重复累加。用来算速度，
//!   也是任务结束后报给玩家的实际传输量；画进度不能用它。
//!
//! 重传时传输字节比有效字节多，差额批次结束时记一条日志；跳过完整文件时有效字节比传输字节多，
//! 补全类批次能差出几百 MB，所以「下了多少」只能看传输字节。曾经只有传输字节一套计数，界面拿它
//! 当完成度，于是出现过「100% · 1.06 GB / 1.04 GB」——分子比分母还大。
//!
//! `total_bytes` 是这一批任务声明大小之和，只在每个任务都声明了大小时才有值。
//! 速度由独立采样任务按固定间隔对传输字节增量做 EWMA 平滑得到。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::MissedTickBehavior;

use crate::gate::{DownloadGate, GateTicket};
use crate::merge::MergedProgress;
use crate::pause::PauseSwitch;
use crate::watchdog::{Carrier, LinkMeter, Occupancy};

/// 面向前端进度条的进度快照。字段语义见模块文档。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DownloadProgress {
    /// 总任务（文件）数。
    pub total: u64,
    /// 已结束任务数（成功与最终失败都计入，故最终必达 `total`）。
    pub finished: u64,
    /// 有效字节：已就绪的字节，失败的尝试会被退回，不含重传。
    pub bytes: u64,
    /// 本批任务声明大小之和；有任一任务大小未知时为 `None`（总量无从得知，不能拿部分和冒充）。
    pub total_bytes: Option<u64>,
    /// 传输字节：网络上实际读到的字节，含重传，跳过的文件与复用的分片不算；批内只增不减。
    /// 打包、备份这些本地任务借这个结构报进度，没有网络传输，恒为 0。
    pub transferred: u64,
    /// 瞬时速度，字节/秒（按实际传输字节做 EWMA 平滑）。
    pub speed: u64,
}

/// 引擎内部的进度累加器。可廉价克隆（内部 `Arc`），供多个下载任务共享同一组计数。
#[derive(Clone)]
pub(crate) struct ProgressReporter {
    inner: Arc<ReporterInner>,
}

struct ReporterInner {
    tally: Arc<Tally>,
    sink: Sink,
}

/// 一批的快照推到哪里。
enum Sink {
    /// 没有观察者：推送皆为空操作。
    Silent,
    /// 这一批自己的观察者。
    Own(watch::Sender<DownloadProgress>),
    /// 并进组里的合并进度，由组加总后推给组的观察者。
    Group(Arc<MergedProgress>),
}

/// 一批的计数。单独成块是为了让组的合并进度只持有计数、不持有推送目标，两边不互相引用。
pub(crate) struct Tally {
    total: u64,
    total_bytes: Option<u64>,
    finished: AtomicU64,
    effective: AtomicU64,
    transferred: AtomicU64,
    speed: AtomicU64,
    /// 这一批已收尾，计数不会再变。
    closed: AtomicBool,
}

impl Tally {
    fn new(total: u64, total_bytes: Option<u64>) -> Self {
        Self {
            total,
            total_bytes,
            finished: AtomicU64::new(0),
            effective: AtomicU64::new(0),
            transferred: AtomicU64::new(0),
            speed: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    fn snapshot(&self) -> DownloadProgress {
        DownloadProgress {
            total: self.total,
            finished: self.finished.load(Ordering::Relaxed),
            bytes: self.effective.load(Ordering::Relaxed),
            total_bytes: self.total_bytes,
            transferred: self.transferred.load(Ordering::Relaxed),
            speed: self.speed.load(Ordering::Relaxed),
        }
    }

    /// 这一批在组的合并进度里占的那一份，`total_bytes` 恒有值。
    ///
    /// 没声明总量的批按此刻的有效字节算，合并的总量才能一直有值。收尾之后总量与文件数改按最终结果算：
    /// 失败的文件不再占着声明的大小，换备用地址另起一批重下它时就不会被算两遍。
    pub(crate) fn share(&self) -> DownloadProgress {
        let own = self.snapshot();
        if self.closed.load(Ordering::Acquire) {
            DownloadProgress {
                total: own.finished,
                total_bytes: Some(own.bytes),
                ..own
            }
        } else {
            DownloadProgress {
                total_bytes: Some(own.total_bytes.unwrap_or(own.bytes)),
                ..own
            }
        }
    }
}

impl ReporterInner {
    fn publish(&self) {
        match &self.sink {
            Sink::Silent => {}
            // send_replace 无视有无接收者都成功；观察者随时能借到最新快照。
            Sink::Own(sender) => {
                let _ = sender.send_replace(self.tally.snapshot());
            }
            Sink::Group(merge) => merge.publish(),
        }
    }
}

impl ProgressReporter {
    /// 新建累加器。`sender` 为 `None` 时所有 publish 皆为空操作（无观察者、不起采样器）。
    pub(crate) fn new(
        total: u64,
        total_bytes: Option<u64>,
        sender: Option<watch::Sender<DownloadProgress>>,
    ) -> Self {
        let sink = sender.map_or(Sink::Silent, Sink::Own);
        Self::with_sink(Arc::new(Tally::new(total, total_bytes)), sink)
    }

    /// 新建组里一批的累加器：组还没 seal 时并进组的合并进度，不看 `sender`；已 seal 时同 [`new`](Self::new)。
    pub(crate) fn joined(
        total: u64,
        total_bytes: Option<u64>,
        sender: Option<watch::Sender<DownloadProgress>>,
        merge: &Arc<MergedProgress>,
    ) -> Self {
        let tally = Arc::new(Tally::new(total, total_bytes));
        let sink = if !merge.enlist(&tally) {
            sender.map_or(Sink::Silent, Sink::Own)
        } else if merge.has_sender() {
            Sink::Group(merge.clone())
        } else {
            Sink::Silent
        };
        Self::with_sink(tally, sink)
    }

    fn with_sink(tally: Arc<Tally>, sink: Sink) -> Self {
        Self {
            inner: Arc::new(ReporterInner { tally, sink }),
        }
    }

    /// 网络上读到 `n` 字节：传输与有效两套计数同时前进。
    fn transferred(&self, n: u64) {
        self.inner.tally.transferred.fetch_add(n, Ordering::Relaxed);
        self.inner.tally.effective.fetch_add(n, Ordering::Relaxed);
    }

    /// 计入 `n` 个不经网络就已就绪的字节（跳过的完整文件、复用的分片）。
    fn credit(&self, n: u64) {
        self.inner.tally.effective.fetch_add(n, Ordering::Relaxed);
    }

    /// 退回 `n` 个有效字节。传输计数不动——那笔流量真的走过网线。
    ///
    /// 用 saturating 而非直接 fetch_sub：无符号数一旦下溢会翻成天文数字，进度条会瞬间冲满。
    fn rewind(&self, n: u64) {
        if n == 0 {
            return;
        }
        let _ = self.inner.tally.effective.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |current| Some(current.saturating_sub(n)),
        );
    }

    /// 标记一个文件任务结束（成功或最终失败），并立即推送一次快照。
    pub(crate) fn finish_file(&self) {
        self.inner.tally.finished.fetch_add(1, Ordering::Relaxed);
        self.inner.publish();
    }

    /// 一次标记 `n` 个文件结束并推送一次快照。批量池收尾时用它补记先前因可能重试而没计的失败文件。
    pub(crate) fn finish_files(&self, n: u64) {
        if n == 0 {
            return;
        }
        self.inner.tally.finished.fetch_add(n, Ordering::Relaxed);
        self.inner.publish();
    }

    /// 主动推送一次当前快照（用于开始时把 `total` 先发给观察者）。
    pub(crate) fn publish(&self) {
        self.inner.publish();
    }

    /// 是否配置了观察者。无观察者则无需起采样任务。
    pub(crate) fn has_sender(&self) -> bool {
        !matches!(self.inner.sink, Sink::Silent)
    }

    /// 本批累计的有效字节。
    pub(crate) fn effective_bytes(&self) -> u64 {
        self.inner.tally.effective.load(Ordering::Relaxed)
    }

    /// 本批累计的传输字节（含重传）。
    pub(crate) fn transferred_bytes(&self) -> u64 {
        self.inner.tally.transferred.load(Ordering::Relaxed)
    }

    /// 本批采样器最近一次算出的速度。
    #[cfg(test)]
    pub(crate) fn speed(&self) -> u64 {
        self.inner.tally.speed.load(Ordering::Relaxed)
    }

    /// 起一个后台采样任务，按 `interval` 计算并推送速度。返回句柄供池在结束时 abort。
    pub(crate) fn spawn_sampler(&self, interval: Duration) -> tokio::task::JoinHandle<()> {
        let inner = self.inner.clone();
        tokio::spawn(async move { sample_loop(inner, interval).await })
    }

    /// 收尾：速度归零并推送最终快照（此时 `finished` 应已达 `total`）。
    pub(crate) fn finalize(&self) {
        self.inner.tally.speed.store(0, Ordering::Relaxed);
        self.inner.tally.closed.store(true, Ordering::Release);
        self.inner.publish();
    }
}

/// 单个文件对有效字节的记账。
///
/// 每个文件记下自己已经计入了多少有效字节，于是任何一条失败路径（传输中断、校验不过、放弃分片、
/// 换源）都不必各自记得退回多少：新一次尝试开始时整笔退回，文件落定时对齐为实际大小，失败时清零。
/// 克隆共享同一份记账，供并发的分片任务使用。
#[derive(Clone)]
pub(crate) struct FileProgress {
    reporter: Option<ProgressReporter>,
    credited: Arc<AtomicU64>,
    /// 该文件在网络上读到的原始字节：只增不减，不随 reset 退回，有没有观察者都计。
    /// 吞吐看门狗读它算速度；有效字节会随换终点、重试退回，拿它算速度会算出负数。
    wire: Arc<AtomicU64>,
    /// 该文件在链路计量里的编号，克隆出的分片共用：同一个文件的几路算一家。
    id: u64,
    /// 整条下载链路的计量，该文件读到的字节与占的连接都计入。
    link: Arc<LinkMeter>,
    /// 该文件的每一路读下一块之前都要过的闸。
    gate: Arc<DownloadGate>,
    /// 该文件所属任务的暂停开关；不能暂停的下载为 `None`。
    pause: Option<Arc<PauseSwitch>>,
    /// 该文件此刻在下载闸上排队等连接名额的请求数，克隆出的分片共用，见 `DownloadGate::seat`。
    queued: Arc<AtomicUsize>,
}

impl FileProgress {
    /// 挂到批次累加器、链路计量、下载闸与暂停开关上；`reporter` 为 `None` 时有效字节记账都是空操作，原始字节照计。
    pub(crate) fn on_link(
        reporter: Option<&ProgressReporter>,
        link: Arc<LinkMeter>,
        gate: Arc<DownloadGate>,
        pause: Option<Arc<PauseSwitch>>,
    ) -> Self {
        Self {
            reporter: reporter.cloned(),
            credited: Arc::new(AtomicU64::new(0)),
            wire: Arc::new(AtomicU64::new(0)),
            id: link.enroll(),
            link,
            gate,
            pause,
            queued: Arc::default(),
        }
    }

    /// 独占一条链路、不限速的文件，供不关心链路计量的单元测试用。
    #[cfg(test)]
    pub(crate) fn new(reporter: Option<&ProgressReporter>) -> Self {
        Self::on_link(reporter, Arc::default(), Arc::default(), None)
    }

    /// 挂在 `link` 上、不限速的文件，供关心链路计量、不关心限速的单元测试用。
    #[cfg(test)]
    pub(crate) fn on_test_link(link: Arc<LinkMeter>) -> Self {
        Self::on_link(None, link, Arc::default(), None)
    }

    /// 落樱自己让读取停着的累计时长：下载闸前等着的（见 [`DownloadGate::held`]）加上任务暂停着的
    /// （见 [`PauseSwitch::held`]）。
    pub(crate) fn held(&self) -> std::time::Duration {
        let paused = self
            .pause
            .as_ref()
            .map_or(std::time::Duration::ZERO, |pause| pause.held());
        self.gate.held() + paused
    }

    /// 该文件排队等连接名额的计数，给为它发请求的路由用：排队时记在这里。
    pub(crate) fn seat_queue(&self) -> Arc<AtomicUsize> {
        self.queued.clone()
    }

    /// 该文件此刻有没有请求在排队等连接名额。
    pub(crate) fn queued_for_seat(&self) -> bool {
        self.queued.load(Ordering::Relaxed) > 0
    }

    /// 该文件迄今在网络上读到的原始字节。
    pub(crate) fn wire_bytes(&self) -> u64 {
        self.wire.load(Ordering::Relaxed)
    }

    /// 整条链路迄今读到的原始字节。
    pub(crate) fn link_bytes(&self) -> u64 {
        self.link.wire_bytes()
    }

    /// 整条链路最近 `horizon` 里每条在读的连接分到的速度峰值，见 [`LinkMeter::share_peak`]。
    pub(crate) fn link_share_peak(
        &self,
        every: std::time::Duration,
        horizon: std::time::Duration,
    ) -> Option<u64> {
        self.link.share_peak(every, horizon)
    }

    /// 该文件此刻在链路上占着的连接，与整条链路的连接数。
    pub(crate) fn occupancy(&self) -> Occupancy {
        self.link.occupancy(self.id)
    }

    /// 开始在 `carrier` 上读一条响应体；返回的守卫释放即下线。走守卫是因为读响应体的路径上有好几处
    /// 提前返回，漏减一次，这条链路此后每个传输的份额都会偏低。守卫带着这一路在下载闸上的票。
    pub(crate) fn open_stream(&self, carrier: Carrier) -> OpenStream {
        self.link.stream_opened(self.id, &carrier);
        OpenStream {
            link: self.link.clone(),
            file: self.id,
            carrier,
            ticket: self.gate.ticket(),
        }
    }

    /// 网络上为该文件读到 `n` 字节。
    pub(crate) fn transferred(&self, n: u64) {
        self.wire.fetch_add(n, Ordering::Relaxed);
        self.link.transferred(n);
        if let Some(reporter) = &self.reporter {
            reporter.transferred(n);
            self.credited.fetch_add(n, Ordering::Relaxed);
        }
    }

    /// 该文件有 `n` 字节不经网络就已就绪（续传复用的分片）。
    pub(crate) fn reused(&self, n: u64) {
        if let Some(reporter) = &self.reporter {
            reporter.credit(n);
            self.credited.fetch_add(n, Ordering::Relaxed);
        }
    }

    /// 上一次尝试作废：退回该文件已计入的全部有效字节。只在没有分片任务在跑时调用。
    pub(crate) fn reset(&self) {
        self.settle(0);
    }

    /// 文件落定：把该文件计入的有效字节对齐为 `len`（成功时为文件实际大小，失败时为 0）。
    pub(crate) fn settle(&self, len: u64) {
        let Some(reporter) = &self.reporter else {
            return;
        };
        let previous = self.credited.swap(len, Ordering::Relaxed);
        if len >= previous {
            reporter.credit(len - previous);
        } else {
            reporter.rewind(previous - len);
        }
    }
}

/// 一条正在读的响应体，释放即下线。
pub(crate) struct OpenStream {
    link: Arc<LinkMeter>,
    file: u64,
    carrier: Carrier,
    ticket: GateTicket,
}

impl OpenStream {
    /// 这一路在下载闸上的票：读下一块之前过闸，读到之后记账。
    pub(crate) fn ticket(&self) -> &GateTicket {
        &self.ticket
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        self.link.stream_closed(self.file, &self.carrier);
    }
}

/// 采样循环：每个 tick 用「本区间传输字节增量 × 每秒 tick 数」估算瞬时速度，再做 EWMA 平滑。
async fn sample_loop(inner: Arc<ReporterInner>, interval: Duration) {
    let mut ticker = tokio::time::interval(interval);
    // 采样滞后时直接跳到当前时刻，不追赶补发，避免速度尖刺。
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let per_second = 1000.0 / interval.as_millis().max(1) as f64;
    let mut last_bytes = inner.tally.transferred.load(Ordering::Relaxed);
    let mut ewma = 0.0f64;
    loop {
        ticker.tick().await;
        let current = inner.tally.transferred.load(Ordering::Relaxed);
        let delta = current.saturating_sub(last_bytes);
        last_bytes = current;
        let instant = delta as f64 * per_second;
        ewma = 0.5 * instant + 0.5 * ewma;
        inner.tally.speed.store(ewma as u64, Ordering::Relaxed);
        inner.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reporter(
        total: u64,
        total_bytes: Option<u64>,
    ) -> (ProgressReporter, watch::Receiver<DownloadProgress>) {
        let (tx, rx) = watch::channel(DownloadProgress::default());
        (ProgressReporter::new(total, total_bytes, Some(tx)), rx)
    }

    #[test]
    fn snapshot_reflects_counters() {
        let (reporter, rx) = reporter(3, Some(4096));
        let file = FileProgress::new(Some(&reporter));
        file.transferred(100);
        file.transferred(50);
        reporter.finish_file();
        let snap = *rx.borrow();
        assert_eq!(snap.total, 3);
        assert_eq!(snap.finished, 1);
        assert_eq!(snap.bytes, 150);
        assert_eq!(snap.total_bytes, Some(4096));
        assert_eq!(snap.transferred, 150);
        assert_eq!(reporter.transferred_bytes(), 150);
    }

    #[test]
    fn reset_takes_back_effective_but_not_transferred_bytes() {
        let (reporter, rx) = reporter(1, Some(1000));
        let file = FileProgress::new(Some(&reporter));
        file.transferred(1000);
        // 内容校验不过，整份重下：上一遍的字节不再算进度。
        file.reset();
        file.transferred(1000);
        file.settle(1000);
        reporter.finish_file();

        assert_eq!(
            rx.borrow().bytes,
            1000,
            "有效字节恰为文件大小，坏的那遍被退回"
        );
        assert_eq!(reporter.transferred_bytes(), 2000, "吞吐计数保留两遍传输");
        assert_eq!(
            rx.borrow().transferred,
            2000,
            "快照如实报两遍：那笔流量真的走过网线"
        );
    }

    #[test]
    fn reused_parts_count_as_ready_bytes() {
        let (reporter, rx) = reporter(1, Some(900));
        let file = FileProgress::new(Some(&reporter));
        file.reused(600);
        file.transferred(300);
        file.settle(900);
        reporter.finish_file();
        assert_eq!(reporter.effective_bytes(), 900);
        assert_eq!(reporter.transferred_bytes(), 300, "复用的分片没走网络");
        assert_eq!(
            (rx.borrow().bytes, rx.borrow().transferred),
            (900, 300),
            "快照里两套计数各报各的"
        );
    }

    #[test]
    fn settle_aligns_to_the_final_size_in_both_directions() {
        let (reporter, _rx) = reporter(2, None);
        let up = FileProgress::new(Some(&reporter));
        // 本就完整而跳过的文件：一个字节没传，落定时按实际大小计入。
        up.settle(4096);
        assert_eq!(reporter.effective_bytes(), 4096);

        let down = FileProgress::new(Some(&reporter));
        down.transferred(700);
        // 最终失败：该文件的贡献清零，别的文件不受影响。
        down.settle(0);
        assert_eq!(reporter.effective_bytes(), 4096);
        assert_eq!(reporter.transferred_bytes(), 700);
    }

    #[test]
    fn rewind_never_underflows_into_a_huge_number() {
        let (reporter, _rx) = reporter(1, None);
        reporter.credit(100);
        reporter.rewind(999_999);
        assert_eq!(reporter.effective_bytes(), 0);
        reporter.rewind(0);
        assert_eq!(reporter.effective_bytes(), 0);
    }

    #[test]
    fn concurrent_chunks_share_one_file_ledger() {
        let (reporter, _rx) = reporter(1, Some(300));
        let file = FileProgress::new(Some(&reporter));
        let chunk = file.clone();
        chunk.transferred(100);
        file.transferred(200);
        file.reset();
        assert_eq!(
            reporter.effective_bytes(),
            0,
            "克隆出的分片记账同属一个文件，一并退回"
        );
    }

    #[test]
    fn wire_bytes_only_grow_and_ignore_reset_reuse_and_reporter() {
        let (reporter, _rx) = reporter(1, Some(5000));
        let file = FileProgress::new(Some(&reporter));
        let chunk = file.clone();
        file.transferred(1000);
        chunk.transferred(500);
        file.reset();
        file.reused(2000);
        file.settle(0);
        assert_eq!(file.wire_bytes(), 1500, "退回与复用都不动原始字节");
        assert_eq!(chunk.wire_bytes(), 1500, "克隆共享同一份计数");

        let bare = FileProgress::new(None);
        bare.transferred(7);
        bare.transferred(0);
        bare.reset();
        assert_eq!(bare.wire_bytes(), 7, "没有观察者也照计");
    }

    #[test]
    fn files_on_one_link_add_up_and_streams_close_on_drop() {
        let link = Arc::new(LinkMeter::default());
        let first = FileProgress::on_test_link(link.clone());
        let second = FileProgress::on_test_link(link.clone());
        first.transferred(1000);
        second.transferred(24);
        // 重置只退回有效字节：链路上真走过的字节不随文件的重试退回。
        first.reset();
        assert_eq!(first.link_bytes(), 1024);
        assert_eq!(first.wire_bytes(), 1000);

        let one = first.open_stream(Carrier::Dedicated);
        let two = first.clone().open_stream(Carrier::Dedicated);
        let three = second.open_stream(Carrier::Dedicated);
        assert_eq!(
            first.occupancy(),
            Occupancy {
                streams: 2,
                own: 2,
                link: 3
            },
            "克隆出的分片算同一个文件的连接"
        );
        assert_eq!(
            second.occupancy(),
            Occupancy {
                streams: 1,
                own: 1,
                link: 3
            }
        );

        drop(one);
        drop(three);
        assert_eq!(
            first.occupancy(),
            Occupancy {
                streams: 1,
                own: 1,
                link: 1
            }
        );
        assert_eq!(
            second.occupancy(),
            Occupancy {
                streams: 0,
                own: 0,
                link: 1
            }
        );
        drop(two);
        assert_eq!(first.occupancy().link, 0);
    }

    #[test]
    fn file_progress_without_reporter_is_inert() {
        let file = FileProgress::new(None);
        file.transferred(10);
        file.reused(5);
        file.settle(99);
        file.reset();
        assert_eq!(file.credited.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn reporter_without_sender_still_counts_but_does_not_publish() {
        let reporter = ProgressReporter::new(2, None, None);
        FileProgress::new(Some(&reporter)).transferred(10);
        reporter.finish_file();
        assert!(!reporter.has_sender());
        assert_eq!(reporter.effective_bytes(), 10);
    }

    #[test]
    fn finalize_zeroes_speed_and_publishes_final_counts() {
        let (reporter, rx) = reporter(1, None);
        let file = FileProgress::new(Some(&reporter));
        file.transferred(4096);
        file.settle(4096);
        reporter.finish_file();
        reporter.finalize();
        let snap = *rx.borrow();
        assert_eq!(snap.finished, 1);
        assert_eq!(snap.total, 1);
        assert_eq!(snap.speed, 0);
        assert_eq!(snap.bytes, 4096);
    }
}
