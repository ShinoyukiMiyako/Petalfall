//! 暂停与继续的集成测试：暂停后不再有字节进来、也不发新请求，继续后从断点发 Range 接着取；终点不给分段时那个文件
//! 从头再取；暂停不算失败，看门狗也不因暂停期间没有字节而换终点。
//!
//! wiremock 只能把整个响应延后，造不出持续吐字节的终点，所以下载终点用测试里手写的 tokio TCP 服务器扮演：
//! 每 50 ms 写 16 KiB，认 `Range: bytes=a-b` 与 `bytes=a-`，按到达顺序记下每个请求的 Range 起点。

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    ChunkConfig, DownloadConfig, DownloadPool, DownloadProgress, DownloadTask, Downloader,
    MirrorSource, PauseSwitch, SourcePlan, WatchdogConfig,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

const KIB: u64 = 1024;
/// 终点每次写这么多。
const SLICE: usize = 16 * 1024;
/// 终点两次写之间的间隔：合 320 KiB/s，远高于测试看门狗的判慢线。
const BEAT: Duration = Duration::from_millis(50);

/// 手写的下载终点：每个连接只答一个请求（`Connection: close`），`ranges` 关掉时无视 Range 一律回整体 200。
struct Endpoint {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Option<u64>>>>,
}

impl Endpoint {
    async fn start(body: Arc<Vec<u8>>, ranges: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(stream, body.clone(), log.clone(), ranges));
            }
        });
        Self { addr, seen }
    }

    fn url(&self) -> String {
        format!("http://{}/file.bin", self.addr)
    }

    /// 收到的全部请求，按到达顺序；不带 Range 的记为 `None`。
    fn requests(&self) -> Vec<Option<u64>> {
        self.seen.lock().unwrap().clone()
    }
}

/// 读完请求头，返回 Range 的起点与终点（`bytes=a-` 的终点为 `None`）；不带 Range 为 `None`。
async fn read_range(stream: &mut TcpStream) -> std::io::Result<Option<(u64, Option<u64>)>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buf).await?;
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&buf[..read]);
    }
    let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
    Ok(text
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .and_then(|spec| {
            let (start, end) = spec.trim().split_once('-')?;
            Some((start.parse().ok()?, end.parse().ok()))
        }))
}

async fn answer(
    mut stream: TcpStream,
    body: Arc<Vec<u8>>,
    log: Arc<Mutex<Vec<Option<u64>>>>,
    ranges: bool,
) {
    let Ok(range) = read_range(&mut stream).await else {
        return;
    };
    log.lock().unwrap().push(range.map(|(start, _)| start));
    let total = body.len() as u64;
    let (head, slice) = match range.filter(|_| ranges) {
        Some((start, end)) => {
            let end = end.unwrap_or(total - 1);
            (
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nConnection: close\r\n\r\n",
                    end - start + 1
                ),
                &body[start as usize..=end as usize],
            )
        }
        None => (
            format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"),
            &body[..],
        ),
    };
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    for piece in slice.chunks(SLICE) {
        // 客户端断开了这条连接：写失败即收工。
        if stream.write_all(piece).await.is_err() {
            return;
        }
        tokio::time::sleep(BEAT).await;
    }
    let _ = stream.shutdown().await;
}

/// 确定性但不规则的负载：续传接错位置会改变 sha1。
fn payload(size: u64) -> Arc<Vec<u8>> {
    Arc::new(
        (0..size)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect(),
    )
}

async fn sha1_of(bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hashme");
    tokio::fs::write(&file, bytes).await.unwrap();
    petalfall_base::fs::sha1_hex(&file).await.unwrap()
}

/// 看门狗：窗口 1 秒、每 100 ms 采样、低于 64 KiB/s 判慢，盯 1 MiB 以上的文件。暂停两秒足够它判上两回。
fn config(chunk: ChunkConfig) -> DownloadConfig {
    DownloadConfig {
        chunk,
        retry: RetryPolicy {
            max_attempts: 3,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(4),
            multiplier: 2.0,
            jitter: false,
        },
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig {
            window: Duration::from_secs(1),
            tick: Duration::from_millis(100),
            min_bytes_per_sec: 64 * KIB,
            ..WatchdogConfig::default()
        },
    }
}

fn whole_only() -> ChunkConfig {
    ChunkConfig {
        enabled: false,
        ..ChunkConfig::default()
    }
}

fn pool(chunk: ChunkConfig, pause: &Arc<PauseSwitch>) -> DownloadPool {
    let client = petalfall_base::http::build_client().expect("构建客户端");
    DownloadPool::new(
        Downloader::new(client, config(chunk)).with_pause(pause.clone()),
        4,
    )
}

/// 等到这一批读到至少 `bytes` 字节。
async fn until_transferred(progress: &mut watch::Receiver<DownloadProgress>, bytes: u64) {
    tokio::time::timeout(
        Duration::from_secs(10),
        progress.wait_for(|now| now.transferred >= bytes),
    )
    .await
    .expect("等不到下载开始")
    .expect("进度通道已关");
}

/// 暂停一段，期间读到的字节不动；返回暂停前后的读数。
async fn hold(
    pause: &PauseSwitch,
    progress: &watch::Receiver<DownloadProgress>,
    span: Duration,
) -> (u64, u64) {
    pause.pause();
    // 断开前在途的那一块还可能记上，给它一拍再开始比。
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = progress.borrow().transferred;
    tokio::time::sleep(span).await;
    (before, progress.borrow().transferred)
}

/// 整文件下到一半暂停：暂停期间一个字节都不进来，看门狗不判慢；继续后只发一个从断点起的 Range，文件完整。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_file_resumes_from_where_it_stopped() {
    let size = 2 * 1024 * KIB;
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    let endpoint = Endpoint::start(body, true).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let task = DownloadTask::new(endpoint.url(), &dest)
        .with_size(size)
        .with_sha1(&sha1);
    let pause = Arc::new(PauseSwitch::new());
    let (tx, mut rx) = watch::channel(DownloadProgress::default());

    let download = tokio::spawn({
        let pool = pool(whole_only(), &pause).with_sample_interval(Duration::from_millis(20));
        async move { pool.download_all(vec![task], Some(tx)).await }
    });
    until_transferred(&mut rx, 256 * KIB).await;
    let (before, after) = hold(&pause, &rx, Duration::from_secs(2)).await;
    assert_eq!(before, after, "暂停期间不该再读到字节");
    assert!(before < size, "暂停时应还没下完：{before}");
    assert_eq!(endpoint.requests().len(), 1, "暂停期间不该发新请求");
    pause.resume();

    let report = download.await.unwrap().unwrap();
    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(petalfall_base::fs::sha1_hex(&dest).await.unwrap(), sha1);
    let requests = endpoint.requests();
    assert_eq!(
        requests.len(),
        2,
        "只该多一个续传请求，看门狗没有换终点：{requests:?}"
    );
    assert_eq!(requests[0], None);
    let resumed_at = requests[1].expect("续传应带 Range");
    assert!(
        resumed_at >= before.min(size) && resumed_at > 0,
        "续传起点 {resumed_at}，暂停时已读 {before}"
    );
    assert!(
        rx.borrow().transferred < size + 256 * KIB,
        "不该从头再下：{}",
        rx.borrow().transferred
    );
}

/// 终点无视 Range：继续后那个文件从头再取，已写的作废，落下的文件照样完整。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_without_ranges_restarts_the_paused_file() {
    let size = 512 * KIB;
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    let endpoint = Endpoint::start(body, false).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let task = DownloadTask::new(endpoint.url(), &dest)
        .with_size(size)
        .with_sha1(&sha1);
    let pause = Arc::new(PauseSwitch::new());
    let (tx, mut rx) = watch::channel(DownloadProgress::default());

    let download = tokio::spawn({
        let pool = pool(whole_only(), &pause).with_sample_interval(Duration::from_millis(20));
        async move { pool.download_all(vec![task], Some(tx)).await }
    });
    until_transferred(&mut rx, 64 * KIB).await;
    let (before, after) = hold(&pause, &rx, Duration::from_millis(500)).await;
    assert_eq!(before, after);
    pause.resume();

    let report = download.await.unwrap().unwrap();
    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(petalfall_base::fs::sha1_hex(&dest).await.unwrap(), sha1);
    assert_eq!(std::fs::metadata(&dest).unwrap().len(), size);
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(
        requests[1].is_some_and(|start| start > 0),
        "续传先按断点要：{requests:?}"
    );
    let progress = *rx.borrow();
    assert_eq!(
        progress.bytes, size,
        "从头再来时先前计入的字节退回，不重复计"
    );
}

/// 分片下载暂停：各片从自己写到的位置接着要，已完整的片不重下，拼出的文件完整。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chunks_resume_at_their_own_offsets() {
    let size = 2 * 1024 * KIB;
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    let endpoint = Endpoint::start(body, true).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let task = DownloadTask::new(endpoint.url(), &dest)
        .with_size(size)
        .with_sha1(&sha1);
    let pause = Arc::new(PauseSwitch::new());
    let (tx, mut rx) = watch::channel(DownloadProgress::default());
    let chunks = ChunkConfig {
        enabled: true,
        min_split_size: 1,
        chunk_size: 1024 * KIB,
        max_chunks: 16,
        chunk_concurrency: 2,
        split_below_requests: petalfall_download::chunk::SPLIT_BELOW_REQUESTS,
        excluded_hosts: Vec::new(),
    };

    let download = tokio::spawn({
        let pool = pool(chunks, &pause).with_sample_interval(Duration::from_millis(20));
        async move { pool.download_all(vec![task], Some(tx)).await }
    });
    until_transferred(&mut rx, 1200 * KIB).await;
    let (before, after) = hold(&pause, &rx, Duration::from_secs(2)).await;
    assert_eq!(before, after);
    let sent_before = endpoint.requests().len();
    pause.resume();

    let report = download.await.unwrap().unwrap();
    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(petalfall_base::fs::sha1_hex(&dest).await.unwrap(), sha1);
    let requests = endpoint.requests();
    let resumed: Vec<u64> = requests[sent_before..]
        .iter()
        .map(|start| start.expect("续传都带 Range"))
        .collect();
    assert!(!resumed.is_empty(), "{requests:?}");
    assert!(
        resumed
            .iter()
            .all(|start| *start != 0 && *start != 1024 * KIB),
        "续传应从各片写到的位置接着要，不是片的起点：{requests:?}"
    );
    assert!(
        rx.borrow().transferred < size + 256 * KIB,
        "已下的部分不该重下：{}",
        rx.borrow().transferred
    );
}

/// 开工前就暂停着：一个请求都不发，继续后照常下完。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pool_paused_up_front_sends_nothing_until_resumed() {
    let size = 64 * KIB;
    let body = payload(size);
    let endpoint = Endpoint::start(body, true).await;
    let dir = tempfile::tempdir().unwrap();
    let tasks: Vec<DownloadTask> = (0..3)
        .map(|i| {
            DownloadTask::new(
                format!("{}?n={i}", endpoint.url()),
                dir.path().join(format!("{i}.bin")),
            )
            .with_size(size)
        })
        .collect();
    let pause = Arc::new(PauseSwitch::new());
    pause.pause();

    let download = tokio::spawn({
        let pool = pool(whole_only(), &pause);
        async move { pool.download_all(tasks, None).await }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(endpoint.requests().is_empty(), "暂停着不该发请求");
    assert!(!download.is_finished());
    pause.resume();

    let report = tokio::time::timeout(Duration::from_secs(10), download)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(endpoint.requests().len(), 3);
}

/// 暂停着也能取消：等着继续的那一路照常响应取消，整批以已取消返回。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_download_can_still_be_cancelled() {
    let size = 2 * 1024 * KIB;
    let endpoint = Endpoint::start(payload(size), true).await;
    let dir = tempfile::tempdir().unwrap();
    let task = DownloadTask::new(endpoint.url(), dir.path().join("file.bin")).with_size(size);
    let pause = Arc::new(PauseSwitch::new());
    let token = petalfall_download::CancellationToken::new();
    let (tx, mut rx) = watch::channel(DownloadProgress::default());

    let download = tokio::spawn({
        let pool = pool(whole_only(), &pause)
            .with_cancel(token.clone())
            .with_sample_interval(Duration::from_millis(20));
        async move { pool.download_all(vec![task], Some(tx)).await }
    });
    until_transferred(&mut rx, 128 * KIB).await;
    pause.pause();
    tokio::time::sleep(Duration::from_millis(300)).await;
    token.cancel();

    let outcome = tokio::time::timeout(Duration::from_secs(1), download)
        .await
        .expect("取消应在一秒内返回")
        .unwrap();
    assert!(
        matches!(outcome, Err(petalfall_download::Error::Cancelled)),
        "{outcome:?}"
    );
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert!(left.is_empty(), "取消后不该留下半截文件：{left:?}");
}
