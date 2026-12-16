//! 单条响应流换连接：唯一的源直接送数据时文件级看门狗判了慢也换不出终点、不武装，这时由读响应体的循环盯着
//! 每条流。最近一个窗口慢得离谱、又不到线路每条连接份额峰值的一半，就放下这条连接，从断点用现建的客户端接着取。
//!
//! 下载终点用手写的 tokio TCP 服务器扮演：按路径认文件，按这个文件此前收到过几个取数据的请求决定滴灌还是快放，
//! 记下每个请求的 Range、User-Agent 与写出去的正文字节。引擎装四个组内客户端，User-Agent 依次是 `lane-0` 到
//! `lane-3`；换连接时现建的客户端依次是 `fresh-0`、`fresh-1`……看 User-Agent 就知道请求是谁发的。线路份额的
//! 峰值由同一批里另一个快速下着的文件撑起来。

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use petalfall_base::http::{HttpConfig, build_client_with, build_manual_redirect_client_with};
use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    ChunkConfig, DownloadConfig, DownloadGate, DownloadPool, DownloadTask, Downloader,
    MirrorSource, SourcePlan, WatchdogConfig,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;

/// 引擎装几个客户端，User-Agent 依次是 `lane-0`、`lane-1`……
const LANES: usize = 4;

/// 单条流最多换几次连接。
const MAX_SWAPS: u32 = 2;

/// 判慢的观察窗口。
const WINDOW: Duration = Duration::from_millis(500);

/// 慢的响应：先写 1 KiB，之后每 50 ms 写 1 KiB。一个窗口里不过二十来 KiB/s，远低于判慢门槛 64 KiB/s。
const DRIP: Pace = Pace::Steady {
    piece: 1024,
    every: Duration::from_millis(50),
};

/// 陪跑的快文件：每 20 ms 写 64 KiB，每秒几 MiB，撑起线路每条连接份额的峰值。
const BRISK: Pace = Pace::Steady {
    piece: 64 * 1024,
    every: Duration::from_millis(20),
};

/// 陪跑的快文件要下一秒上下，盖得住慢文件的头一个窗口。
const BRISK_SIZE: u64 = 3 * MIB;

/// 换掉慢连接之后「很快下完」的上限。照滴灌的速度，换不掉的话要下几十秒。
const QUICK: Duration = Duration::from_secs(4);

/// 一口气发完时每次写多少。
const FAST_PIECE: usize = 64 * 1024;

/// 一个响应的发送节奏。
#[derive(Debug, Clone, Copy)]
enum Pace {
    /// 一口气发完。
    Fast,
    /// 先写一块，之后每隔 `every` 写一块，每块 `piece` 字节。
    Steady { piece: usize, every: Duration },
}

/// 按这个文件此前收到过几个取数据的请求（解终点的 `bytes=0-0` 不算）决定这一次的节奏。
type PaceFn = fn(usize) -> Pace;

/// 第一个取数据的响应滴灌，之后的全速。
fn first_drips(earlier: usize) -> Pace {
    if earlier == 0 { DRIP } else { Pace::Fast }
}

fn always_drips(_: usize) -> Pace {
    DRIP
}

fn always_brisk(_: usize) -> Pace {
    BRISK
}

fn always_fast(_: usize) -> Pace {
    Pace::Fast
}

/// 文件内容。
#[derive(Clone)]
enum Body {
    Bytes(Arc<Vec<u8>>),
    /// 这么多个零字节，不预先分配：只用来占着限额，不核对内容。
    Zeros(u64),
}

impl Body {
    fn len(&self) -> u64 {
        match self {
            Body::Bytes(bytes) => bytes.len() as u64,
            Body::Zeros(len) => *len,
        }
    }

    fn slice(&self, from: u64, len: usize) -> Cow<'_, [u8]> {
        match self {
            Body::Bytes(bytes) => {
                let from = usize::try_from(from).unwrap();
                Cow::Borrowed(&bytes[from..from + len])
            }
            Body::Zeros(_) => Cow::Owned(vec![0; len]),
        }
    }
}

/// 服务器上的一个文件。
struct Hosted {
    path: &'static str,
    body: Body,
    pace: PaceFn,
}

/// 服务器收到的一个请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Req {
    /// 解终点的 `Range: bytes=0-0`。
    Probe,
    /// 不带 Range 的整文件请求。
    Whole,
    /// 带 Range 的请求，首尾都含。
    Range(u64, u64),
}

/// 一个请求的记录。
struct Hit {
    path: String,
    req: Req,
    agent: String,
    /// 这个请求写出去的正文字节：写成功一块记一块，客户端放下连接之后写失败的不算。
    sent: Arc<AtomicU64>,
}

/// 一个请求此刻的记录。
#[derive(Debug, Clone)]
struct Seen {
    req: Req,
    agent: String,
    sent: u64,
}

/// 手写的下载终点：支持 `Range: bytes=a-b`，每个连接只答一个请求（`Connection: close`），按到达顺序记下每个请求。
struct Server {
    addr: SocketAddr,
    hits: Arc<Mutex<Vec<Hit>>>,
}

impl Server {
    async fn start(files: Vec<Hosted>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let hits = Arc::new(Mutex::new(Vec::new()));
        let files: Arc<HashMap<&'static str, Hosted>> =
            Arc::new(files.into_iter().map(|file| (file.path, file)).collect());
        let log = hits.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, files.clone(), log.clone()));
            }
        });
        Self { addr, hits }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    /// `path` 收到的请求，按到达顺序。
    fn seen(&self, path: &str) -> Vec<Seen> {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|hit| hit.path == path)
            .map(|hit| Seen {
                req: hit.req,
                agent: hit.agent.clone(),
                sent: hit.sent.load(Ordering::SeqCst),
            })
            .collect()
    }

    fn requests(&self, path: &str) -> Vec<Req> {
        self.seen(path).into_iter().map(|seen| seen.req).collect()
    }
}

/// 请求头里用得上的几样。
struct Head {
    path: String,
    range: Option<(u64, u64)>,
    agent: String,
}

/// 读完请求头；连接提前断开返回 `Err`。
async fn read_head(stream: &mut TcpStream) -> std::io::Result<Head> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buf).await?;
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&buf[..read]);
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.lines();
    let path = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .unwrap_or_default()
        .to_owned();
    let mut range = None;
    let mut agent = String::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("range") {
            range = value.strip_prefix("bytes=").and_then(|spec| {
                let (start, end) = spec.split_once('-')?;
                Some((start.parse().ok()?, end.parse().ok()?))
            });
        } else if name.eq_ignore_ascii_case("user-agent") {
            value.clone_into(&mut agent);
        }
    }
    Ok(Head { path, range, agent })
}

async fn serve(
    mut stream: TcpStream,
    files: Arc<HashMap<&'static str, Hosted>>,
    hits: Arc<Mutex<Vec<Hit>>>,
) {
    let Ok(head) = read_head(&mut stream).await else {
        return;
    };
    let Some(file) = files.get(head.path.as_str()) else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    let req = match head.range {
        None => Req::Whole,
        Some((0, 0)) => Req::Probe,
        Some((start, end)) => Req::Range(start, end),
    };
    let sent = Arc::new(AtomicU64::new(0));
    let pace = {
        let mut hits = hits.lock().unwrap();
        let earlier = hits
            .iter()
            .filter(|hit| hit.path == head.path && hit.req != Req::Probe)
            .count();
        hits.push(Hit {
            path: head.path.clone(),
            req,
            agent: head.agent,
            sent: sent.clone(),
        });
        match req {
            Req::Probe => Pace::Fast,
            Req::Whole | Req::Range(..) => (file.pace)(earlier),
        }
    };
    let total = file.body.len();
    let (start, end) = match req {
        Req::Whole => (0, total - 1),
        Req::Probe => (0, 0),
        Req::Range(start, end) => (start, end),
    };
    let head = match req {
        Req::Whole => {
            format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n")
        }
        Req::Probe | Req::Range(..) => format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nConnection: close\r\n\r\n",
            end - start + 1
        ),
    };
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let (piece, every) = match pace {
        Pace::Fast => (FAST_PIECE, None),
        Pace::Steady { piece, every } => (piece, Some(every)),
    };
    let mut at = start;
    loop {
        let len = piece.min(usize::try_from(end + 1 - at).unwrap_or(usize::MAX));
        // 客户端放下了这条连接：写失败即收工。
        if stream.write_all(&file.body.slice(at, len)).await.is_err() {
            return;
        }
        sent.fetch_add(len as u64, Ordering::SeqCst);
        at += len as u64;
        if at > end {
            break;
        }
        if let Some(every) = every {
            tokio::time::sleep(every).await;
        }
    }
    let _ = stream.shutdown().await;
}

/// 门槛都调小：窗口 500 ms、每 100 ms 采样，低于 64 KiB/s 才算慢，照现在的速度 200 ms 内读得完的不换。
fn watchdog() -> WatchdogConfig {
    WatchdogConfig {
        window: WINDOW,
        tick: Duration::from_millis(100),
        min_bytes_per_sec: 64 * KIB,
        stream_finish_within: Duration::from_millis(200),
        max_stream_swaps: MAX_SWAPS,
        ..WatchdogConfig::default()
    }
}

fn lane_clients() -> Vec<reqwest::Client> {
    (0..LANES)
        .map(|i| {
            build_client_with(&HttpConfig {
                user_agent: format!("lane-{i}"),
                ..HttpConfig::default()
            })
            .expect("构建客户端")
        })
        .collect()
}

/// 装着换连接时现建客户端的工厂的引擎，见 [`lanes_only`]。现建的客户端 User-Agent 依次是 `fresh-0`、`fresh-1`……
fn downloader() -> Downloader {
    let built = Arc::new(AtomicUsize::new(0));
    let next_agent = move || HttpConfig {
        user_agent: format!("fresh-{}", built.fetch_add(1, Ordering::SeqCst)),
        ..HttpConfig::default()
    };
    let manual_agent = next_agent.clone();
    lanes_only().with_fresh_clients(
        move || build_client_with(&next_agent()),
        move || build_manual_redirect_client_with(&manual_agent()),
    )
}

/// 唯一的源、不跳转：文件级看门狗换不出终点，不武装。不足 1 MiB 的走单流，其余 1 MiB 一片、一次只下一片，
/// 请求的先后确定。每个源只试一次：出了别的错直接报出来，不让重试的请求混进计数。没装现建客户端的工厂，换连接
/// 也按名额的号选组内客户端。
fn lanes_only() -> Downloader {
    let config = DownloadConfig {
        chunk: ChunkConfig {
            enabled: true,
            min_split_size: MIB,
            chunk_size: MIB,
            max_chunks: 16,
            chunk_concurrency: 1,
            split_below_requests: petalfall_download::chunk::SPLIT_BELOW_REQUESTS,
            excluded_hosts: Vec::new(),
        },
        retry: RetryPolicy {
            max_attempts: 1,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 2.0,
            jitter: false,
        },
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: watchdog(),
    };
    let lanes = lane_clients();
    Downloader::new(lanes[0].clone(), config).with_lanes(lanes, Vec::new())
}

/// 确定性但不规则的负载：续传接错位置会改变 sha1。
fn payload(size: u64) -> Arc<Vec<u8>> {
    Arc::new(
        (0..size)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect(),
    )
}

async fn sha1_of_file(file: &Path) -> String {
    petalfall_base::fs::sha1_hex(file).await.unwrap()
}

async fn sha1_of(bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hashme");
    tokio::fs::write(&file, bytes).await.unwrap();
    sha1_of_file(&file).await
}

/// 用 `downloader` 同时下慢文件 `/slow.jar`（`size` 字节，节奏按 `pace`）与陪跑的快文件 `/brisk.jar`，两个都下完后
/// 核对慢文件的内容。返回慢文件的下载耗时与它在服务器上的请求记录。
async fn slow_beside_brisk(
    downloader: Downloader,
    size: u64,
    pace: PaceFn,
) -> (Duration, Vec<Seen>) {
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    let brisk_body = payload(BRISK_SIZE);
    let brisk_sha1 = sha1_of(&brisk_body).await;
    let server = Server::start(vec![
        Hosted {
            path: "/slow.jar",
            body: Body::Bytes(body),
            pace,
        },
        Hosted {
            path: "/brisk.jar",
            body: Body::Bytes(brisk_body),
            pace: always_brisk,
        },
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("slow.jar");
    let slow = DownloadTask::new(server.url("/slow.jar"), &dest)
        .with_size(size)
        .with_sha1(&sha1);
    let brisk = DownloadTask::new(server.url("/brisk.jar"), dir.path().join("brisk.jar"))
        .with_size(BRISK_SIZE)
        .with_sha1(&brisk_sha1);

    let (took, brisk_done) = tokio::join!(
        async {
            let started = Instant::now();
            downloader.download(&slow).await.expect("慢文件应下完");
            started.elapsed()
        },
        downloader.download(&brisk),
    );
    brisk_done.expect("陪跑的文件应下完");

    assert_eq!(sha1_of_file(&dest).await, sha1);
    (took, server.seen("/slow.jar"))
}

/// `resumed` 接着从 `dropped_from` 起的 `dropped`：要的是同一条流剩下的、到 `end` 为止的部分，断点在
/// `dropped` 送出的字节以内且往后挪过。返回断点。
fn assert_resumed(dropped: &Seen, dropped_from: u64, resumed: &Seen, end: u64) -> u64 {
    let Req::Range(from, to) = resumed.req else {
        panic!("应是带 Range 的续传：{resumed:?}");
    };
    assert_eq!(to, end, "续传要的是这条流剩下的部分：{resumed:?}");
    assert!(
        from > dropped_from && from <= dropped_from + dropped.sent,
        "续传从断点起：断点 {from}，被换下的那条从 {dropped_from} 起送出 {}",
        dropped.sent
    );
    from
}

/// 这个请求是组内客户端发的。
fn from_lane(seen: &Seen) -> bool {
    seen.agent.starts_with("lane-")
}

/// 这个请求是换连接时现建的客户端发的。
fn from_fresh(seen: &Seen) -> bool {
    seen.agent.starts_with("fresh-")
}

/// 换掉慢连接后很快下完，服务器为这个文件送出的正文不超过文件大小加 64 KiB。
fn assert_quick_and_lean(took: Duration, seen: &[Seen], size: u64) {
    assert!(took < QUICK, "换掉慢连接后应很快下完：{took:?}");
    let sent: u64 = seen.iter().map(|hit| hit.sent).sum();
    assert!(sent <= size + 64 * KIB, "送出 {sent}，文件 {size}");
}

/// 分片：首片的第一条响应滴灌，同一批里另一个文件全速下着。首片那条连接被换掉，从断点用现建的客户端接着取，
/// 之后全速；第二片照常用组内的客户端。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crawling_chunk_resumes_on_a_fresh_client() {
    let size = 2 * MIB;
    let (took, seen) = slow_beside_brisk(downloader(), size, first_drips).await;

    assert_eq!(
        seen.len(),
        4,
        "探测、滴灌的首片、首片续传、第二片：{seen:?}"
    );
    assert_eq!(seen[0].req, Req::Probe);
    assert_eq!(seen[1].req, Req::Range(0, MIB - 1));
    assert_resumed(&seen[1], 0, &seen[2], MIB - 1);
    assert_eq!(seen[3].req, Req::Range(MIB, size - 1));
    assert!(from_lane(&seen[1]), "滴灌的首片是组内客户端发的：{seen:?}");
    assert!(from_fresh(&seen[2]), "续传用现建的客户端：{seen:?}");
    assert!(
        from_lane(&seen[3]),
        "现建的客户端只给续传那条流用：{seen:?}"
    );
    assert_quick_and_lean(took, &seen, size);
}

/// 不足 1 MiB 的单流：整文件那条响应滴灌，用现建的客户端从断点以 Range 接着取。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crawling_whole_file_stream_resumes_on_a_fresh_client() {
    let size = 768 * KIB;
    let (took, seen) = slow_beside_brisk(downloader(), size, first_drips).await;

    assert_eq!(seen.len(), 2, "滴灌的整文件、续传：{seen:?}");
    assert_eq!(seen[0].req, Req::Whole);
    assert_resumed(&seen[0], 0, &seen[1], size - 1);
    assert!(from_lane(&seen[0]), "{seen:?}");
    assert!(from_fresh(&seen[1]), "续传用现建的客户端：{seen:?}");
    assert_quick_and_lean(took, &seen, size);
}

/// 没装现建客户端的工厂（直接用引擎时）照样换：续传按名额的号用组内的客户端，从断点接着取，很快下完。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_client_factory_the_swap_resumes_on_a_lane_client() {
    let size = 768 * KIB;
    let (took, seen) = slow_beside_brisk(lanes_only(), size, first_drips).await;

    assert_eq!(seen.len(), 2, "滴灌的整文件、续传：{seen:?}");
    assert_eq!(seen[0].req, Req::Whole);
    assert_resumed(&seen[0], 0, &seen[1], size - 1);
    assert!(seen.iter().all(from_lane), "都是组内客户端发的：{seen:?}");
    assert_quick_and_lean(took, &seen, size);
}

/// 整条线路都慢、人人一个速度：四个文件同时滴灌，谁也不比份额的一半慢，一次都不换，每个文件只请求一次。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_evenly_slow_link_swaps_nothing() {
    const PATHS: [&str; 4] = ["/f0.jar", "/f1.jar", "/f2.jar", "/f3.jar"];
    let size = 32 * KIB;
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    let server = Server::start(
        PATHS
            .into_iter()
            .map(|path| Hosted {
                path,
                body: Body::Bytes(body.clone()),
                pace: always_drips,
            })
            .collect(),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let tasks = PATHS
        .into_iter()
        .map(|path| {
            DownloadTask::new(server.url(path), dir.path().join(&path[1..]))
                .with_size(size)
                .with_sha1(&sha1)
        })
        .collect();

    let started = Instant::now();
    let report = DownloadPool::new(downloader(), PATHS.len())
        .download_all(tasks, None)
        .await
        .expect("这批不该整批失败");
    let took = started.elapsed();

    assert_eq!(
        report.succeeded,
        PATHS.len(),
        "失败明细：{:?}",
        report.failures
    );
    for path in PATHS {
        assert_eq!(server.requests(path), vec![Req::Whole], "{path} 只请求一次");
    }
    // 滴灌 32 KiB 至少要 31 个间隔：判过好几个窗口都没换，而不是没来得及判。
    assert!(took > 2 * WINDOW, "耗时 {took:?}");
}

/// 怎么换都慢：每条响应都滴灌。换满上限之后照旧读到底，文件照样下完；请求一共 1 + 上限次，断点一次比一次靠后，
/// 每次换都用一个新建的客户端。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_slow_on_every_connection_stops_swapping_at_the_cap() {
    let size = 48 * KIB;
    let (_, seen) = slow_beside_brisk(downloader(), size, always_drips).await;

    assert_eq!(
        seen.len(),
        1 + MAX_SWAPS as usize,
        "整文件一次加换满的续传：{seen:?}"
    );
    assert_eq!(seen[0].req, Req::Whole);
    let mut from = 0;
    for pair in seen.windows(2) {
        from = assert_resumed(&pair[0], from, &pair[1], size - 1);
    }
    assert!(from_lane(&seen[0]), "{seen:?}");
    assert!(
        seen[1..].iter().all(from_fresh),
        "续传都用现建的客户端：{seen:?}"
    );
    let mut agents: Vec<&str> = seen.iter().map(|hit| hit.agent.as_str()).collect();
    agents.sort_unstable();
    agents.dedup();
    assert_eq!(agents.len(), seen.len(), "每次换都是新建的一个：{seen:?}");
}

/// 任务限速、读取在闸前等着：慢文件滴灌，同一批里另一个大文件被限速拦着，每个窗口里都有读取在闸前等过。
/// 慢文件比份额的一半慢得多，也一次都不换。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_held_back_by_the_speed_limit_is_not_swapped() {
    let size = 32 * KIB;
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    // 限速 1 MiB/s 下要下一分钟，一直有读取在闸前等；慢文件下完就不再等它。
    let hog_size = 64 * MIB;
    let server = Server::start(vec![
        Hosted {
            path: "/slow.jar",
            body: Body::Bytes(body),
            pace: always_drips,
        },
        Hosted {
            path: "/hog.bin",
            body: Body::Zeros(hog_size),
            pace: always_fast,
        },
    ])
    .await;
    let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(MIB)));
    let downloader = downloader().with_gate(gate.clone());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("slow.jar");
    let slow = DownloadTask::new(server.url("/slow.jar"), &dest)
        .with_size(size)
        .with_sha1(&sha1);
    let hog =
        DownloadTask::new(server.url("/hog.bin"), dir.path().join("hog.bin")).with_size(hog_size);

    let started = Instant::now();
    tokio::select! {
        done = downloader.download(&slow) => done.expect("限速下慢文件应照常下完"),
        done = downloader.download(&hog) => panic!("占着限额的大文件不该先下完：{done:?}"),
    }
    let took = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(server.requests("/slow.jar"), vec![Req::Whole], "一次都没换");
    assert!(gate.held() > Duration::ZERO, "限速拦住过读取");
    // 滴灌 32 KiB 至少要 31 个间隔：判过好几个窗口都没换，而不是没来得及判。
    assert!(took > 2 * WINDOW, "耗时 {took:?}");
}
