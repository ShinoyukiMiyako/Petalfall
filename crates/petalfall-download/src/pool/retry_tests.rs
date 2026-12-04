//! 收尾重试的用例：wiremock 造出「前几次 5xx、之后正常」的地址，用每个地址收到的请求数断言跑了几轮。
//!
//! 引擎在每个源上试 [`ATTEMPTS`] 次、退避只有几毫秒；池的轮间等待也调到毫秒级。

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use petalfall_base::retry::RetryPolicy;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::{ChunkConfig, DownloadConfig, MirrorSource, SourcePlan, WatchdogConfig};

/// 引擎在一个源上的尝试次数。一轮里一个总是 5xx 的地址恰好收到这么多请求。
const ATTEMPTS: usize = 3;

fn pool(concurrency: usize) -> DownloadPool {
    let config = DownloadConfig {
        chunk: ChunkConfig {
            enabled: false,
            ..ChunkConfig::default()
        },
        retry: RetryPolicy {
            max_attempts: ATTEMPTS as u32,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(4),
            multiplier: 2.0,
            jitter: false,
        },
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig::default(),
    };
    let client = petalfall_base::http::build_client().expect("构建客户端");
    let mut pool = DownloadPool::new(Downloader::new(client, config), concurrency);
    pool.retry_delay = Duration::from_millis(5);
    pool
}

fn body_of(route: &str) -> String {
    format!("content of {route}")
}

async fn mount_ok(server: &MockServer, route: &str) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_string(body_of(route)))
        .mount(server)
        .await;
}

/// `route` 前 `times` 次回 `status`，之后按 `then` 回应。
async fn mount_failing_first(
    server: &MockServer,
    route: &str,
    status: u16,
    times: u64,
    then: impl Respond + 'static,
) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status))
        .up_to_n_times(times)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(then)
        .mount(server)
        .await;
}

async fn mount_status(server: &MockServer, route: &str, status: u16) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status))
        .mount(server)
        .await;
}

fn task(server: &MockServer, dir: &Path, route: &str) -> DownloadTask {
    DownloadTask::new(
        format!("{}{route}", server.uri()),
        dir.join(route.trim_start_matches('/')),
    )
    .with_size(body_of(route).len() as u64)
}

async fn hits(server: &MockServer, route: &str) -> usize {
    server
        .received_requests()
        .await
        .expect("wiremock 默认记录请求")
        .iter()
        .filter(|request| request.url.path() == route)
        .count()
}

fn last_status(error: &Error) -> Option<u16> {
    match error {
        Error::AllSourcesExhausted { last, .. } => match **last {
            Error::Status { status, .. } => Some(status),
            _ => None,
        },
        _ => None,
    }
}

/// 三个正常文件，加一个第一轮里每次都回 503、之后回 200 的文件。
async fn mostly_fine_batch(server: &MockServer, dir: &Path) -> Vec<DownloadTask> {
    let mut tasks = Vec::new();
    for route in ["/ok0", "/ok1", "/ok2"] {
        mount_ok(server, route).await;
        tasks.push(task(server, dir, route));
    }
    mount_failing_first(
        server,
        "/flaky",
        503,
        ATTEMPTS as u64,
        ResponseTemplate::new(200).set_body_string(body_of("/flaky")),
    )
    .await;
    tasks.push(task(server, dir, "/flaky"));
    tasks
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_failed_on_the_network_is_rescued_by_a_retry_round() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let tasks = mostly_fine_batch(&server, dir.path()).await;

    let report = pool(4).download_all(tasks, None).await.unwrap();

    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!((report.total, report.succeeded), (4, 4));
    assert_eq!(
        hits(&server, "/flaky").await,
        ATTEMPTS + 1,
        "第一轮试满后，重试轮第一次就拿到"
    );
    assert_eq!(
        tokio::fs::read_to_string(dir.path().join("flaky"))
            .await
            .unwrap(),
        body_of("/flaky")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_found_is_not_retried() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut tasks = Vec::new();
    for route in ["/ok0", "/ok1", "/ok2"] {
        mount_ok(&server, route).await;
        tasks.push(task(&server, dir.path(), route));
    }
    mount_status(&server, "/gone", 404).await;
    tasks.push(task(&server, dir.path(), "/gone"));

    let report = pool(4).download_all(tasks, None).await.unwrap();

    assert_eq!((report.total, report.succeeded), (4, 3));
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].task.url.ends_with("/gone"));
    assert_eq!(last_status(&report.failures[0].error), Some(404));
    assert_eq!(hits(&server, "/gone").await, 1, "4xx 不重试，也不进重试轮");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_where_nothing_succeeded_is_not_retried() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut tasks = Vec::new();
    for route in ["/down0", "/down1"] {
        mount_status(&server, route, 503).await;
        tasks.push(task(&server, dir.path(), route));
    }

    let report = pool(2).download_all(tasks, None).await.unwrap();

    assert_eq!((report.total, report.succeeded), (2, 0));
    assert_eq!(report.failures.len(), 2);
    for route in ["/down0", "/down1"] {
        assert_eq!(hits(&server, route).await, ATTEMPTS, "{route} 只跑了第一轮");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_many_failures_are_not_retried() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount_ok(&server, "/ok").await;
    let mut tasks = vec![task(&server, dir.path(), "/ok")];
    // 门槛是 32 个，因网络故障失败 33 个就超了。
    let failing: Vec<String> = (0..33).map(|i| format!("/down{i}")).collect();
    for route in &failing {
        mount_status(&server, route, 503).await;
        tasks.push(task(&server, dir.path(), route));
    }

    let report = pool(64).download_all(tasks, None).await.unwrap();

    assert_eq!((report.total, report.succeeded), (34, 1));
    assert_eq!(report.failures.len(), 33);
    for route in &failing {
        assert_eq!(hits(&server, route).await, ATTEMPTS, "{route} 只跑了第一轮");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skipped_files_alone_do_not_earn_a_retry_round() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    // 三个文件本地已有、大小对得上，池直接跳过，不发请求；要下载的那个一直 503。
    let mut tasks = Vec::new();
    for route in ["/have0", "/have1", "/have2"] {
        let have = task(&server, dir.path(), route);
        tokio::fs::write(&have.dest, body_of(route)).await.unwrap();
        tasks.push(have);
    }
    mount_status(&server, "/down", 503).await;
    tasks.push(task(&server, dir.path(), "/down"));

    let report = pool(4).download_all(tasks, None).await.unwrap();

    assert_eq!((report.total, report.succeeded), (4, 3));
    assert_eq!(report.failures.len(), 1);
    assert_eq!(hits(&server, "/have0").await, 0);
    assert_eq!(
        hits(&server, "/down").await,
        ATTEMPTS,
        "这一批没从网络读到过字节，不该再跑一轮"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_that_opted_out_is_left_to_its_caller() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = watch::channel(DownloadProgress::default());
    let watcher = watch_snapshots(rx);
    // 两个文件第一轮都回 503、之后回 200。关掉收尾重试的那个只跑第一轮，另一个照常救回。
    let mut tasks = mostly_fine_batch(&server, dir.path()).await;
    mount_failing_first(
        &server,
        "/swap",
        503,
        ATTEMPTS as u64,
        ResponseTemplate::new(200).set_body_string(body_of("/swap")),
    )
    .await;
    tasks.push(task(&server, dir.path(), "/swap").without_tail_retry());

    let report = pool(4).download_all(tasks, Some(tx)).await.unwrap();

    assert_eq!((report.total, report.succeeded), (5, 4));
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].task.url.ends_with("/swap"));
    assert_eq!(last_status(&report.failures[0].error), Some(503));
    assert_eq!(hits(&server, "/swap").await, ATTEMPTS, "只跑了第一轮");
    assert_eq!(hits(&server, "/flaky").await, ATTEMPTS + 1, "照常救回");
    let seen = snapshots(watcher).await;
    assert!(seen.iter().all(|snapshot| snapshot.finished <= 5));
    assert_eq!(seen.last().map(|snapshot| snapshot.finished), Some(5));
}

/// 记下每次请求到达的时刻，隔 `delay` 再回 200。
struct DelayedOk {
    body: String,
    delay: Duration,
    arrivals: Arc<Mutex<Vec<Instant>>>,
}

impl Respond for DelayedOk {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.arrivals.lock().unwrap().push(Instant::now());
        ResponseTemplate::new(200)
            .set_body_string(self.body.clone())
            .set_delay(self.delay)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_round_dispatches_all_its_files_at_once() {
    // 响应前的延迟：一个请求从到达起至少在途这么久。
    const DELAY: Duration = Duration::from_secs(2);
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount_ok(&server, "/ok").await;
    let mut tasks = vec![task(&server, dir.path(), "/ok")];
    // 恰好到门槛的 32 个文件：第一轮里每次都回 503，重试轮里各请求一次、隔 DELAY 才回 200。
    let arrivals = Arc::new(Mutex::new(Vec::new()));
    for i in 0..32 {
        let route = format!("/flaky{i}");
        let then = DelayedOk {
            body: body_of(&route),
            delay: DELAY,
            arrivals: arrivals.clone(),
        };
        mount_failing_first(&server, &route, 503, ATTEMPTS as u64, then).await;
        tasks.push(task(&server, dir.path(), &route));
    }

    let report = pool(64).download_all(tasks, None).await.unwrap();

    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!((report.total, report.succeeded), (33, 33));
    let arrivals = arrivals.lock().unwrap().clone();
    assert_eq!(arrivals.len(), 32, "每个文件在重试轮里请求一次");
    // 到达后不足 DELAY 的请求一定还没拿到响应，以此数出每个时刻至少有几个在途。
    let max_in_flight = arrivals
        .iter()
        .map(|&now| {
            arrivals
                .iter()
                .filter(|&&then| then <= now && now - then < DELAY)
                .count()
        })
        .max();
    assert_eq!(
        max_in_flight,
        Some(32),
        "重试轮的 32 个文件同时在途，没有被压到更小的并发分波跑"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_rescues_nothing_ends_retrying_and_reports_the_last_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut tasks = Vec::new();
    for route in ["/ok0", "/ok1", "/ok2"] {
        mount_ok(&server, route).await;
        tasks.push(task(&server, dir.path(), route));
    }
    // 第一轮回 503，此后回 500：报告里应是重试轮的 500。
    mount_failing_first(
        &server,
        "/down",
        503,
        ATTEMPTS as u64,
        ResponseTemplate::new(500),
    )
    .await;
    tasks.push(task(&server, dir.path(), "/down"));
    let (tx, rx) = watch::channel(DownloadProgress::default());

    let report = pool(4).download_all(tasks, Some(tx)).await.unwrap();

    assert_eq!((report.total, report.succeeded), (4, 3));
    assert_eq!(report.failures.len(), 1);
    assert_eq!(last_status(&report.failures[0].error), Some(500));
    assert_eq!(
        rx.borrow().finished,
        4,
        "最终失败的文件在结局定了以后也计入已结束"
    );
    assert_eq!(
        hits(&server, "/down").await,
        2 * ATTEMPTS,
        "第一轮加一轮重试，那一轮一个都没救回来就停"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_rounds_are_capped() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount_ok(&server, "/ok").await;
    let mut tasks = vec![task(&server, dir.path(), "/ok")];
    // 第 n 个文件在第 n 轮重试里救回来，每轮都有进展，只有轮数上限能让它停下。
    for round in 1..=3u64 {
        let route = format!("/r{round}");
        mount_failing_first(
            &server,
            &route,
            503,
            round * ATTEMPTS as u64,
            ResponseTemplate::new(200).set_body_string(body_of(&route)),
        )
        .await;
        tasks.push(task(&server, dir.path(), &route));
    }
    mount_failing_first(
        &server,
        "/never",
        503,
        3 * ATTEMPTS as u64,
        ResponseTemplate::new(502),
    )
    .await;
    tasks.push(task(&server, dir.path(), "/never"));

    let report = pool(8).download_all(tasks, None).await.unwrap();

    assert_eq!((report.total, report.succeeded), (5, 4));
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].task.url.ends_with("/never"));
    assert_eq!(
        last_status(&report.failures[0].error),
        Some(502),
        "第三轮重试里的错误"
    );
    for round in 1..=3usize {
        assert_eq!(
            hits(&server, &format!("/r{round}")).await,
            round * ATTEMPTS + 1
        );
    }
    assert_eq!(
        hits(&server, "/never").await,
        4 * ATTEMPTS,
        "第一轮加三轮重试，不再有第四轮"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_during_the_retry_wait_returns_cancelled_at_once() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount_ok(&server, "/ok").await;
    mount_status(&server, "/down", 503).await;
    let tasks = vec![
        task(&server, dir.path(), "/ok"),
        task(&server, dir.path(), "/down"),
    ];
    let token = CancellationToken::new();
    let mut pool = pool(2).with_cancel(token.clone());
    // 远长于用例：只有取消能让它提前结束。
    pool.retry_delay = Duration::from_secs(60);

    let download = tokio::spawn(async move { pool.download_all(tasks, None).await });
    let deadline = Instant::now() + Duration::from_secs(10);
    while hits(&server, "/down").await < ATTEMPTS {
        assert!(Instant::now() < deadline, "第一轮迟迟没跑完");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // 最后一次 503 回去以后，引擎收尾只要几毫秒，这时池已在轮间等待里。
    tokio::time::sleep(Duration::from_millis(300)).await;
    token.cancel();

    let result = tokio::time::timeout(Duration::from_secs(5), download)
        .await
        .expect("取消应打断轮间等待")
        .expect("下载任务不应 panic");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert_eq!(hits(&server, "/down").await, ATTEMPTS, "重试轮没开始");
}

/// 收下进度通道上的每一个快照，直到池结束、通道关闭。
fn watch_snapshots(mut rx: watch::Receiver<DownloadProgress>) -> JoinHandle<Vec<DownloadProgress>> {
    tokio::spawn(async move {
        let mut seen = Vec::new();
        while rx.changed().await.is_ok() {
            seen.push(*rx.borrow_and_update());
        }
        seen.push(*rx.borrow());
        seen
    })
}

async fn snapshots(watcher: JoinHandle<Vec<DownloadProgress>>) -> Vec<DownloadProgress> {
    tokio::time::timeout(Duration::from_secs(10), watcher)
        .await
        .expect("池结束后进度通道应关闭")
        .expect("观察任务不应 panic")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_counts_each_file_once_across_retry_rounds() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let tasks = mostly_fine_batch(&server, dir.path()).await;
    let total_bytes: u64 = tasks.iter().filter_map(|task| task.size).sum();
    let (tx, rx) = watch::channel(DownloadProgress::default());
    let watcher = watch_snapshots(rx);

    let report = pool(4)
        .with_sample_interval(Duration::from_millis(1))
        .download_all(tasks, Some(tx))
        .await
        .unwrap();
    assert!(report.is_success(), "{:?}", report.failures);
    let seen = snapshots(watcher).await;

    for pair in seen.windows(2) {
        assert!(
            pair[1].finished >= pair[0].finished,
            "已结束数倒退：{pair:?}"
        );
        assert!(pair[1].transferred >= pair[0].transferred, "{pair:?}");
    }
    assert!(
        seen.iter()
            .all(|snap| snap.total == 4 && snap.finished <= 4),
        "{seen:?}"
    );
    let last = seen.last().expect("至少有最终快照");
    assert_eq!(last.finished, 4);
    assert_eq!(last.total_bytes, Some(total_bytes));
    assert_eq!(last.bytes, total_bytes, "救回的文件按实际大小计入");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_failed_for_good_is_counted_once_while_another_is_rescued() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut tasks = mostly_fine_batch(&server, dir.path()).await;
    mount_status(&server, "/gone", 404).await;
    tasks.push(task(&server, dir.path(), "/gone"));
    let (tx, rx) = watch::channel(DownloadProgress::default());
    let watcher = watch_snapshots(rx);

    let report = pool(4)
        .with_sample_interval(Duration::from_millis(1))
        .download_all(tasks, Some(tx))
        .await
        .unwrap();
    let seen = snapshots(watcher).await;

    assert_eq!((report.total, report.succeeded), (5, 4));
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].task.url.ends_with("/gone"));
    assert_eq!(last_status(&report.failures[0].error), Some(404));
    assert_eq!(hits(&server, "/flaky").await, ATTEMPTS + 1, "重试轮救回");
    assert_eq!(hits(&server, "/gone").await, 1, "404 不进重试轮");
    assert!(
        seen.iter()
            .all(|snap| snap.total == 5 && snap.finished <= 5),
        "{seen:?}"
    );
    assert_eq!(
        seen.last().expect("至少有最终快照").finished,
        5,
        "404 的文件在第一轮计一次，收尾时不再补记"
    );
}
