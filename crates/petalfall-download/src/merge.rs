//! 一组下载的合并进度：组里各批的计数加总成一份快照，经组的观察者发出。
//!
//! 每批仍各自累加、各起采样器，只是推送快照时不发给自己的观察者，而是让组把全部成员重新加一遍再发。
//! 成员结束后仍留在组里：它的计数从此不变，合并快照里那一份照算，进度条才不会在某一批下完时倒退。

use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::progress::{DownloadProgress, Tally};

/// 一组下载的合并进度，见模块文档。
pub(crate) struct MergedProgress {
    sender: Option<watch::Sender<DownloadProgress>>,
    state: Mutex<MergeState>,
}

#[derive(Default)]
struct MergeState {
    sealed: bool,
    members: Vec<Arc<Tally>>,
}

impl MergedProgress {
    pub(crate) fn new(sender: Option<watch::Sender<DownloadProgress>>) -> Self {
        Self {
            sender,
            state: Mutex::default(),
        }
    }

    /// 之后才开始的批不再并进来；已经并进来的照旧算。
    pub(crate) fn seal(&self) {
        self.state().sealed = true;
    }

    /// 把一批并进来。组已 seal 时返回 `false`，这一批该各报各的。组没有观察者时不记成员：没人看，加总也白加。
    pub(crate) fn enlist(&self, tally: &Arc<Tally>) -> bool {
        let mut state = self.state();
        if state.sealed {
            return false;
        }
        if self.sender.is_some() {
            state.members.push(tally.clone());
        }
        true
    }

    /// 组有没有观察者。
    pub(crate) fn has_sender(&self) -> bool {
        self.sender.is_some()
    }

    /// 把全部成员加总成一份快照推给组的观察者。
    pub(crate) fn publish(&self) {
        let Some(sender) = &self.sender else {
            return;
        };
        // 在锁内发送：两批同时推送时，后加总的一份不会被先加总的覆盖成旧值。
        let state = self.state();
        let merged = state
            .members
            .iter()
            .map(|tally| tally.share())
            .fold(empty(), add);
        // send_replace 无视有无接收者都成功；观察者随时能借到最新快照。
        let _ = sender.send_replace(merged);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, MergeState> {
        // 锁内只有加总与推送，不会在持锁时 panic；真中毒了说明不变量已坏，照实崩掉。
        self.state.lock().expect("合并进度的锁中毒")
    }
}

fn empty() -> DownloadProgress {
    DownloadProgress {
        total_bytes: Some(0),
        ..DownloadProgress::default()
    }
}

fn add(sum: DownloadProgress, part: DownloadProgress) -> DownloadProgress {
    DownloadProgress {
        total: sum.total + part.total,
        finished: sum.finished + part.finished,
        bytes: sum.bytes + part.bytes,
        total_bytes: Some(sum.total_bytes.unwrap_or(0) + part.total_bytes.unwrap_or(0)),
        transferred: sum.transferred + part.transferred,
        speed: sum.speed + part.speed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::{FileProgress, ProgressReporter};

    fn group() -> (Arc<MergedProgress>, watch::Receiver<DownloadProgress>) {
        let (tx, rx) = watch::channel(DownloadProgress::default());
        (Arc::new(MergedProgress::new(Some(tx))), rx)
    }

    fn joined(
        merge: &Arc<MergedProgress>,
        total: u64,
        total_bytes: Option<u64>,
    ) -> ProgressReporter {
        ProgressReporter::joined(total, total_bytes, None, merge)
    }

    #[test]
    fn two_running_batches_add_up_field_by_field() {
        let (merge, rx) = group();
        let game = joined(&merge, 3, Some(3000));
        let mods = joined(&merge, 2, Some(5000));
        game.publish();
        mods.publish();

        let jar = FileProgress::new(Some(&game));
        jar.transferred(1000);
        jar.settle(1000);
        game.finish_file();
        let a = FileProgress::new(Some(&mods));
        a.reused(500);
        a.transferred(1500);
        a.settle(2000);
        mods.finish_file();

        assert_eq!(
            *rx.borrow(),
            DownloadProgress {
                total: 5,
                finished: 2,
                bytes: 3000,
                total_bytes: Some(8000),
                transferred: 2500,
                speed: 0,
            }
        );
    }

    #[tokio::test]
    async fn merged_speed_is_the_sum_and_drops_to_zero_after_every_batch_finalizes() {
        let (merge, rx) = group();
        let game = joined(&merge, 1, Some(1000));
        let mods = joined(&merge, 1, Some(1000));
        assert!(game.has_sender(), "组里有观察者，每批照起采样器");
        let interval = std::time::Duration::from_millis(10);
        let first = game.spawn_sampler(interval);
        let second = mods.spawn_sampler(interval);
        // 第一个 tick 立即到来，先让两个采样器记下起点。
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        FileProgress::new(Some(&game)).transferred(100_000);
        FileProgress::new(Some(&mods)).transferred(300_000);
        tokio::time::sleep(interval * 2).await;
        // 单线程运行时里 abort 之后采样器不会再动，两批的速度就此定住。
        first.abort();
        second.abort();
        game.publish();
        let (game_speed, mods_speed) = (game.speed(), mods.speed());
        assert!(game_speed > 0 && mods_speed > 0);
        assert_eq!(rx.borrow().speed, game_speed + mods_speed);

        game.finish_file();
        game.finalize();
        assert_eq!(rx.borrow().speed, mods_speed, "还有一批在跑，速度不归零");
        mods.finish_file();
        mods.finalize();
        assert_eq!(rx.borrow().speed, 0);
    }

    #[test]
    fn a_batch_starting_later_grows_the_total() {
        let (merge, rx) = group();
        let game = joined(&merge, 10, Some(10_000));
        game.publish();
        assert_eq!(
            (rx.borrow().total, rx.borrow().total_bytes),
            (10, Some(10_000))
        );

        let mods = joined(&merge, 40, Some(90_000));
        mods.publish();
        assert_eq!(
            (rx.borrow().total, rx.borrow().total_bytes),
            (50, Some(100_000))
        );
    }

    #[test]
    fn a_batch_without_declared_size_counts_its_ready_bytes() {
        let (merge, rx) = group();
        let _game = joined(&merge, 1, Some(4000));
        let loader = joined(&merge, 2, None);
        let installer = FileProgress::new(Some(&loader));
        installer.transferred(700);
        loader.publish();
        assert_eq!(rx.borrow().total_bytes, Some(4700), "总量恒有值");

        installer.transferred(300);
        installer.settle(1000);
        loader.finish_file();
        assert_eq!(rx.borrow().total_bytes, Some(5000));
        assert_eq!(rx.borrow().bytes, 1000);
    }

    #[test]
    fn a_file_refetched_by_a_fallback_batch_is_not_counted_twice() {
        let (merge, rx) = group();
        // 第一批两个文件，其中一个最终失败。
        let first = joined(&merge, 2, Some(3000));
        let ok = FileProgress::new(Some(&first));
        ok.transferred(1000);
        ok.settle(1000);
        first.finish_file();
        let bad = FileProgress::new(Some(&first));
        bad.transferred(1200);
        bad.settle(0);
        first.finish_files(1);
        first.finalize();
        assert_eq!(
            (rx.borrow().total, rx.borrow().finished),
            (2, 2),
            "结束的批按已结束数算"
        );
        assert_eq!(
            rx.borrow().total_bytes,
            Some(1000),
            "结束的批按最终有效字节算，失败文件的声明大小不再计"
        );

        // 换备用地址另起一批重下那个失败的文件。
        let fallback = joined(&merge, 1, Some(2000));
        fallback.publish();
        assert_eq!(rx.borrow().total_bytes, Some(3000));
        let again = FileProgress::new(Some(&fallback));
        again.transferred(2000);
        again.settle(2000);
        fallback.finish_file();
        fallback.finalize();

        let snap = *rx.borrow();
        assert_eq!(snap.bytes, 3000);
        assert_eq!(snap.total_bytes, Some(3000), "完成时恰好满格");
        assert_eq!(snap.transferred, 4200, "白传的那遍照实计入传输");
        assert_eq!((snap.total, snap.finished), (3, 3));
    }

    #[test]
    fn batches_after_seal_report_to_their_own_sender() {
        let (merge, group_rx) = group();
        let running = joined(&merge, 2, Some(2000));
        running.publish();
        merge.seal();

        let (own_tx, own_rx) = watch::channel(DownloadProgress::default());
        let later = ProgressReporter::joined(1, Some(500), Some(own_tx), &merge);
        later.publish();
        FileProgress::new(Some(&later)).transferred(500);
        later.finish_file();
        assert_eq!(own_rx.borrow().total, 1);
        assert_eq!(own_rx.borrow().finished, 1);
        assert_eq!(own_rx.borrow().total_bytes, Some(500));

        // seal 时还在跑的批继续并在组里。
        running.finish_file();
        let snap = *group_rx.borrow();
        assert_eq!((snap.total, snap.finished), (2, 1));
        assert_eq!(snap.total_bytes, Some(2000), "seal 之后的批不并进来");
    }

    #[test]
    fn batches_in_a_group_without_sender_publish_nowhere() {
        let merge = Arc::new(MergedProgress::new(None));
        let (own_tx, own_rx) = watch::channel(DownloadProgress::default());
        let batch = ProgressReporter::joined(3, None, Some(own_tx), &merge);
        assert!(!batch.has_sender(), "没人看就不起采样器");
        batch.publish();
        batch.finish_file();
        batch.finalize();
        assert_eq!(*own_rx.borrow(), DownloadProgress::default());
    }
}
