//! 限速较低时压低同时下载的文件数与同时占着的连接。只看文件数的用例由 wiremock 记下每个请求到达的时刻、隔一会儿
//! 再回应，以此数出同时在途的文件数；分片、多任务与暂停的用例要持续吐字节的终点，用手写的 TCP 服务器扮演。

use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::gate::CONNECTION_FLOOR_BYTES_PER_SEC;
use crate::pause::PauseSwitch;
use crate::{ChunkConfig, DownloadConfig, MirrorSource, SourcePlan};

const KIB: u64 = 1024;

const BODY: &str = "tiny";

/// 记下每个请求到达的时刻，隔 `delay` 再回 200。
struct Delayed {
    delay: Duration,
    arrivals: Arc<Mutex<Vec<Instant>>>,
}

impl Respond for Delayed {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.arrivals.lock().unwrap().push(Instant::now());
        ResponseTemplate::new(200)
            .set_body_string(BODY)
            .set_delay(self.delay)
    }
}

/// 起一个每个请求都隔 `delay` 才回应的服务器，交回它与到达时刻的记录。
async fn server(delay: Duration) -> (MockServer, Arc<Mutex<Vec<Instant>>>) {
    let server = MockServer::start().await;
    let arrivals = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("GET"))
        .respond_with(Delayed {
            delay,
            arrivals: arrivals.clone(),
        })
        .mount(&server)
        .await;
    (server, arrivals)
}

/// 文件并发上限设成 64、经 `gate` 读的池。
fn pool(gate: Arc<DownloadGate>) -> DownloadPool {
    let config = DownloadConfig {
        chunk: ChunkConfig {
            enabled: false,
            ..ChunkConfig::default()
        },
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        ..DownloadConfig::default()
    };
    let client = petalfall_base::http::build_client().expect("构建客户端");
    DownloadPool::new(Downloader::new(client, config).with_gate(gate), 64)
}

fn tasks(server: &MockServer, dir: &Path, count: usize) -> Vec<DownloadTask> {
    (0..count)
        .map(|i| {
            DownloadTask::new(format!("{}/f{i}", server.uri()), dir.join(format!("f{i}")))
                .with_size(BODY.len() as u64)
        })
        .collect()
}

/// 到达后不足 `delay` 的请求一定还没拿到响应，以此数出同一时刻至少有几个文件在途。
fn max_in_flight(arrivals: &Mutex<Vec<Instant>>, delay: Duration) -> usize {
    let arrivals = arrivals.lock().unwrap().clone();
    arrivals
        .iter()
        .map(|&now| {
            arrivals
                .iter()
                .filter(|&&then| then <= now && now - then < delay)
                .count()
        })
        .max()
        .unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_low_limit_keeps_fewer_files_in_flight() {
    const DELAY: Duration = Duration::from_millis(300);
    let (server, arrivals) = server(DELAY).await;
    let dir = tempfile::tempdir().unwrap();
    // 限额只够两条连接各拿到最低速度：上限 64 也只同时下 2 个。
    let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(
        2 * CONNECTION_FLOOR_BYTES_PER_SEC,
    )));

    let report = pool(gate)
        .download_all(tasks(&server, dir.path(), 6), None)
        .await
        .unwrap();

    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(report.succeeded, 6);
    assert_eq!(arrivals.lock().unwrap().len(), 6);
    assert_eq!(max_in_flight(&arrivals, DELAY), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lifting_the_limit_mid_batch_dispatches_the_rest_at_once() {
    const DELAY: Duration = Duration::from_secs(1);
    let (server, arrivals) = server(DELAY).await;
    let dir = tempfile::tempdir().unwrap();
    // 起初只够一条连接：一次只派一个文件。
    let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(
        CONNECTION_FLOOR_BYTES_PER_SEC,
    )));
    let lift = tokio::spawn({
        let gate = gate.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            gate.set_limit(None);
        }
    });

    let report = pool(gate)
        .download_all(tasks(&server, dir.path(), 4), None)
        .await
        .unwrap();
    lift.await.unwrap();

    assert!(report.is_success(), "{:?}", report.failures);
    // 取消限速时第一个文件还在等响应，剩下三个不等它下完就派了出去。
    assert_eq!(max_in_flight(&arrivals, DELAY), 4);
}

/// 手写的下载终点：每个连接只答一个请求（`Connection: close`），每 `beat` 写 `slice` 字节，认 `Range: bytes=a-b` 与
/// `bytes=a-`。所有路径回同一份内容，按到达顺序记下每个请求的路径，并数出同一时刻在答的分段请求最多有几个。
struct Endpoint {
    addr: SocketAddr,
    log: Arc<Mutex<Log>>,
}

#[derive(Default)]
struct Log {
    /// 按到达顺序记下的请求路径。
    paths: Vec<String>,
    /// 此刻在答的分段请求数。
    ranged: usize,
    /// `ranged` 到过的最大值。
    peak: usize,
    /// 一共到了几个分段请求。
    ranged_total: usize,
}

/// 一个在答的分段请求，放下即不再算。写最后一段之前放下：客户端读完最后一段才让出名额，这样数出来的不会比
/// 客户端实际占着的多。
struct Answering(Arc<Mutex<Log>>);

impl Answering {
    fn start(log: &Arc<Mutex<Log>>) -> Self {
        let mut now = log.lock().unwrap();
        now.ranged += 1;
        now.ranged_total += 1;
        now.peak = now.peak.max(now.ranged);
        Self(log.clone())
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.lock().unwrap().ranged -= 1;
    }
}

impl Endpoint {
    async fn start(size: u64, slice: usize, beat: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let log = Arc::new(Mutex::new(Log::default()));
        let body: Arc<[u8]> = (0..size).map(|i| i as u8).collect();
        tokio::spawn({
            let log = log.clone();
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(answer(stream, body.clone(), log.clone(), slice, beat));
                }
            }
        });
        Self { addr, log }
    }

    fn url(&self, name: &str) -> String {
        format!("http://{}/{name}", self.addr)
    }

    /// 路径为 `/{name}` 的请求到了几个。
    fn arrivals(&self, name: &str) -> usize {
        let path = format!("/{name}");
        let log = self.log.lock().unwrap();
        log.paths.iter().filter(|seen| **seen == path).count()
    }

    /// 同一时刻在答的分段请求最多有几个，与分段请求一共到了几个。
    fn ranged(&self) -> (usize, usize) {
        let log = self.log.lock().unwrap();
        (log.peak, log.ranged_total)
    }
}

/// 读完请求头，返回路径与 Range 的起点、终点（`bytes=a-` 的终点为 `None`）；不带 Range 的为 `None`。
async fn read_head(
    stream: &mut TcpStream,
) -> std::io::Result<(String, Option<(u64, Option<u64>)>)> {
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
    let path = text
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let range = text
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .and_then(|spec| {
            let (start, end) = spec.trim().split_once('-')?;
            Some((start.parse().ok()?, end.parse().ok()))
        });
    Ok((path, range))
}

async fn answer(
    mut stream: TcpStream,
    body: Arc<[u8]>,
    log: Arc<Mutex<Log>>,
    slice: usize,
    beat: Duration,
) {
    let Ok((path, range)) = read_head(&mut stream).await else {
        return;
    };
    let total = body.len() as u64;
    let mut answering = None;
    let (head, bytes) = match range {
        Some((start, end)) => {
            answering = Some(Answering::start(&log));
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
    log.lock().unwrap().paths.push(path);
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let pieces = bytes.chunks(slice).count();
    for (index, piece) in bytes.chunks(slice).enumerate() {
        if index + 1 == pieces {
            answering.take();
        }
        // 客户端断开了这条连接：写失败即收工。
        if stream.write_all(piece).await.is_err() {
            return;
        }
        tokio::time::sleep(beat).await;
    }
    let _ = stream.shutdown().await;
}

/// 经 `gate` 读、按 `chunk` 分片的引擎。
fn downloader(gate: &Arc<DownloadGate>, chunk: ChunkConfig) -> Downloader {
    let config = DownloadConfig {
        chunk,
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        ..DownloadConfig::default()
    };
    let client = petalfall_base::http::build_client().expect("构建客户端");
    Downloader::new(client, config).with_gate(gate.clone())
}

/// 设置页最低的 0.1 MB/s：同时占着的连接只剩 3 条。
const LOWEST_LIMIT: u64 = 104_858;

/// 0.1 MB/s 下三个任务同时在下、每个任务两个按 16 KiB 切成 8 片的文件：不封顶时首片就是 6 个请求同时在答，
/// 首片之后每个文件 7 片齐上；封顶后三个任务合计同时在答的请求始终不超过 3 个，并且用满 3 个。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chunks_of_concurrent_tasks_share_the_connection_cap() {
    const SIZE: u64 = 128 * KIB;
    // 终点每条连接 20 KiB/s，三条合计也到不了限额：慢的是终点，客户端读到最后一段时终点刚写完，在答的数得准。
    let endpoint = Endpoint::start(SIZE, 2 * KIB as usize, Duration::from_millis(100)).await;
    let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(LOWEST_LIMIT)));
    assert_eq!(gate.capped_concurrency(64), 3);
    let chunks = ChunkConfig {
        enabled: true,
        min_split_size: 1,
        chunk_size: 16 * KIB,
        max_chunks: 16,
        chunk_concurrency: 8,
        split_below_requests: crate::chunk::SPLIT_BELOW_REQUESTS,
        excluded_hosts: Vec::new(),
    };
    let dir = tempfile::tempdir().unwrap();
    let stop = CancellationToken::new();
    let runs: Vec<_> = (0..3)
        .map(|run| {
            let tasks = (0..2)
                .map(|file| {
                    let name = format!("t{run}-f{file}");
                    DownloadTask::new(endpoint.url(&name), dir.path().join(&name)).with_size(SIZE)
                })
                .collect();
            let pool =
                DownloadPool::new(downloader(&gate, chunks.clone()), 64).with_cancel(stop.clone());
            tokio::spawn(async move { pool.download_all(tasks, None).await })
        })
        .collect();

    tokio::time::sleep(Duration::from_secs(2)).await;
    let (peak, arrived) = endpoint.ranged();
    stop.cancel();
    for run in runs {
        let outcome = tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("取消后应很快收尾")
            .unwrap();
        assert!(matches!(outcome, Err(Error::Cancelled)), "{outcome:?}");
    }

    assert_eq!(peak, 3, "三个任务的分片合计同时在答的请求");
    // 一片要 0.8 秒，两秒里名额让出又占过一轮以上，交接的那一刻也没有多出来。
    assert!(arrived >= 6, "两秒里到了 {arrived} 个分段请求");
}

/// 只有一个名额时，一个任务占着它，另一个任务的请求发不出去；占着的任务暂停后让出名额，另一个任务的请求随即发出。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_task_gives_its_connections_to_other_tasks() {
    const SIZE: u64 = 256 * KIB;
    let endpoint = Endpoint::start(SIZE, 16 * KIB as usize, Duration::from_millis(50)).await;
    let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(
        CONNECTION_FLOOR_BYTES_PER_SEC,
    )));
    let whole = ChunkConfig {
        enabled: false,
        ..ChunkConfig::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let pause = Arc::new(PauseSwitch::new());
    let first = DownloadTask::new(endpoint.url("first"), dir.path().join("first")).with_size(SIZE);
    let second =
        DownloadTask::new(endpoint.url("second"), dir.path().join("second")).with_size(SIZE);

    let paused_run = tokio::spawn({
        let pool = DownloadPool::new(
            downloader(&gate, whole.clone()).with_pause(pause.clone()),
            64,
        );
        async move { pool.download_all(vec![first], None).await }
    });
    until(|| endpoint.arrivals("first") == 1, "第一个任务应发出请求").await;
    let other_run = tokio::spawn({
        let pool = DownloadPool::new(downloader(&gate, whole), 64);
        async move { pool.download_all(vec![second], None).await }
    });
    // 按 32 KiB/s 读 256 KiB 要好几秒，这期间唯一的名额一直被第一个任务占着。
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        endpoint.arrivals("second"),
        0,
        "名额被别的任务占着时不该发请求"
    );

    pause.pause();
    until(|| endpoint.arrivals("second") == 1, "暂停的任务应让出名额").await;

    // 取消限速让两个任务很快下完：续传的请求不再等名额。
    gate.set_limit(None);
    pause.resume();
    for run in [paused_run, other_run] {
        let report = tokio::time::timeout(Duration::from_secs(10), run)
            .await
            .expect("取消限速后应很快下完")
            .unwrap()
            .unwrap();
        assert!(report.is_success(), "{:?}", report.failures);
    }
    assert_eq!(
        std::fs::metadata(dir.path().join("first")).unwrap().len(),
        SIZE
    );
    assert_eq!(
        std::fs::metadata(dir.path().join("second")).unwrap().len(),
        SIZE
    );
    assert_eq!(endpoint.arrivals("first"), 2, "暂停后续传一次");
    assert_eq!(gate.connections(), 0);
}

/// 最多等五秒，等到 `done` 为真。
async fn until(done: impl Fn() -> bool, why: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{why}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
