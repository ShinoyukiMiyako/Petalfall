//! 几批下载合成一组：合用文件名额，进度合成一份。
//!
//! 一个实例的游戏本体、加载器与整合包文件同时下，各是各的一批（失败各算各的、各自收尾重试），但同时在下的文件数
//! 合计不超过一批该有的数，对外也只报一份进度。[`DownloadGroup`] 管的就是这两件事；池经
//! [`DownloadPool::with_group`](crate::DownloadPool::with_group) 加入一组。

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};

use tokio::sync::watch;

use crate::gate::DownloadGate;
use crate::merge::MergedProgress;
use crate::progress::DownloadProgress;

/// 一批下载在组里排在哪一档。没加入组的池不看它。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BatchPriority {
    /// 有后续步骤等着它下完（客户端 jar、库、加载器安装器、Java 运行时）：名额先给它。
    #[default]
    Blocking,
    /// 资源文件：几千个小文件，装好原版要等它们，但没有哪一步单等它。让着 [`Blocking`](Self::Blocking)，排在
    /// [`Bulk`](Self::Bulk) 前面：它们一下就完，跟几百个大文件轮流拿名额反而要陪到最后。
    Assets,
    /// 下完就完了的大批文件（整合包的 Mod）：让着前两档，有 [`BlockingReserve`] 时还占不满名额。
    Bulk,
}

/// 合用文件名额与进度的一组下载，见模块文档。
pub struct DownloadGroup {
    concurrency: usize,
    progress: Arc<MergedProgress>,
    slots: Mutex<Slots>,
}

impl DownloadGroup {
    /// `concurrency` 是组内各批合计的文件并发上限；`progress` 收合并后的进度快照，为 `None` 时组里各批都不报进度。
    pub fn new(concurrency: usize, progress: Option<watch::Sender<DownloadProgress>>) -> Arc<Self> {
        Arc::new(Self {
            concurrency: concurrency.max(1),
            progress: Arc::new(MergedProgress::new(progress)),
            slots: Mutex::new(Slots::default()),
        })
    }

    /// 留出四分之一的名额，[`BatchPriority::Bulk`] 的批在守卫放下之前占不到。
    ///
    /// 文件从大到小派发，Mod 那一批先开工时会立刻占满全部名额，线路慢时一占就是几分钟；不留的话游戏本体与
    /// 加载器的文件要等那几十个大文件下完才轮得到，后面的安装步骤跟着干等。
    pub fn reserve(self: &Arc<Self>) -> BlockingReserve {
        self.settle(|slots| slots.reserves += 1);
        BlockingReserve {
            group: self.clone(),
        }
    }

    /// 这一组的下载都做完了：之后才开始的批不再并进合并的进度，各报各的。名额照旧合用。
    pub fn seal(&self) {
        self.progress.seal();
    }

    /// 组里各批并进去的合并进度。
    pub(crate) fn progress(&self) -> &Arc<MergedProgress> {
        &self.progress
    }

    /// 组内各批合计的文件并发上限。
    pub(crate) fn concurrency(&self) -> usize {
        self.concurrency
    }

    /// 等到能派一个文件再占下一个名额，名额随返回的 [`GroupSlot`] 放下而归还。
    ///
    /// 上限是组的并发与这一轮的 `concurrency` 中较小者再按 `gate` 此刻的限额封顶，限额改了就重新算。
    /// 在下的总数低于上限、又没有更靠前的档在等就放行；[`BatchPriority::Bulk`] 的上限再减去预留（见
    /// [`reserve`](Self::reserve)）。同一档里先来先得。
    ///
    /// 可以随时丢弃：没等到就让出排队的位置，已经分到却还没交出去的名额随之归还。
    pub(crate) async fn take(
        self: &Arc<Self>,
        gate: &Arc<DownloadGate>,
        concurrency: usize,
        priority: BatchPriority,
    ) -> GroupSlot {
        let waiting = self.enqueue(gate.clone(), concurrency, priority);
        loop {
            // 先拿到限额变化的通知再分名额：分完到开始等之间限额改了也叫得醒。
            let mut changed = pin!(gate.limit_changed());
            changed.as_mut().enable();
            self.settle(|_| {});
            let granted = tokio::select! {
                () = waiting.granted() => true,
                () = changed => false,
            };
            if granted {
                return waiting.into_slot();
            }
        }
    }

    fn enqueue(
        self: &Arc<Self>,
        gate: Arc<DownloadGate>,
        concurrency: usize,
        priority: BatchPriority,
    ) -> Waiting<'_> {
        let mut slots = self.lock();
        let id = slots.next_id;
        slots.next_id += 1;
        slots.waiting.push(Waiter {
            id,
            priority,
            gate,
            concurrency,
            granted: false,
            waker: None,
        });
        Waiting {
            group: self,
            id,
            taken: false,
        }
    }

    /// 改了名额的状态之后按新状态把能放行的都放行，持锁之外再叫醒它们。
    fn settle(&self, change: impl FnOnce(&mut Slots)) {
        let woken = {
            let mut slots = self.lock();
            change(&mut slots);
            slots.hand_out(self.concurrency)
        };
        for waker in woken {
            waker.wake();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slots> {
        // 里面只有计数与排队表，每处改动都不跨越可能 panic 的调用，持锁的人中途 panic 也不会留下改了一半的状态。
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 组里的名额账。
#[derive(Default)]
struct Slots {
    /// 在下的文件数，含已经分到、还没交给等待者的名额。
    busy: usize,
    /// 活着的 [`BlockingReserve`] 个数。
    reserves: usize,
    next_id: u64,
    /// 等名额的，按来的先后排；分到名额的留到等待者取走或不等了才移出。
    waiting: Vec<Waiter>,
}

impl Slots {
    /// 按来的先后把能放行的等待者都放行，交回要叫醒的。
    ///
    /// 每个等待者按自己的上限算：上限小、此刻还轮不到的不挡后面上限大的。
    fn hand_out(&mut self, group_concurrency: usize) -> Vec<Waker> {
        let mut woken = Vec::new();
        let reserved = self.reserves > 0;
        for priority in [
            BatchPriority::Blocking,
            BatchPriority::Assets,
            BatchPriority::Bulk,
        ] {
            let mut still_waiting = false;
            for waiter in self
                .waiting
                .iter_mut()
                .filter(|waiter| !waiter.granted && waiter.priority == priority)
            {
                let cap = waiter
                    .gate
                    .capped_concurrency(group_concurrency.min(waiter.concurrency));
                let room = match priority {
                    BatchPriority::Bulk if reserved => cap - cap / 4,
                    _ => cap,
                };
                if self.busy < room {
                    self.busy += 1;
                    waiter.granted = true;
                    woken.extend(waiter.waker.take());
                } else {
                    still_waiting = true;
                }
            }
            if still_waiting {
                break;
            }
        }
        woken
    }
}

struct Waiter {
    id: u64,
    priority: BatchPriority,
    gate: Arc<DownloadGate>,
    concurrency: usize,
    granted: bool,
    waker: Option<Waker>,
}

/// 排在队里的一个等待者；放下时移出队列，分到了却没取走的名额随之归还。
struct Waiting<'a> {
    group: &'a Arc<DownloadGroup>,
    id: u64,
    taken: bool,
}

impl Waiting<'_> {
    /// 分到名额时完成。
    fn granted(&self) -> impl Future<Output = ()> + '_ {
        poll_fn(move |cx| {
            let mut slots = self.group.lock();
            let waiter = slots
                .waiting
                .iter_mut()
                .find(|waiter| waiter.id == self.id)
                .expect("等待者放下之前一直在队里");
            if waiter.granted {
                Poll::Ready(())
            } else {
                waiter.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        })
    }

    fn into_slot(mut self) -> GroupSlot {
        self.taken = true;
        GroupSlot(self.group.clone())
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let (id, taken) = (self.id, self.taken);
        self.group.settle(|slots| {
            let at = slots
                .waiting
                .iter()
                .position(|waiter| waiter.id == id)
                .expect("等待者放下之前一直在队里");
            let waiter = slots.waiting.remove(at);
            if waiter.granted && !taken {
                slots.busy -= 1;
            }
        });
    }
}

/// 一个在下的文件占着的组内名额，放下即归还。
pub(crate) struct GroupSlot(Arc<DownloadGroup>);

impl Drop for GroupSlot {
    fn drop(&mut self) {
        self.0.settle(|slots| slots.busy -= 1);
    }
}

/// [`DownloadGroup::reserve`] 留出的名额，放下即归还。
pub struct BlockingReserve {
    group: Arc<DownloadGroup>,
}

impl Drop for BlockingReserve {
    fn drop(&mut self) {
        self.group.settle(|slots| slots.reserves -= 1);
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;
    use std::pin::Pin;
    use std::task::Context;
    use std::time::Duration;

    use super::*;
    use crate::gate::CONNECTION_FLOOR_BYTES_PER_SEC;

    use BatchPriority::{Assets, Blocking, Bulk};

    type Take<'a> = Pin<Box<dyn Future<Output = GroupSlot> + 'a>>;

    fn take<'a>(
        group: &'a Arc<DownloadGroup>,
        gate: &'a Arc<DownloadGate>,
        priority: BatchPriority,
    ) -> Take<'a> {
        Box::pin(group.take(gate, 64, priority))
    }

    /// 只推一下，分到名额就交出来。
    fn poll_once(take: &mut Take<'_>) -> Option<GroupSlot> {
        match take.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(slot) => Some(slot),
            Poll::Pending => None,
        }
    }

    fn now(
        group: &Arc<DownloadGroup>,
        gate: &Arc<DownloadGate>,
        priority: BatchPriority,
    ) -> GroupSlot {
        poll_once(&mut take(group, gate, priority)).expect("此刻有空名额")
    }

    fn busy(group: &DownloadGroup) -> usize {
        group.lock().busy
    }

    #[test]
    fn batches_together_stay_under_the_cap() {
        let group = DownloadGroup::new(4, None);
        let gate = Arc::new(DownloadGate::new());
        let held = vec![
            now(&group, &gate, Blocking),
            now(&group, &gate, Bulk),
            now(&group, &gate, Blocking),
            now(&group, &gate, Bulk),
        ];
        let mut blocking = take(&group, &gate, Blocking);
        let mut bulk = take(&group, &gate, Bulk);
        assert!(poll_once(&mut blocking).is_none());
        assert!(poll_once(&mut bulk).is_none());
        assert_eq!(busy(&group), 4);

        drop(held);
        assert!(poll_once(&mut blocking).is_some());
        assert!(poll_once(&mut bulk).is_some());
        assert_eq!(busy(&group), 0, "取到的名额随之放下");
    }

    #[test]
    fn round_concurrency_and_gate_limit_lower_the_cap() {
        let group = DownloadGroup::new(8, None);
        let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(
            2 * CONNECTION_FLOOR_BYTES_PER_SEC,
        )));
        let _a = now(&group, &gate, Blocking);
        let _b = now(&group, &gate, Blocking);
        assert!(
            poll_once(&mut take(&group, &gate, Blocking)).is_none(),
            "限额只够两个"
        );

        gate.set_limit(None);
        let mut narrow: Take<'_> = Box::pin(group.take(&gate, 2, Blocking));
        assert!(poll_once(&mut narrow).is_none(), "这一轮只要两个");
        assert!(
            poll_once(&mut take(&group, &gate, Blocking)).is_some(),
            "上限小的不挡后面的"
        );
    }

    #[test]
    fn reserve_keeps_bulk_short_until_dropped() {
        let group = DownloadGroup::new(8, None);
        let gate = Arc::new(DownloadGate::new());
        let reserve = group.reserve();
        let held: Vec<_> = (0..6).map(|_| now(&group, &gate, Bulk)).collect();
        let mut bulk = take(&group, &gate, Bulk);
        assert!(poll_once(&mut bulk).is_none(), "留了四分之一给 Blocking");
        let blocking = now(&group, &gate, Blocking);

        drop(reserve);
        assert!(poll_once(&mut bulk).is_some());
        assert_eq!(busy(&group), 7);
        let last = now(&group, &gate, Bulk);
        assert!(poll_once(&mut take(&group, &gate, Bulk)).is_none());
        drop((held, blocking, last));
    }

    #[test]
    fn tiny_cap_reserves_nothing() {
        let group = DownloadGroup::new(3, None);
        let gate = Arc::new(DownloadGate::new());
        let _reserve = group.reserve();
        let _held: Vec<_> = (0..3).map(|_| now(&group, &gate, Bulk)).collect();
    }

    #[test]
    fn blocking_cuts_in_front_of_bulk() {
        let group = DownloadGroup::new(2, None);
        let gate = Arc::new(DownloadGate::new());
        let first = now(&group, &gate, Bulk);
        let _second = now(&group, &gate, Bulk);
        let mut bulk = take(&group, &gate, Bulk);
        assert!(poll_once(&mut bulk).is_none());
        let mut blocking = take(&group, &gate, Blocking);
        assert!(poll_once(&mut blocking).is_none());

        drop(first);
        assert!(
            poll_once(&mut bulk).is_none(),
            "Blocking 在等，Bulk 先来也让着"
        );
        let _slot = poll_once(&mut blocking).expect("让出的名额给了 Blocking");
    }

    #[test]
    fn assets_go_before_bulk_and_ignore_the_reserve() {
        let group = DownloadGroup::new(4, None);
        let gate = Arc::new(DownloadGate::new());
        let _reserve = group.reserve();
        let held: Vec<_> = (0..3).map(|_| now(&group, &gate, Bulk)).collect();
        let mut bulk = take(&group, &gate, Bulk);
        assert!(
            poll_once(&mut bulk).is_none(),
            "四个里留一个，Bulk 只到三个"
        );
        let _asset = now(&group, &gate, Assets);
        let mut next_asset = take(&group, &gate, Assets);
        assert!(poll_once(&mut next_asset).is_none());

        drop(held);
        assert!(poll_once(&mut next_asset).is_some(), "资源先拿");
        assert!(poll_once(&mut bulk).is_some(), "没有资源在等了才轮到 Bulk");
    }

    #[test]
    fn dropped_waiters_leave_no_trace() {
        let group = DownloadGroup::new(1, None);
        let gate = Arc::new(DownloadGate::new());
        let held = now(&group, &gate, Blocking);
        let mut quitter = take(&group, &gate, Blocking);
        let mut granted_quitter = take(&group, &gate, Blocking);
        let mut bulk = take(&group, &gate, Bulk);
        assert!(poll_once(&mut quitter).is_none());
        assert!(poll_once(&mut granted_quitter).is_none());
        assert!(poll_once(&mut bulk).is_none());

        drop(quitter);
        drop(held);
        // 名额已经分给了排在前面的这一个，它没取走就不等了。
        drop(granted_quitter);
        assert!(
            poll_once(&mut bulk).is_some(),
            "不等了的既不占排队位也不占名额"
        );
        assert_eq!(busy(&group), 0);
        assert!(group.lock().waiting.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn waiters_wake_on_release_reserve_and_limit_change() {
        let wait = Duration::from_secs(5);
        let group = DownloadGroup::new(4, None);
        let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(
            CONNECTION_FLOOR_BYTES_PER_SEC,
        )));
        let held = now(&group, &gate, Blocking);
        let waiter = {
            let (group, gate) = (group.clone(), gate.clone());
            tokio::spawn(async move { group.take(&gate, 64, Blocking).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished());
        gate.set_limit(None);
        let second = tokio::time::timeout(wait, waiter).await.unwrap().unwrap();

        let reserve = group.reserve();
        let third = now(&group, &gate, Blocking);
        let bulk = {
            let (group, gate) = (group.clone(), gate.clone());
            tokio::spawn(async move { group.take(&gate, 64, Bulk).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!bulk.is_finished(), "四个里留一个，Bulk 只到三个");
        drop(reserve);
        let fourth = tokio::time::timeout(wait, bulk).await.unwrap().unwrap();

        let last = {
            let (group, gate) = (group.clone(), gate.clone());
            tokio::spawn(async move { group.take(&gate, 64, Bulk).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!last.is_finished());
        drop(held);
        tokio::time::timeout(wait, last).await.unwrap().unwrap();
        drop((second, third, fourth));
    }
}
