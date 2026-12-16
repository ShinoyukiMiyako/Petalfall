//! 几路下载合成一步。
//!
//! 一个实例的游戏本体、加载器、Java 与整合包文件同时下，界面上只有「下载」一步、一份进度。
//! [`Petalfall::group_downloads`] 交出一份共用文件名额与进度的门面快照，各路都用它装配下载池；[`DownloadStage`] 管这一步
//! 何时报、何时算完：每一路下载开工时 [`hold`](DownloadStage::hold) 一个守卫，最后一个放下，这一步才过去。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use petalfall_download::{CancellationToken, DownloadGroup};
use petalfall_install::InstallPhase;

use crate::event::EventSink;
use crate::facade::{Petalfall, ProgressForward};

/// [`Petalfall::group_downloads`] 的结果：几路下载都用这份快照。放下时补发合并进度的最后一份快照。
pub(crate) struct GroupedDownloads {
    petalfall: Petalfall,
    stop: CancellationToken,
    group: Arc<DownloadGroup>,
    _forward: Option<ProgressForward>,
}

impl GroupedDownloads {
    pub(crate) fn new(
        petalfall: Petalfall,
        stop: CancellationToken,
        group: Arc<DownloadGroup>,
        forward: Option<ProgressForward>,
    ) -> Self {
        Self {
            petalfall,
            stop,
            group,
            _forward: forward,
        }
    }

    /// 挂着合用名额与子取消令牌的门面快照。
    pub(crate) fn petalfall(&self) -> &Petalfall {
        &self.petalfall
    }

    /// 只管这几路的子令牌，交给 [`join_or_stop`](petalfall_download::join_or_stop)。
    pub(crate) fn stop(&self) -> &CancellationToken {
        &self.stop
    }

    /// 这一组的下载步骤，步骤经 `announce` 报。
    pub(crate) fn stage<'a>(
        &self,
        announce: Option<&'a (dyn Fn(InstallPhase) + Send + Sync)>,
    ) -> DownloadStage<'a> {
        DownloadStage {
            announce,
            group: self.group.clone(),
            state: Mutex::default(),
        }
    }
}

/// 「下载」这一步。还有下载在跑时，别的步骤（Forge 排队、执行安装器）报上来先记着，等下载都完了再报最近的那一个：
/// 步骤表是一步接一步的，而这时拖着整个任务的是下载。
pub(crate) struct DownloadStage<'a> {
    announce: Option<&'a (dyn Fn(InstallPhase) + Send + Sync)>,
    group: Arc<DownloadGroup>,
    state: Mutex<StageState>,
}

#[derive(Default)]
struct StageState {
    holds: usize,
    begun: bool,
    pending: Option<InstallPhase>,
}

impl<'a> DownloadStage<'a> {
    /// 一路下载开工，守卫放下算它下完。第一个报出 [`InstallPhase::Downloads`]。
    ///
    /// 几路的守卫要在任何一路开跑之前都拿好：先开跑的那一路要是转眼就完，这一步会提前过去。
    pub(crate) fn hold(&self) -> StageHold<'_> {
        let first = {
            let mut state = self.lock();
            state.holds += 1;
            !std::mem::replace(&mut state.begun, true)
        };
        if first {
            self.report(InstallPhase::Downloads);
        }
        StageHold {
            stage: self,
            group: &self.group,
        }
    }

    /// 还没有哪一路开工。别的任务里嵌着的安装据此知道元数据那一步要不要自己报。
    pub(crate) fn idle(&self) -> bool {
        !self.lock().begun
    }

    /// 进入 `phase`：还有下载在跑时先记着，都完了直接报。
    pub(crate) fn enter(&self, phase: InstallPhase) {
        {
            let mut state = self.lock();
            if state.holds > 0 {
                state.pending = Some(phase);
                return;
            }
        }
        self.report(phase);
    }

    fn release(&self) {
        let pending = {
            let mut state = self.lock();
            state.holds -= 1;
            if state.holds > 0 {
                return;
            }
            state.pending.take()
        };
        self.group.seal();
        if let Some(phase) = pending {
            self.report(phase);
        }
    }

    fn report(&self, phase: InstallPhase) {
        if let Some(announce) = self.announce {
            announce(phase);
        }
    }

    fn lock(&self) -> MutexGuard<'_, StageState> {
        // 锁里只改几个计数，持锁时 panic 也不会留下改了一半的状态。
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 一路下载占着「下载」这一步，放下即算它下完。
#[must_use = "放下就算这一路下完了"]
pub(crate) struct StageHold<'s> {
    stage: &'s DownloadStage<'s>,
    group: &'s Arc<DownloadGroup>,
}

impl StageHold<'_> {
    /// 后面还有步骤等着这一路：别让整合包的文件把名额占满，见 [`DownloadGroup::reserve`]。
    pub(crate) fn reserve(&self) -> petalfall_download::BlockingReserve {
        self.group.reserve()
    }
}

impl Drop for StageHold<'_> {
    fn drop(&mut self) {
        self.stage.release();
    }
}

impl Petalfall {
    /// 派生一份门面快照，经它装配的下载池合用一份文件名额，进度合成一份经 `events` 报；取消令牌换成子令牌，一路失败时
    /// 经 [`GroupedDownloads::stop`] 只停这几路，不碰整个任务。
    pub(crate) fn group_downloads(&self, events: Option<&EventSink>) -> GroupedDownloads {
        let stop = match self.cancel_token() {
            Some(token) => token.child_token(),
            None => CancellationToken::new(),
        };
        let (group, forward) = self.download_group(events);
        let petalfall = self
            .clone()
            .with_cancel(stop.clone())
            .with_download_group(group.clone());
        GroupedDownloads::new(petalfall, stop, group, forward)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::PetalfallConfig;

    use InstallPhase::{Downloads, LoaderProcessors, LoaderQueue, Verify};

    fn stage<'a>(announce: &'a (dyn Fn(InstallPhase) + Send + Sync)) -> DownloadStage<'a> {
        DownloadStage {
            announce: Some(announce),
            group: DownloadGroup::new(4, None),
            state: Mutex::default(),
        }
    }

    fn test_petalfall() -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            PathBuf::from("/data"),
            PathBuf::from("/data/.minecraft"),
        )
    }

    /// 几路同时开工只报一次「下载」，之后再有一路开工也不再报。
    #[test]
    fn first_hold_announces_downloads_once() {
        let seen = Mutex::new(Vec::new());
        let record = |phase: InstallPhase| seen.lock().unwrap().push(phase);
        let stage = stage(&record);
        assert!(stage.idle());

        let first = stage.hold();
        let second = stage.hold();
        assert!(!stage.idle());
        drop(first);
        drop(second);
        let third = stage.hold();
        drop(third);

        assert_eq!(*seen.lock().unwrap(), [Downloads]);
    }

    /// 下载还在跑时进入的步骤先记着，最后一路放下时只报最近的那一步。
    #[test]
    fn steps_entered_during_downloads_wait_for_the_last_hold() {
        let seen = Mutex::new(Vec::new());
        let record = |phase: InstallPhase| seen.lock().unwrap().push(phase);
        let stage = stage(&record);

        let first = stage.hold();
        let second = stage.hold();
        stage.enter(LoaderQueue);
        stage.enter(LoaderProcessors);
        drop(first);
        assert_eq!(*seen.lock().unwrap(), [Downloads]);
        drop(second);

        assert_eq!(*seen.lock().unwrap(), [Downloads, LoaderProcessors]);
    }

    /// 下载都完了之后进入的步骤当场报。
    #[test]
    fn steps_after_all_holds_are_announced_at_once() {
        let seen = Mutex::new(Vec::new());
        let record = |phase: InstallPhase| seen.lock().unwrap().push(phase);
        let stage = stage(&record);

        drop(stage.hold());
        stage.enter(Verify);

        assert_eq!(*seen.lock().unwrap(), [Downloads, Verify]);
    }

    /// 没有记下步骤时，最后一路放下不多报什么。
    #[test]
    fn releasing_without_a_pending_step_announces_nothing() {
        let seen = Mutex::new(Vec::new());
        let record = |phase: InstallPhase| seen.lock().unwrap().push(phase);
        let stage = stage(&record);

        let first = stage.hold();
        let second = stage.hold();
        drop(second);
        drop(first);

        assert_eq!(*seen.lock().unwrap(), [Downloads]);
    }

    /// 停下这几路只取消派生快照上的子令牌，不碰整个任务。
    #[tokio::test]
    async fn stopping_the_group_leaves_the_task_token_alone() {
        let task = CancellationToken::new();
        let petalfall = test_petalfall().with_cancel(task.clone());
        let grouped = petalfall.group_downloads(None);

        grouped.stop().cancel();

        let snapshot = grouped
            .petalfall()
            .cancel_token()
            .expect("快照应挂着子令牌");
        assert!(snapshot.is_cancelled());
        assert!(!task.is_cancelled());
        assert!(!petalfall.cancel_token().unwrap().is_cancelled());
    }

    /// 整个任务取消时，这几路的子令牌跟着取消。
    #[tokio::test]
    async fn cancelling_the_task_stops_the_group() {
        let task = CancellationToken::new();
        let petalfall = test_petalfall().with_cancel(task.clone());
        let grouped = petalfall.group_downloads(None);

        task.cancel();

        assert!(grouped.stop().is_cancelled());
        let snapshot = grouped
            .petalfall()
            .cancel_token()
            .expect("快照应挂着子令牌");
        assert!(snapshot.is_cancelled());
    }
}
