//! 几路活同时做，一路失败就叫停另一路。

use std::future::Future;

use tokio_util::sync::CancellationToken;

/// 同时跑 `a` 与 `b`，都成功才算成功。一路失败时触发 `stop`，再等另一路自己收尾（停下的下载要清掉临时文件，直接
/// 丢弃它的 future 就清不了），然后交出错误。
///
/// `stop` 要传只管这两路的子令牌：失败也会触发它，传了整个任务的令牌，任务后面的步骤就都停了。
///
/// 两路都失败时交出先失败的那一个，但因 `stop` 而停下的取消不算失败原因：`is_cancelled` 认出取消，只有两路都是取消
/// （用户取消了任务）才报取消。
pub async fn join_or_stop<A, B, E>(
    stop: &CancellationToken,
    is_cancelled: impl Fn(&E) -> bool,
    a: impl Future<Output = Result<A, E>>,
    b: impl Future<Output = Result<B, E>>,
) -> Result<(A, B), E> {
    let first = std::sync::Mutex::new(None::<E>);
    let note = |err: E| {
        stop.cancel();
        let mut first = first
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if first.as_ref().is_none_or(&is_cancelled) {
            *first = Some(err);
        }
    };
    let (a, b) = tokio::join!(async { a.await.map_err(&note).ok() }, async {
        b.await.map_err(&note).ok()
    },);
    match (a, b) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err(first
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .expect("有一路没成功就记下过错误")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[derive(Debug, PartialEq, Eq)]
    enum Failure {
        Real(&'static str),
        Cancelled,
    }

    fn is_cancelled(err: &Failure) -> bool {
        matches!(err, Failure::Cancelled)
    }

    /// 等 `stop` 被触发后才以取消收场，模拟被叫停的那一路。
    async fn cancelled_by(stop: &CancellationToken) -> Result<(), Failure> {
        stop.cancelled().await;
        Err(Failure::Cancelled)
    }

    #[tokio::test]
    async fn both_succeeding_yields_both_values_and_leaves_stop_alone() {
        let stop = CancellationToken::new();
        let out = join_or_stop(&stop, is_cancelled, async { Ok(1) }, async {
            Ok::<_, Failure>("b")
        })
        .await;
        assert_eq!(out, Ok((1, "b")));
        assert!(!stop.is_cancelled());
    }

    #[tokio::test]
    async fn a_failure_stops_the_other_and_waits_for_its_cleanup() {
        let stop = CancellationToken::new();
        let cleaned = AtomicBool::new(false);
        let out = join_or_stop(
            &stop,
            is_cancelled,
            async { Err::<(), _>(Failure::Real("断网")) },
            async {
                stop.cancelled().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
                cleaned.store(true, Ordering::SeqCst);
                Err::<(), _>(Failure::Cancelled)
            },
        )
        .await;
        assert_eq!(out, Err(Failure::Real("断网")));
        assert!(stop.is_cancelled());
        assert!(cleaned.load(Ordering::SeqCst), "另一路收尾完才该返回");
    }

    #[tokio::test]
    async fn a_real_error_beats_the_cancellation_that_follows_it() {
        let stop = CancellationToken::new();
        let out = join_or_stop(
            &stop,
            is_cancelled,
            async { Err::<(), _>(Failure::Real("校验不符")) },
            cancelled_by(&stop),
        )
        .await;
        assert_eq!(out, Err(Failure::Real("校验不符")));
    }

    /// 取消先到、真错误后到（被叫停的那一路收尾时撞上真错误）：报的仍是真错误。
    #[tokio::test]
    async fn a_real_error_beats_a_cancellation_that_arrived_first() {
        let stop = CancellationToken::new();
        let out = join_or_stop(
            &stop,
            is_cancelled,
            async {
                stop.cancelled().await;
                Err::<(), _>(Failure::Real("清理临时文件失败"))
            },
            async { Err::<(), _>(Failure::Cancelled) },
        )
        .await;
        assert_eq!(out, Err(Failure::Real("清理临时文件失败")));
        assert!(stop.is_cancelled());
    }

    #[tokio::test]
    async fn both_cancelled_reports_cancellation() {
        let stop = CancellationToken::new();
        let user = stop.clone();
        let out = join_or_stop(&stop, is_cancelled, cancelled_by(&stop), async {
            user.cancel();
            Err::<(), _>(Failure::Cancelled)
        })
        .await;
        assert_eq!(out, Err(Failure::Cancelled));
    }
}
