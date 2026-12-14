//! 一个任务的暂停开关。
//!
//! 暂停只在本次运行内有效，按任务给：门面快照挂上开关，经它装配的下载池与引擎都看它。暂停后不再派发新文件、
//! 不再发新请求，正在读的响应体断开连接、已写下的字节留在盘上；继续后各路从断点发 Range 接着取，服务器不支持
//! 分段的那个文件从头再取（见引擎的 `stream_to_file`）。暂停不是失败：不算重试次数、不换源、不记主机的账。
//!
//! 看门狗与批量池的停滞截止要分清停住是谁造成的：暂停的累计时长在 [`PauseSwitch::held`] 里，与下载闸前等着的
//! 时长同样当作「落樱自己让它停的」。

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// 一个任务的暂停开关。以 `Arc` 共享：外壳的任务登记表拿着它开关，下载池与引擎拿着它等。
#[derive(Debug)]
pub struct PauseSwitch {
    /// 此刻是否暂停。等的一方各订阅一份，开关一变就醒。
    paused: watch::Sender<bool>,
    /// 暂停的累计时长。
    held: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    /// 这一次暂停从什么时候开始；没在暂停时为 `None`。
    since: Option<Instant>,
    /// 此前各次暂停的累计时长，不含正在进行的这一次。
    total: Duration,
}

impl Default for PauseSwitch {
    fn default() -> Self {
        Self {
            paused: watch::Sender::new(false),
            held: Mutex::default(),
        }
    }
}

impl PauseSwitch {
    /// 没有暂停的开关。
    pub fn new() -> Self {
        Self::default()
    }

    /// 暂停。已经暂停时什么也不做。
    pub fn pause(&self) {
        let mut held = self.lock();
        if held.since.is_none() {
            held.since = Some(Instant::now());
        }
        drop(held);
        self.paused.send_replace(true);
    }

    /// 继续。没有暂停时什么也不做。
    pub fn resume(&self) {
        let mut held = self.lock();
        if let Some(since) = held.since.take() {
            held.total += Instant::now().saturating_duration_since(since);
        }
        drop(held);
        self.paused.send_replace(false);
    }

    /// 此刻是否暂停。
    pub fn is_paused(&self) -> bool {
        *self.paused.borrow()
    }

    /// 等到不在暂停。没有暂停时立刻返回。可以随时丢弃，外层用取消令牌包着它。
    pub async fn resumed(&self) {
        self.until(false).await;
    }

    /// 等到暂停。已经暂停时立刻返回。可以随时丢弃：拿它与一次读取或请求赛跑，暂停一到就丢下那一边。
    pub async fn paused(&self) {
        self.until(true).await;
    }

    /// 暂停的累计时长，含此刻仍在进行的这一次。只增不减，两次读数相减即得这段时间里停了多久。
    pub fn held(&self) -> Duration {
        let held = self.lock();
        match held.since {
            Some(since) => held.total + Instant::now().saturating_duration_since(since),
            None => held.total,
        }
    }

    async fn until(&self, paused: bool) {
        let mut seen = self.paused.subscribe();
        // 发送端就是 self，借用期间不会被放下，等待只会因为值变了而返回。
        let _ = seen.wait_for(|now| *now == paused).await;
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        // 里面只有两个计时值，持锁的人中途 panic 也不会留下拼了一半的结构。
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn waiting_for_resume_returns_at_once_when_running() {
        let switch = PauseSwitch::new();
        tokio::time::timeout(Duration::from_millis(100), switch.resumed())
            .await
            .expect("没有暂停时不用等");
        assert!(!switch.is_paused());
        assert_eq!(switch.held(), Duration::ZERO);
    }

    /// 暂停期间等继续的一方一直等着，继续一来立刻醒；等暂停的一方在暂停那一刻醒。
    #[tokio::test]
    async fn pause_and_resume_wake_the_waiters() {
        let switch = Arc::new(PauseSwitch::new());
        let paused = tokio::spawn({
            let switch = switch.clone();
            async move { switch.paused().await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!paused.is_finished(), "还没暂停");
        switch.pause();
        tokio::time::timeout(Duration::from_secs(1), paused)
            .await
            .expect("暂停应叫醒等暂停的一方")
            .unwrap();

        let resumed = tokio::spawn({
            let switch = switch.clone();
            async move { switch.resumed().await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!resumed.is_finished(), "暂停期间应一直等着");
        switch.resume();
        tokio::time::timeout(Duration::from_secs(1), resumed)
            .await
            .expect("继续应叫醒等继续的一方")
            .unwrap();
    }

    /// 累计时长只算暂停着的时段：暂停期间一直在涨，继续后停住，再暂停接着往上加。重复的暂停、继续不重复计。
    #[tokio::test]
    async fn held_counts_only_paused_stretches() {
        let switch = PauseSwitch::new();
        switch.pause();
        switch.pause();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let first = switch.held();
        assert!(first >= Duration::from_millis(60), "{first:?}");
        switch.resume();
        let stopped = switch.held();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(switch.held(), stopped, "继续之后不再涨");
        switch.pause();
        tokio::time::sleep(Duration::from_millis(40)).await;
        switch.resume();
        switch.resume();
        let total = switch.held();
        assert!(total >= stopped + Duration::from_millis(40), "{total:?}");
        assert!(!switch.is_paused());
    }
}
