//! 没有进展时不再等剩下的文件：挂着不回应的地址用一分钟后才作答的 wiremock 造，细水长流的用手写的套接字造。

use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::{ChunkConfig, DownloadConfig, MirrorSource, SourcePlan, WatchdogConfig};

/// 用例里的耐心上限。比它长得多的等待（挂着的地址要一分钟后才作答）说明没有按它停下。
const IDLE: Duration = Duration::from_millis(400);
const HANG: Duration = Duration::from_secs(60);
const PROMPTLY: Duration = Duration::from_secs(10);

/// 文件名带 `asset` 的才能先放过。
fn pool(concurrency: usize) -> DownloadPool {
    pool_on(Arc::default(), concurrency)
}

/// 同 [`pool`]，经 `gate` 读。
fn pool_on(gate: Arc<DownloadGate>, concurrency: usize) -> DownloadPool {
    let config = DownloadConfig {
        chunk: ChunkConfig {
            enabled: false,
            ..ChunkConfig::default()
        },
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig::default(),
        ..DownloadConfig::default()
    };
    let client = petalfall_base::http::build_client().expect("构建客户端");
    let downloader = Downloader::new(client, config).with_gate(gate);
    DownloadPool::new(downloader, concurrency).with_stall_cutoff(IDLE, |left| {
        left.iter().all(|task| {
            task.dest
                .file_name()
                .is_some_and(|name| name.to_string_lossy().contains("asset"))
        })
    })
}

async fn mount(server: &MockServer, route: &str, delay: Duration) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("body")
                .set_delay(delay),
        )
        .mount(server)
        .await;
}

fn task(server: &MockServer, dir: &Path, route: &str) -> DownloadTask {
    DownloadTask::new(
        format!("{}{route}", server.uri()),
        dir.join(route.trim_start_matches('/')),
    )
    .with_size(4)
}

/// 进行中的与还没轮到的都不再等，整批照常交报告；已下完的不受影响，进度走满。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hanging_files_that_may_be_left_are_given_up_together() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount(&server, "/jar", Duration::ZERO).await;
    let mut tasks = vec![task(&server, dir.path(), "/jar").with_size(4)];
    for route in ["/asset0", "/asset1", "/asset2"] {
        mount(&server, route, HANG).await;
        tasks.push(task(&server, dir.path(), route));
    }
    let (sender, progress) = watch::channel(DownloadProgress::default());

    let started = Instant::now();
    let report = pool(2).download_all(tasks, Some(sender)).await.unwrap();

    assert!(started.elapsed() < PROMPTLY, "{:?}", started.elapsed());
    assert_eq!((report.total, report.succeeded), (4, 1));
    let mut left: Vec<String> = report
        .failures
        .iter()
        .map(|failure| {
            assert!(
                matches!(failure.error, Error::Stalled { .. }),
                "{:?}",
                failure.error
            );
            let name = failure.task.dest.file_name().unwrap();
            name.to_string_lossy().into_owned()
        })
        .collect();
    left.sort_unstable();
    assert_eq!(left, ["asset0", "asset1", "asset2"]);
    assert_eq!(progress.borrow().finished, 4);
    let on_disk = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(on_disk, 1, "只留下下完的那个，没有临时文件");
}

/// 限速限得只剩一个连接名额、名额被别的任务挂着不回应的请求占着时，排队等名额不算进展：一个字节都没在走，
/// 照样按耐心上限停下，不等占着名额的那个请求超时。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queueing_behind_a_hanging_request_is_not_progress() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount(&server, "/library", HANG).await;
    mount(&server, "/asset0", Duration::ZERO).await;
    let gate = Arc::new(DownloadGate::with_limit(std::num::NonZeroU64::new(
        crate::gate::CONNECTION_FLOOR_BYTES_PER_SEC,
    )));
    // 别的任务里放不过的文件，它的请求占着唯一的名额、挂着不回应。
    let other = tokio::spawn({
        let pool = pool_on(gate.clone(), 1);
        let tasks = vec![task(&server, dir.path(), "/library")];
        async move { pool.download_all(tasks, None).await }
    });
    let deadline = Instant::now() + PROMPTLY;
    while gate.connections() == 0 {
        assert!(Instant::now() < deadline, "别的任务应占上名额");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let started = Instant::now();
    let report = pool_on(gate.clone(), 1)
        .download_all(vec![task(&server, dir.path(), "/asset0")], None)
        .await
        .unwrap();

    assert!(started.elapsed() < PROMPTLY, "{:?}", started.elapsed());
    assert_eq!((report.total, report.succeeded), (1, 0));
    assert!(
        matches!(report.failures[0].error, Error::Stalled { .. }),
        "{:?}",
        report.failures[0].error
    );
    assert_eq!(gate.held(), Duration::ZERO, "没有读取被限速拦住过");
    assert!(!other.is_finished(), "占着名额的请求还挂着");
    other.abort();
}

/// 剩下的里面有放不过的文件时照常等它；它下完之后没有进展的时长从头算起，再不等别的。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_required_file_is_waited_for_however_long_it_takes() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount(&server, "/jar", IDLE * 4).await;
    mount(&server, "/asset0", HANG).await;
    let tasks = ["/jar", "/asset0"].map(|route| task(&server, dir.path(), route));

    let started = Instant::now();
    let report = pool(2).download_all(tasks.into(), None).await.unwrap();

    assert!(started.elapsed() >= IDLE * 5, "{:?}", started.elapsed());
    assert!(started.elapsed() < PROMPTLY, "{:?}", started.elapsed());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("jar")).unwrap(),
        "body"
    );
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].task.url.ends_with("/asset0"));
}

/// 再慢也在往下走的不打断：总共花的时间是耐心上限的几倍，中间从没停那么久。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_but_moving_download_is_never_interrupted() {
    const PIECES: usize = 16;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/asset", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut head = [0u8; 4096];
        let _ = stream.read(&mut head).unwrap();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {PIECES}\r\n\r\n"
        )
        .unwrap();
        for _ in 0..PIECES {
            std::thread::sleep(IDLE / 4);
            stream.write_all(b"x").unwrap();
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let task = DownloadTask::new(url, dir.path().join("asset")).with_size(PIECES as u64);

    let report = pool(1).download_all(vec![task], None).await.unwrap();

    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(
        std::fs::read(dir.path().join("asset")).unwrap(),
        [b'x'; PIECES]
    );
}

/// 用户取消仍是取消，不会被说成不再等待。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_is_still_reported_as_cancelled() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount(&server, "/asset0", HANG).await;
    let tasks = vec![task(&server, dir.path(), "/asset0")];
    let token = CancellationToken::new();
    let pool = pool(1).with_cancel(token.clone());
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(IDLE / 4).await;
        token.cancel();
    });

    let result = pool.download_all(tasks, None).await;

    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    cancel.await.unwrap();
}
