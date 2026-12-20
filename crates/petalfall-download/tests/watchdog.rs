//! 吞吐看门狗的集成测试：慢终点被放弃、向原地址换节点续传、换不出就换源、最后一个源关掉看门狗下完。
//!
//! wiremock 只能把整个响应延后，造不出「每秒只吐几 KB」的终点，所以下载终点用测试里手写的
//! tokio TCP 服务器扮演：按 Range 起点或之前收到的请求决定一口气发完还是每 200 ms 写 2 KiB。
//! 分发入口（每次请求 302 到某个节点）用 wiremock 扮演：第一次跳到慢节点，之后跳到快节点。

use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use petalfall_base::retry::RetryPolicy;
use petalfall_download::watchdog::WATCHDOG_MIN_FILE_SIZE;
use petalfall_download::{
    CancellationToken, ChunkConfig, CredentialScope, DownloadConfig, DownloadCredential,
    DownloadGate, DownloadPool, DownloadTask, Downloader, MirrorSource, SourceHealth, SourcePlan,
    SourceResolver, WatchdogConfig,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MIB: u64 = 1 << 20;

/// 慢终点每次写这么多。
const DRIP_SLICE: usize = 2 * 1024;
/// 慢终点两次写之间的间隔：合 10 KiB/s，远低于测试阈值 64 KiB/s。
const DRIP_EVERY: Duration = Duration::from_millis(200);
/// 整个响应体都滴灌。
const DRIP_ALL: usize = usize::MAX;

/// 测试用看门狗：窗口 1 秒、每 100 ms 采样、低于 64 KiB/s 判慢，其余取默认（只盯大于 1 MiB 的文件）。
fn test_watchdog() -> WatchdogConfig {
    WatchdogConfig {
        window: Duration::from_secs(1),
        tick: Duration::from_millis(100),
        min_bytes_per_sec: 64 * 1024,
        ..WatchdogConfig::default()
    }
}

/// 1 MiB 一片、一次只下一片：分片的先后顺序确定，「哪一片慢」由服务器按 Range 起点决定。
fn one_at_a_time(chunk_size: u64) -> ChunkConfig {
    ChunkConfig {
        enabled: true,
        min_split_size: 1,
        chunk_size,
        max_chunks: 16,
        chunk_concurrency: 1,
        split_below_requests: petalfall_download::chunk::SPLIT_BELOW_REQUESTS,
        excluded_hosts: Vec::new(),
    }
}

fn fast_policy() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 3,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(4),
        multiplier: 2.0,
        jitter: false,
    }
}

fn config(chunk: ChunkConfig, sources: SourcePlan) -> DownloadConfig {
    DownloadConfig {
        chunk,
        retry: fast_policy(),
        sources,
        watchdog: test_watchdog(),
    }
}

fn single_source() -> SourcePlan {
    SourcePlan::new(vec![MirrorSource::Official])
}

fn client() -> reqwest::Client {
    petalfall_base::http::build_client().expect("构建客户端")
}

/// 确定性但不规则的负载：拼错分片的位置会改变 sha1。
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

/// 目录里只剩目标文件：临时文件与分片都已清理。
fn only_dest_left(dir: &Path, dest: &Path) {
    let left: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(left, vec![dest.to_path_buf()], "不应留下中间文件");
}

/// 下载终点收到的一个请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Req {
    /// 解终点的 `Range: bytes=0-0`：分片之前与判慢后向原地址重取终点时都会发。
    Probe,
    /// 不带 Range 的整文件请求。
    Whole,
    /// 从这个字节起的分片请求。
    From(u64),
}

/// 此前还没有收到过分片请求：解终点的探测不算。
fn no_chunk_yet(seen: &[Req]) -> bool {
    !seen.iter().any(|req| matches!(req, Req::From(_)))
}

/// 下载终点对一个请求的发送节奏。解终点的 `bytes=0-0` 照样按节奏答，正文只有一个字节。
#[derive(Debug, Clone, Copy)]
enum Pace {
    /// 一口气发完。
    Fast,
    /// 末尾这么多字节每 200 ms 写 2 KiB，之前的一口气发完。
    DripTail(usize),
    /// 整个响应体每 200 ms 写这么多字节。
    Steady(usize),
    /// 无视 Range 一律回整体 200：不支持 Range 的终点。
    NoRange,
    /// 回 503。
    Unavailable,
}

/// 按本次请求与此前收到的全部请求决定节奏。
type PaceFn = fn(Req, &[Req]) -> Pace;

/// 手写的下载终点：支持 `Range: bytes=a-b`，每个连接只答一个请求（`Connection: close`），
/// 按到达顺序记下每个请求与带来的下载密钥。
struct Endpoint {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Req>>>,
    keys: Arc<Mutex<Vec<Option<String>>>>,
}

impl Endpoint {
    async fn start(body: Arc<Vec<u8>>, pace: PaceFn) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let keys = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let key_log = keys.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(
                    stream,
                    body.clone(),
                    log.clone(),
                    key_log.clone(),
                    pace,
                ));
            }
        });
        Self { addr, seen, keys }
    }

    fn url(&self, route: &str) -> String {
        format!("http://{}{route}", self.addr)
    }

    /// 收到的全部请求，按到达顺序。
    fn requests(&self) -> Vec<Req> {
        self.seen.lock().unwrap().clone()
    }

    /// 收到的分片请求的起点，按到达顺序；解终点的 `bytes=0-0` 不算。
    fn range_starts(&self) -> Vec<u64> {
        self.requests()
            .into_iter()
            .filter_map(|req| match req {
                Req::From(start) => Some(start),
                Req::Probe | Req::Whole => None,
            })
            .collect()
    }

    /// 每个请求带来的 `x-api-key` 值，按到达顺序；没带为 `None`。
    fn api_keys(&self) -> Vec<Option<String>> {
        self.keys.lock().unwrap().clone()
    }
}

/// 读完请求头；返回 Range 区间（不带 Range 为 `None`）与 `x-api-key` 的值，连接提前断开返回 `Err`。
async fn read_range(
    stream: &mut TcpStream,
) -> std::io::Result<(Option<(u64, u64)>, Option<String>)> {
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
    let range = text
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .and_then(|spec| {
            let (start, end) = spec.trim().split_once('-')?;
            Some((start.parse().ok()?, end.parse().ok()?))
        });
    let api_key = text
        .lines()
        .find_map(|line| line.strip_prefix("x-api-key:"))
        .map(|value| value.trim().to_owned());
    Ok((range, api_key))
}

async fn answer(
    mut stream: TcpStream,
    body: Arc<Vec<u8>>,
    log: Arc<Mutex<Vec<Req>>>,
    key_log: Arc<Mutex<Vec<Option<String>>>>,
    pace: PaceFn,
) {
    let Ok((range, api_key)) = read_range(&mut stream).await else {
        return;
    };
    key_log.lock().unwrap().push(api_key);
    let req = match range {
        None => Req::Whole,
        Some((0, 0)) => Req::Probe,
        Some((start, _)) => Req::From(start),
    };
    let pace = {
        let mut seen = log.lock().unwrap();
        let pace = pace(req, &seen);
        seen.push(req);
        pace
    };
    if matches!(pace, Pace::Unavailable) {
        let head =
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes()).await;
        return;
    }
    let range = if matches!(pace, Pace::NoRange) {
        None
    } else {
        range
    };
    let total = body.len();
    let (head, slice) = match range {
        Some((start, end)) => (
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nConnection: close\r\n\r\n",
                end - start + 1
            ),
            &body[start as usize..=end as usize],
        ),
        None => (
            format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"),
            &body[..],
        ),
    };
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let (tail, beat) = match pace {
        Pace::Unavailable => return,
        Pace::Fast | Pace::NoRange => (0, DRIP_SLICE),
        Pace::DripTail(tail) => (tail.min(slice.len()), DRIP_SLICE),
        Pace::Steady(beat) => (slice.len(), beat),
    };
    let (quick, slow) = slice.split_at(slice.len() - tail);
    if stream.write_all(quick).await.is_err() {
        return;
    }
    for piece in slow.chunks(beat) {
        tokio::time::sleep(DRIP_EVERY).await;
        // 客户端放弃了这条连接：写失败即收工。
        if stream.write_all(piece).await.is_err() {
            return;
        }
    }
    let _ = stream.shutdown().await;
}

/// 扮演分发入口：第一次 302 到 `first`，之后每次 302 到 `then`。
async fn redirector(route: &str, first: &str, then: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", first))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", then))
        .with_priority(2)
        .mount(&server)
        .await;
    server
}

/// 扮演分发入口：依次 302 到 `hops` 里的地址，用完后一直跳到最后一个。
async fn redirect_chain(route: &str, hops: &[String]) -> MockServer {
    let server = MockServer::start().await;
    for (index, hop) in hops.iter().enumerate() {
        let priority = u8::try_from(index + 1).expect("跳转链不长");
        let mock = Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", hop.as_str()))
            .with_priority(priority);
        let mock = if index + 1 < hops.len() {
            mock.up_to_n_times(1)
        } else {
            mock
        };
        mock.mount(&server).await;
    }
    server
}

async fn origin_gets(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .expect("开启了请求记录")
        .len()
}

fn probe_then_fast(_: Req, _: &[Req]) -> Pace {
    Pace::Fast
}

/// 解终点的探测照常秒回，真正的传输滴灌。
fn probe_then_drip(req: Req, _: &[Req]) -> Pace {
    match req {
        Req::Probe => Pace::Fast,
        Req::Whole | Req::From(_) => Pace::DripTail(DRIP_ALL),
    }
}

/// 3 MiB 切三片，慢节点前两片快放、第三片滴灌：第三片被放弃，向原地址换到快节点只续传第三片，
/// 前两片不重下，文件完整。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_endpoint_is_abandoned_and_only_unfinished_chunks_resume_on_a_new_node() {
    let total = 3 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), |req, _| match req {
        Req::From(start) if start >= 2 * MIB => Pace::DripTail(DRIP_ALL),
        Req::Probe | Req::Whole | Req::From(_) => Pace::Fast,
    })
    .await;
    let fast = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = redirector(
        "/maven/big.jar",
        &slow.url("/node/big.jar?s=first&e=1"),
        &fast.url("/node/big.jar?s=second&e=2"),
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), single_source()));
    let task = DownloadTask::new(format!("{}/maven/big.jar", origin.uri()), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader.download(&task).await.expect("换节点后应下完");
    let elapsed = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    // 第三片滴灌的几 KiB 没攒满写缓冲、没落盘，续传起点仍是这一片的开头。
    assert_eq!(
        fast.requests(),
        vec![Req::Probe, Req::From(2 * MIB)],
        "快节点：重取终点的探测，之后只续传没下完的第三片"
    );
    assert_eq!(
        slow.requests(),
        vec![Req::Probe, Req::From(0), Req::From(MIB), Req::From(2 * MIB)],
        "慢节点上前两片各只请求一次"
    );
    assert_eq!(origin_gets(&origin).await, 2, "首次取终点 + 判慢后重取一次");
    // 第三片全靠滴灌要 100 秒以上。
    assert!(elapsed < Duration::from_secs(10), "耗时 {elapsed:?}");
    only_dest_left(dir.path(), &dest);
}

/// 声明大小 `size` 的文件在先快后慢的终点上下载：末尾 24 KiB 滴灌约 2.4 秒，长于 1 秒窗口。
/// 返回分发入口收到的请求数与两个节点各自收到的请求。
async fn floor_case(size: u64) -> (usize, Vec<Req>, Vec<Req>, Duration) {
    let body = payload(size);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), |req, _| match req {
        Req::Probe => Pace::Fast,
        Req::Whole | Req::From(_) => Pace::DripTail(24 * 1024),
    })
    .await;
    let fast = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = redirector(
        "/maven/lib.jar",
        &slow.url("/lib.jar"),
        &fast.url("/lib.jar"),
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("lib.jar");
    // 4 MiB 一片：两个大小都只切一片，差别只在看门狗盯不盯。
    let downloader = Downloader::new(client(), config(one_at_a_time(4 * MIB), single_source()));
    let task = DownloadTask::new(format!("{}/maven/lib.jar", origin.uri()), &dest)
        .with_size(size)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader.download(&task).await.expect("应下完");
    let elapsed = started.elapsed();
    assert_eq!(sha1_of_file(&dest).await, sha1);
    only_dest_left(dir.path(), &dest);
    (
        origin_gets(&origin).await,
        slow.requests(),
        fast.requests(),
        elapsed,
    )
}

/// 恰为下限大小的文件不受看门狗管：慢也在原终点上下完，分发入口只被问一次；
/// 大一个字节就会判慢并向原地址重取终点。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_at_the_size_floor_are_never_watched() {
    let ((at_floor, floor_slow, floor_fast, floor_elapsed), (above, above_slow, above_fast, _)) = tokio::join!(
        floor_case(WATCHDOG_MIN_FILE_SIZE),
        floor_case(WATCHDOG_MIN_FILE_SIZE + 1)
    );

    assert_eq!(at_floor, 1, "不盯的文件不会重取终点");
    assert_eq!(floor_slow, vec![Req::Probe, Req::From(0)]);
    assert!(floor_fast.is_empty(), "不该换到快节点：{floor_fast:?}");
    assert!(
        floor_elapsed > test_watchdog().window,
        "传输时长要长于窗口，才说明是没盯而不是没来得及判：{floor_elapsed:?}"
    );

    assert_eq!(above, 2, "大一个字节就会判慢并重取终点");
    assert_eq!(above_slow, vec![Req::Probe, Req::From(0)]);
    // 慢节点先快放了大半：唯一一片在快节点上从落了盘的断点接着要。
    let resumed_at = match above_fast.as_slice() {
        [Req::Probe, Req::From(start)] => *start,
        other => panic!("快节点上应是探测加一次续传：{other:?}"),
    };
    assert!(
        resumed_at > 0 && resumed_at < WATCHDOG_MIN_FILE_SIZE + 1,
        "唯一一片在快节点上从断点续传：{above_fast:?}"
    );
}

/// Official 指向分发入口，BmclApi 指向另一台快服务器。
struct TwoSources {
    official: String,
    mirror: String,
}

impl SourceResolver for TwoSources {
    fn resolve(&self, _url: &str, source: MirrorSource) -> petalfall_download::Result<String> {
        Ok(match source {
            MirrorSource::Official => self.official.clone(),
            MirrorSource::BmclApi => self.mirror.clone(),
        })
    }
}

struct SameNodeOutcome {
    origin_url: String,
    mirror_url: String,
    origin_gets: usize,
    slow: Vec<Req>,
    mirror: Vec<Req>,
    health: Arc<SourceHealth>,
}

/// 分发入口每次都跳回同一个慢节点，第二个源是快服务器。`threshold` 是健康表的熔断阈值。
async fn same_node_case(threshold: u32) -> SameNodeOutcome {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), probe_then_drip).await;
    let mirror = Endpoint::start(body.clone(), probe_then_fast).await;
    let node = slow.url("/node/f.jar?s=same&e=1");
    let origin = redirector("/f.jar", &node, &node).await;
    let origin_url = format!("{}/f.jar", origin.uri());
    let mirror_url = mirror.url("/f.jar");

    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: origin_url.clone(),
            mirror: mirror_url.clone(),
        }),
    );
    let health = Arc::new(SourceHealth::with_policy(
        threshold,
        Duration::from_secs(60),
    ));
    let downloader = Downloader::with_health(
        client(),
        config(one_at_a_time(MIB), sources),
        health.clone(),
    );
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new("https://official.example/f.jar", &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader
        .download(&task)
        .await
        .expect("应在第二个源上下完");
    assert_eq!(sha1_of_file(&dest).await, sha1);
    only_dest_left(dir.path(), &dest);
    SameNodeOutcome {
        origin_url,
        mirror_url,
        origin_gets: origin_gets(&origin).await,
        slow: slow.requests(),
        mirror: mirror.requests(),
        health,
    }
}

/// 原地址始终跳回同一个慢节点：换不出新终点即换源，在第二个源上下完；第一个源的主机记一次故障。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_that_keeps_sending_the_same_slow_node_is_left_for_the_next_source() {
    let (trip_at_one, trip_at_two) = tokio::join!(same_node_case(1), same_node_case(2));

    for outcome in [&trip_at_one, &trip_at_two] {
        assert_eq!(outcome.origin_gets, 2, "首次取终点 + 判慢后重取一次");
        assert_eq!(
            outcome.slow,
            vec![Req::Probe, Req::From(0), Req::Probe],
            "慢节点：探测、首片滴灌、重取终点时又被跳回来"
        );
        // 首片滴灌的几 KiB 没攒满写缓冲、没落盘，第二个源上首片仍从头要。
        assert_eq!(
            outcome.mirror,
            vec![Req::Probe, Req::From(0), Req::From(MIB)],
            "第二个源：解终点、首片从头下、第二片接着下"
        );
        assert!(!outcome.health.is_tripped(&outcome.mirror_url));
    }
    assert!(
        trip_at_one.health.is_tripped(&trip_at_one.origin_url),
        "慢源记了故障"
    );
    assert!(
        !trip_at_two.health.is_tripped(&trip_at_two.origin_url),
        "只记了一次故障，阈值 2 时不熔断"
    );
}

/// 分发入口每次跳转都给同一个慢节点签上新的签名与过期时间：节点没换，地址却逐字不同。
/// 认出是同一个节点就换源，不在它上面再白等一个窗口。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_re_signed_address_of_the_same_slow_node_is_not_a_new_endpoint() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), probe_then_drip).await;
    let mirror = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = redirector(
        "/f.jar",
        &slow.url("/node/f.jar?s=first&e=1"),
        &slow.url("/node/f.jar?s=second&e=2"),
    )
    .await;
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: format!("{}/f.jar", origin.uri()),
            mirror: mirror.url("/f.jar"),
        }),
    );
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), sources));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new("https://official.example/f.jar", &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader
        .download(&task)
        .await
        .expect("应在第二个源上下完");

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        origin_gets(&origin).await,
        2,
        "首次取终点 + 判慢后重取一次，认出还是同一个节点就不再问"
    );
    assert_eq!(
        slow.requests(),
        vec![Req::Probe, Req::From(0), Req::Probe],
        "同一个慢节点只滴灌过一次"
    );
    assert_eq!(
        mirror.requests(),
        vec![Req::Probe, Req::From(0), Req::From(MIB)],
        "第二个源上从头下完"
    );
    only_dest_left(dir.path(), &dest);
}

/// 只有一个候选、原地址跳到一个第一次连接慢后面快的节点：判慢后照旧向原地址重取终点，仍是这个节点，
/// 作为最后一个源关掉看门狗再来，照样下完。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_source_finishes_with_the_watchdog_off() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let node = Endpoint::start(body.clone(), |req, seen| match req {
        Req::From(_) if no_chunk_yet(seen) => Pace::DripTail(DRIP_ALL),
        Req::Probe | Req::Whole | Req::From(_) => Pace::Fast,
    })
    .await;
    let hop = node.url("/only.jar?s=a&e=1");
    let origin = redirector("/only.jar", &hop, &hop).await;
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), single_source()));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("only.jar");
    let task = DownloadTask::new(format!("{}/only.jar", origin.uri()), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader
        .download(&task)
        .await
        .expect("最后一个源上慢也要下完");
    let elapsed = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        origin_gets(&origin).await,
        3,
        "首次取终点、判慢后重取一次、关掉看门狗那一轮再取一次"
    );
    assert_eq!(
        node.requests(),
        vec![
            // 第一轮：探测、首片滴灌被判慢、向原地址重取终点仍是自己。
            Req::Probe,
            Req::From(0),
            Req::Probe,
            // 关掉看门狗的一轮：探测、首片从头下（滴灌的几 KiB 没攒满写缓冲、没落盘）、第二片。
            Req::Probe,
            Req::From(0),
            Req::From(MIB),
        ]
    );
    assert!(elapsed < Duration::from_secs(10), "耗时 {elapsed:?}");
    only_dest_left(dir.path(), &dest);
}

/// 没有 sha1 的文件在唯一的源上判慢（原地址跳到节点，才会盯）：关掉看门狗续传时，已下完的分片照样复用。
/// 分片是同一个源写的，换源前那条「没有 sha1 就清分片」的纪律不适用。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_source_keeps_finished_chunks_of_a_file_without_sha1() {
    let total = 3 * MIB;
    let body = payload(total);
    let node = Endpoint::start(body.clone(), |req, seen| match req {
        Req::From(start) if start == 2 * MIB && !seen.contains(&Req::From(2 * MIB)) => {
            Pace::DripTail(DRIP_ALL)
        }
        Req::Probe | Req::Whole | Req::From(_) => Pace::Fast,
    })
    .await;
    let hop = node.url("/nosha.jar?s=a&e=1");
    let origin = redirector("/nosha.jar", &hop, &hop).await;
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), single_source()));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("nosha.jar");
    let task = DownloadTask::new(format!("{}/nosha.jar", origin.uri()), &dest).with_size(total);

    downloader
        .download(&task)
        .await
        .expect("最后一个源上慢也要下完");

    assert_eq!(std::fs::read(&dest).unwrap(), *body);
    assert_eq!(
        node.requests(),
        vec![
            // 看门狗盯着的一轮：探测、前两片快放、第三片滴灌被判慢、向原地址重取终点仍是自己。
            Req::Probe,
            Req::From(0),
            Req::From(MIB),
            Req::From(2 * MIB),
            Req::Probe,
            // 关掉看门狗的一轮：探测、前两片复用、只续第三片。
            Req::Probe,
            Req::From(2 * MIB),
        ]
    );
    only_dest_left(dir.path(), &dest);
}

/// 滴灌这么多尾巴约 2.4 秒，远长于 1 秒的窗口：盯着的话一定判慢。
const SLOW_TAIL: usize = 24 * 1024;

/// 唯一的源直接送数据、不跳转（CurseForge、Modrinth 的 CDN 就是这样），送得每秒只有几 KB。
/// 返回终点收到的请求与耗时。
async fn lone_direct_source_case(chunk: ChunkConfig, pace: PaceFn) -> (Vec<Req>, Duration) {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let node = Endpoint::start(body.clone(), pace).await;
    let downloader = Downloader::new(client(), config(chunk, single_source()));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("direct.jar");
    let task = DownloadTask::new(node.url("/direct.jar"), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader
        .download(&task)
        .await
        .expect("唯一的源慢也要下完");
    let elapsed = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    only_dest_left(dir.path(), &dest);
    (node.requests(), elapsed)
}

/// 没有别的源、原地址也不跳转：判慢后重新取到的还是这个节点，掐断换不来任何东西。分片与整文件单流
/// 都不盯，一轮请求慢慢下完，不报 SlowEndpoint、不重取终点。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lone_source_serving_directly_is_never_cut() {
    let whole = ChunkConfig {
        enabled: false,
        ..one_at_a_time(MIB)
    };
    let ((chunked, chunked_elapsed), (streamed, streamed_elapsed)) = tokio::join!(
        lone_direct_source_case(one_at_a_time(MIB), |req, _| match req {
            Req::From(0) => Pace::DripTail(SLOW_TAIL),
            Req::Probe | Req::Whole | Req::From(_) => Pace::Fast,
        }),
        lone_direct_source_case(whole, |_, _| Pace::DripTail(SLOW_TAIL)),
    );

    assert_eq!(
        chunked,
        vec![Req::Probe, Req::From(0), Req::From(MIB)],
        "只有一轮：探测、首片慢慢下完、第二片"
    );
    assert_eq!(streamed, vec![Req::Whole], "整文件只请求一次");
    for elapsed in [chunked_elapsed, streamed_elapsed] {
        assert!(
            elapsed > 2 * test_watchdog().window,
            "慢段长过窗口，才说明是没盯而不是没来得及判：{elapsed:?}"
        );
    }
}

/// 直接送数据的源判慢，后面还有源：照旧重取终点、换不出就换源，只有最后一个源才不盯。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_direct_slow_source_is_still_left_while_later_sources_remain() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), probe_then_drip).await;
    let mirror = Endpoint::start(body.clone(), probe_then_fast).await;
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: slow.url("/f.jar"),
            mirror: mirror.url("/f.jar"),
        }),
    );
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), sources));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new("https://official.example/f.jar", &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader
        .download(&task)
        .await
        .expect("应在第二个源上下完");

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        slow.requests(),
        vec![Req::Probe, Req::From(0), Req::Probe],
        "探测、首片滴灌被判慢、向原地址重取终点仍是自己"
    );
    assert_eq!(
        mirror.requests(),
        vec![Req::Probe, Req::From(0), Req::From(MIB)],
        "第二个源上从头下完"
    );
    only_dest_left(dir.path(), &dest);
}

/// 第一个源只是慢、后面的源根本没有这个文件（镜像还没同步到的新版本就是这样）：换源失败后回到慢源，
/// 关掉看门狗在它上面下完，而不是把一个本来下得完的文件判成装不上。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_source_is_finished_with_the_watchdog_off_when_every_later_source_fails() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let node = Endpoint::start(body.clone(), |req, seen| match req {
        Req::From(_) if no_chunk_yet(seen) => Pace::DripTail(DRIP_ALL),
        _ => Pace::Fast,
    })
    .await;
    let mirror = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&mirror)
        .await;
    let official_url = node.url("/f.jar");
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: official_url.clone(),
            mirror: format!("{}/f.jar", mirror.uri()),
        }),
    );
    let health = Arc::new(SourceHealth::with_policy(1, Duration::from_secs(60)));
    let downloader = Downloader::with_health(
        client(),
        config(one_at_a_time(MIB), sources),
        health.clone(),
    );
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new("https://official.example/f.jar", &dest)
        .with_size(total)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader
        .download(&task)
        .await
        .expect("后面的源都失败时，慢源上关掉看门狗也要下完");
    let elapsed = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        node.requests(),
        vec![
            // 看门狗盯着的一轮：探测、首片滴灌被判慢、向原地址重取终点仍是自己。
            Req::Probe,
            Req::From(0),
            Req::Probe,
            // 镜像 404 之后回到这里、关掉看门狗的一轮：探测、首片重下、第二片。
            Req::Probe,
            Req::From(0),
            Req::From(MIB),
        ]
    );
    assert!(origin_gets(&mirror).await >= 1, "镜像确实试过");
    assert!(
        !health.is_tripped(&official_url),
        "慢源最后下成了，之前记的故障一笔勾销"
    );
    assert!(elapsed < Duration::from_secs(10), "耗时 {elapsed:?}");
    only_dest_left(dir.path(), &dest);
}

/// 轮询直到 `cond` 成立；15 s 内不成立说明现场没造出来，测试本身有问题。
async fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !cond() {
        assert!(Instant::now() < deadline, "等待超时：{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 看门狗武装着、首片正在滴灌时用户取消：返回取消而不是判慢，中间文件清干净。
/// 窗口放到用例碰不到的长度：满载时走到取消这一步可能超过一个测试窗口，看门狗抢先判慢就不是要造的局面了。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn user_cancel_while_armed_returns_cancelled_quickly() {
    let total = 2 * MIB;
    let node = Endpoint::start(payload(total), probe_then_drip).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("cancel.jar");
    let task = DownloadTask::new(node.url("/cancel.jar"), &dest).with_size(total);
    let token = CancellationToken::new();
    let armed = DownloadConfig {
        watchdog: WatchdogConfig {
            window: Duration::from_secs(600),
            ..test_watchdog()
        },
        ..config(one_at_a_time(MIB), single_source())
    };
    let pool = DownloadPool::new(Downloader::new(client(), armed), 1).with_cancel(token.clone());
    let download = tokio::spawn(async move { pool.download_all(vec![task], None).await });

    let part0 = dir.path().join("cancel.jar.petalfall-part0");
    wait_until("首片开始写", || part0.exists()).await;
    token.cancel();
    let err = download
        .await
        .expect("下载任务不应 panic")
        .expect_err("取消后不应成功");

    assert!(err.is_cancelled(), "应为取消，实际：{err:?}");
    assert_eq!(node.range_starts(), vec![0]);
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert!(left.is_empty(), "不应留下任何文件：{left:?}");
}

/// 判慢之后、向原地址重取终点的半路上用户取消：返回取消而不是判慢。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn user_cancel_during_endpoint_switch_wins_over_the_watchdog() {
    let total = 2 * MIB;
    let body = payload(total);
    let slow = Endpoint::start(body.clone(), probe_then_drip).await;
    let fast = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", slow.url("/f.jar")))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&origin)
        .await;
    // 重取终点的这一次迟迟不回：取消正落在换终点途中。
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", fast.url("/f.jar"))
                .set_delay(Duration::from_secs(30)),
        )
        .with_priority(2)
        .mount(&origin)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new(format!("{}/f.jar", origin.uri()), &dest).with_size(total);
    let token = CancellationToken::new();
    let pool = DownloadPool::new(
        Downloader::new(client(), config(one_at_a_time(MIB), single_source())),
        1,
    )
    .with_cancel(token.clone());
    let download = tokio::spawn(async move { pool.download_all(vec![task], None).await });

    let deadline = Instant::now() + Duration::from_secs(5);
    while origin_gets(&origin).await < 2 {
        assert!(Instant::now() < deadline, "等待超时：判慢后重取终点");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    token.cancel();
    let err = download
        .await
        .expect("下载任务不应 panic")
        .expect_err("取消后不应成功");

    assert!(err.is_cancelled(), "应为取消，实际：{err:?}");
    assert!(fast.requests().is_empty(), "还没换到新终点");
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert!(left.is_empty(), "不应留下任何文件：{left:?}");
}

/// 分片关闭的 2 MiB 文件走整文件单流：慢节点前 1 MiB 快放后面滴灌，判慢后删掉半截临时文件，
/// 向原地址换到快节点从头重下。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whole_file_stream_switches_endpoint_and_starts_over() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), |_, _| Pace::DripTail(MIB as usize)).await;
    let fast = Endpoint::start(body.clone(), |_, _| Pace::Fast).await;
    let origin = redirector(
        "/whole.jar",
        &slow.url("/whole.jar?s=a&e=1"),
        &fast.url("/whole.jar?s=b&e=2"),
    )
    .await;
    let chunk = ChunkConfig {
        enabled: false,
        ..one_at_a_time(MIB)
    };
    let downloader = Downloader::new(client(), config(chunk, single_source()));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("whole.jar");
    let task = DownloadTask::new(format!("{}/whole.jar", origin.uri()), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader.download(&task).await.expect("换节点后应下完");
    let elapsed = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(origin_gets(&origin).await, 2, "首次下载 + 判慢后重取一次");
    assert_eq!(slow.requests(), vec![Req::Whole], "慢节点只被下过一次");
    assert_eq!(
        fast.requests(),
        vec![Req::Probe, Req::Whole],
        "快节点：重取终点的探测，与不带 Range 的从头重下"
    );
    assert!(elapsed < Duration::from_secs(10), "耗时 {elapsed:?}");
    only_dest_left(dir.path(), &dest);
}

/// 限速比判慢线还低：慢在落樱自己的下载闸上，终点一直在满速送。不放弃终点、不重取终点，照常下完。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_held_back_by_the_speed_limit_is_not_slow() {
    let total = 3 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let first = Endpoint::start(body.clone(), probe_then_fast).await;
    let second = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = redirector(
        "/maven/big.jar",
        &first.url("/node/big.jar?s=first&e=1"),
        &second.url("/node/big.jar?s=second&e=2"),
    )
    .await;
    let watchdog = WatchdogConfig {
        min_bytes_per_sec: 8 * MIB,
        ..test_watchdog()
    };
    let gate = Arc::new(DownloadGate::with_limit(NonZeroU64::new(MIB)));
    let downloader = Downloader::new(
        client(),
        DownloadConfig {
            watchdog,
            ..config(one_at_a_time(MIB), single_source())
        },
    )
    .with_gate(gate.clone());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    let task = DownloadTask::new(format!("{}/maven/big.jar", origin.uri()), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    let started = Instant::now();
    downloader.download(&task).await.expect("限速下应照常下完");
    let elapsed = started.elapsed();

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(origin_gets(&origin).await, 1, "没有因为慢而重取终点");
    assert_eq!(first.range_starts(), vec![0, MIB, 2 * MIB]);
    assert!(second.requests().is_empty(), "另一个节点不该被用到");
    // 起步有一秒的额度，之后的 2 MiB 按 1 MiB/s 放行。
    assert!(elapsed >= Duration::from_millis(1500), "耗时 {elapsed:?}");
    assert!(gate.held() > Duration::ZERO);
    only_dest_left(dir.path(), &dest);
}

/// 测试用下载密钥。手写终点按小写读回请求头，取全小写免得比较时还要转换。
const API_KEY: &str = "cf-test-key";

/// 作用域只认这几台本地服务器的下载密钥。
fn scoped_credential(hosts: &[String]) -> DownloadCredential {
    DownloadCredential::curseforge(API_KEY)
        .expect("测试密钥合法")
        .with_scope(CredentialScope::new(hosts.iter().cloned(), false))
}

fn credentialed_downloader(chunk: ChunkConfig) -> Downloader {
    Downloader::new(client(), config(chunk, single_source())).with_manual_redirect_client(
        petalfall_base::http::build_manual_redirect_client().expect("构建不跳转客户端"),
    )
}

/// 分发入口每个请求带来的下载密钥，按到达顺序。
async fn origin_keys(server: &MockServer) -> Vec<Option<String>> {
    server
        .received_requests()
        .await
        .expect("开启了请求记录")
        .iter()
        .map(|r| {
            r.headers
                .get("x-api-key")
                .map(|v| v.to_str().unwrap().to_owned())
        })
        .collect()
}

/// 带密钥的分片下载判慢换节点：向原地址重取终点那一跳、新节点上的续传请求，都按作用域带上密钥。
/// 判慢后的重取终点若绕开逐跳规则改用自动跳转的客户端，原地址与新节点都会收到没带密钥的请求。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn credentialed_chunked_download_keeps_the_key_on_the_switched_node() {
    let total = 3 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), |req, _| match req {
        Req::From(start) if start >= 2 * MIB => Pace::DripTail(DRIP_ALL),
        _ => Pace::Fast,
    })
    .await;
    let fast = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = redirector(
        "/files/big.jar",
        &slow.url("/node/big.jar?s=first&e=1"),
        &fast.url("/node/big.jar?s=second&e=2"),
    )
    .await;
    let credential = scoped_credential(&[
        origin.address().to_string(),
        slow.addr.to_string(),
        fast.addr.to_string(),
    ]);

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    let task = DownloadTask::new(format!("{}/files/big.jar", origin.uri()), &dest)
        .with_size(total)
        .with_sha1(&sha1)
        .with_credential(credential);
    credentialed_downloader(one_at_a_time(MIB))
        .download(&task)
        .await
        .expect("换节点后应下完");

    let key = Some(API_KEY.to_owned());
    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        origin_keys(&origin).await,
        vec![key.clone(), key.clone()],
        "首次取终点与判慢后重取，都带密钥"
    );
    assert_eq!(fast.requests(), vec![Req::Probe, Req::From(2 * MIB)]);
    assert_eq!(
        fast.api_keys(),
        vec![key.clone(), key.clone()],
        "新节点上的探测与续传都带密钥"
    );
    assert_eq!(slow.api_keys(), vec![key; 4]);
    only_dest_left(dir.path(), &dest);
}

/// 带密钥的整文件单流判慢换节点：新节点在作用域外时，探测与从头重下都不带密钥，
/// 作用域内的原地址与慢节点照常带。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn credentialed_whole_file_switch_decides_the_key_per_hop() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let slow = Endpoint::start(body.clone(), |_, _| Pace::DripTail(MIB as usize)).await;
    let fast = Endpoint::start(body.clone(), |_, _| Pace::Fast).await;
    let origin = redirector(
        "/whole.jar",
        &slow.url("/whole.jar?s=a&e=1"),
        &fast.url("/whole.jar?s=b&e=2"),
    )
    .await;
    let credential = scoped_credential(&[origin.address().to_string(), slow.addr.to_string()]);
    let chunk = ChunkConfig {
        enabled: false,
        ..one_at_a_time(MIB)
    };

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("whole.jar");
    let task = DownloadTask::new(format!("{}/whole.jar", origin.uri()), &dest)
        .with_size(total)
        .with_sha1(&sha1)
        .with_credential(credential);
    credentialed_downloader(chunk)
        .download(&task)
        .await
        .expect("换节点后应下完");

    let key = Some(API_KEY.to_owned());
    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(origin_keys(&origin).await, vec![key.clone(), key.clone()]);
    assert_eq!(slow.api_keys(), vec![key], "慢节点在作用域内");
    assert_eq!(
        fast.api_keys(),
        vec![None, None],
        "作用域外的新节点：重取终点的探测与从头重下都不带密钥"
    );
    only_dest_left(dir.path(), &dest);
}

/// 一条连接按滴灌节奏（10 KiB/s）送完这么大的文件要 3 秒，足够看满两个 1 秒窗口。
const SHARED_FILE: u64 = 30 * 1024;

/// 分摊场景的引擎参数：几十 KiB 的小文件也盯着、走整文件单流，一个文件恰好一条连接。
fn shared_config(sources: SourcePlan) -> DownloadConfig {
    DownloadConfig {
        chunk: ChunkConfig {
            enabled: false,
            ..one_at_a_time(MIB)
        },
        retry: fast_policy(),
        sources,
        watchdog: WatchdogConfig {
            min_file_size: 1024,
            ..test_watchdog()
        },
    }
}

fn trip_on_first_fault() -> Arc<SourceHealth> {
    Arc::new(SourceHealth::with_policy(1, Duration::from_secs(60)))
}

/// `files` 个文件同时从同一台主机下，每条连接都只有 10 KiB/s（低于单条下限 64 KiB/s），总速率正常。
/// 这是带宽被大家分走的样子：不该判慢，主机也不该记账。判过慢的话，向原地址重取终点会多出请求。
async fn shared_bandwidth_case(files: usize) {
    let body = payload(SHARED_FILE);
    let sha1 = sha1_of(&body).await;
    let node = Endpoint::start(body.clone(), |_, _| Pace::DripTail(DRIP_ALL)).await;
    let url = node.url("/shared.jar");
    let health = trip_on_first_fault();
    let downloader =
        Downloader::with_health(client(), shared_config(single_source()), health.clone());
    let dir = tempfile::tempdir().unwrap();
    let tasks = (0..files)
        .map(|index| {
            DownloadTask::new(&url, dir.path().join(format!("f{index}.jar")))
                .with_size(SHARED_FILE)
                .with_sha1(&sha1)
        })
        .collect();

    let report = DownloadPool::new(downloader, files)
        .download_all(tasks, None)
        .await
        .expect("这批不该整批失败");

    assert_eq!(report.succeeded, files, "失败明细：{:?}", report.failures);
    assert_eq!(
        node.requests(),
        vec![Req::Whole; files],
        "每个文件只请求一次：没有判慢，也没有向原地址重取终点"
    );
    assert!(!health.is_tripped(&url), "分带宽的主机不该记故障");
}

/// 全部传输同样慢、总速率正常（32 条合 320 KiB/s，高于默认下限 128 KiB/s）：不判慢。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_transfer_equally_slow_at_a_healthy_total_is_not_slow() {
    shared_bandwidth_case(32).await;
}

/// 默认的 64 并发把带宽摊薄到每条都低于下限：一个也不触发。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixty_four_transfers_sharing_the_bandwidth_never_fire() {
    shared_bandwidth_case(64).await;
}

/// 慢文件走 `slow`（第二个源是 `mirror`），其余文件都走 `steady`。
struct SlowAmongSteady {
    slow: String,
    mirror: String,
    steady: String,
}

impl SourceResolver for SlowAmongSteady {
    fn resolve(&self, url: &str, source: MirrorSource) -> petalfall_download::Result<String> {
        Ok(match (url.ends_with("/slow.jar"), source) {
            (true, MirrorSource::Official) => self.slow.clone(),
            (true, MirrorSource::BmclApi) => self.mirror.clone(),
            (false, _) => self.steady.clone(),
        })
    }
}

/// 一条 10 KiB/s，另外三条各 320 KiB/s：慢的那条连公平份额的一半都不到，判慢，账记在它的主机头上；
/// 同一批里快的主机不受牵连。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_slow_transfer_among_fast_ones_is_slow_and_blamed_on_its_host() {
    let slow_body = payload(MIB);
    let steady_body = payload(MIB);
    let sha1 = sha1_of(&slow_body).await;
    let slow = Endpoint::start(slow_body.clone(), |_, _| Pace::DripTail(DRIP_ALL)).await;
    let mirror = Endpoint::start(slow_body.clone(), |_, _| Pace::Fast).await;
    let steady = Endpoint::start(steady_body, |_, _| Pace::Steady(64 * 1024)).await;
    let slow_url = slow.url("/slow.jar");
    let steady_url = steady.url("/steady.jar");
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(SlowAmongSteady {
            slow: slow_url.clone(),
            mirror: mirror.url("/slow.jar"),
            steady: steady_url.clone(),
        }),
    );
    let health = trip_on_first_fault();
    let downloader = Downloader::with_health(client(), shared_config(sources), health.clone());
    let dir = tempfile::tempdir().unwrap();
    let mut tasks = vec![
        DownloadTask::new(
            "https://official.example/slow.jar",
            dir.path().join("slow.jar"),
        )
        .with_size(MIB)
        .with_sha1(&sha1),
    ];
    tasks.extend((0..3).map(|index| {
        DownloadTask::new(
            format!("https://official.example/steady{index}.jar"),
            dir.path().join(format!("steady{index}.jar")),
        )
        .with_size(MIB)
        .with_sha1(&sha1)
    }));

    let report = DownloadPool::new(downloader, 4)
        .download_all(tasks, None)
        .await
        .expect("这批不该整批失败");

    assert_eq!(report.succeeded, 4, "失败明细：{:?}", report.failures);
    assert_eq!(
        slow.requests(),
        vec![Req::Whole, Req::Probe],
        "慢终点：一次下载、判慢后向原地址重取一次"
    );
    assert_eq!(mirror.requests(), vec![Req::Whole], "慢文件换源下完");
    assert_eq!(steady.requests(), vec![Req::Whole; 3], "快的三条不受影响");
    assert!(health.is_tripped(&slow_url), "慢的主机记了账");
    assert!(!health.is_tripped(&steady_url), "快的主机不受牵连");
}

/// 四条连接都只有 10 KiB/s，总速率也低于下限：链路确实带不动，判慢换源，
/// 但这说明不了主机的好坏，不记故障。第二个源也快不起来（四条合 160 KiB/s，不到一个窗口下完）：
/// 真带不动的链路上没有飞快的源，飞快的源反倒证明链路没事、慢的就是原来那台主机。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_too_slow_for_everyone_is_not_blamed_on_the_host() {
    let body = payload(SHARED_FILE);
    let sha1 = sha1_of(&body).await;
    let node = Endpoint::start(body.clone(), |_, _| Pace::DripTail(DRIP_ALL)).await;
    let mirror = Endpoint::start(body.clone(), |_, _| Pace::Steady(8 * 1024)).await;
    let official_url = node.url("/f.jar");
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: official_url.clone(),
            mirror: mirror.url("/f.jar"),
        }),
    );
    let health = trip_on_first_fault();
    let downloader = Downloader::with_health(client(), shared_config(sources), health.clone());
    let dir = tempfile::tempdir().unwrap();
    let tasks = (0..4)
        .map(|index| {
            DownloadTask::new(
                "https://official.example/f.jar",
                dir.path().join(format!("f{index}.jar")),
            )
            .with_size(SHARED_FILE)
            .with_sha1(&sha1)
        })
        .collect();

    let report = DownloadPool::new(downloader, 4)
        .download_all(tasks, None)
        .await
        .expect("这批不该整批失败");

    assert_eq!(report.succeeded, 4, "失败明细：{:?}", report.failures);
    assert_eq!(
        mirror.requests(),
        vec![Req::Whole; 4],
        "四个文件都判慢换了源"
    );
    assert!(
        !health.is_tripped(&official_url),
        "主机不该因为链路慢记故障"
    );
}

/// 分片续传换到不支持 Range 的终点后回退整文件，还是同一个源：之前用掉的换终点次数接着算，
/// 不随回退清零。上限 2 次：慢节点换到无 Range 节点算一次，回退后的慢节点再换一次，然后换源。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn falling_back_from_a_node_without_range_keeps_the_switch_count() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let first = Endpoint::start(body.clone(), probe_then_drip).await;
    // 对 0-0 如实回 206、真分片却无视 Range：解终点时认作可分片，分片拿到 200 才判出不认 Range，
    // 由此回退整文件。连 0-0 也回 200 的终点在分片路径里就整文件取完，走不到回退。
    let no_range = Endpoint::start(body.clone(), |req, _| match req {
        Req::Probe => Pace::Fast,
        Req::Whole | Req::From(_) => Pace::NoRange,
    })
    .await;
    let drip: PaceFn = |_, _| Pace::DripTail(DRIP_ALL);
    let second = Endpoint::start(body.clone(), drip).await;
    let third = Endpoint::start(body.clone(), drip).await;
    let fourth = Endpoint::start(body.clone(), drip).await;
    let mirror = Endpoint::start(body.clone(), probe_then_fast).await;
    let origin = redirect_chain(
        "/f.jar",
        &[
            first.url("/f.jar"),
            no_range.url("/f.jar"),
            second.url("/f.jar"),
            third.url("/f.jar"),
            fourth.url("/f.jar"),
        ],
    )
    .await;
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: format!("{}/f.jar", origin.uri()),
            mirror: mirror.url("/f.jar"),
        }),
    );
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), sources));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new("https://official.example/f.jar", &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader
        .download(&task)
        .await
        .expect("应在第二个源上下完");

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        origin_gets(&origin).await,
        4,
        "首次取终点、第一次换终点、回退整文件、第二次换终点，之后不再问"
    );
    assert!(
        fourth.requests().is_empty(),
        "额度用完就不该再换到下一个节点"
    );
    assert_eq!(mirror.range_starts(), vec![0, MIB], "第二个源上从头下完");
    only_dest_left(dir.path(), &dest);
}

/// 换到的新终点对 Range 回 503，同一个源上重试：重试也不清零换终点次数。
/// 每次尝试都先落到一个慢节点、再换到回 503 的节点，第三次尝试时额度已用完，判慢即换源。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retrying_on_the_same_source_keeps_the_switch_count() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let first = Endpoint::start(body.clone(), probe_then_drip).await;
    let second = Endpoint::start(body.clone(), probe_then_drip).await;
    let third = Endpoint::start(body.clone(), probe_then_drip).await;
    // 解终点的 0-0 照常回 206，真分片才回 503：探测就被拒的终点换不过去，也就不占换终点次数。
    let unavailable = Endpoint::start(body.clone(), |req, _| match req {
        Req::Probe => Pace::Fast,
        Req::Whole | Req::From(_) => Pace::Unavailable,
    })
    .await;
    let mirror = Endpoint::start(body.clone(), probe_then_fast).await;
    let refusing = unavailable.url("/f.jar");
    let origin = redirect_chain(
        "/f.jar",
        &[
            first.url("/f.jar"),
            refusing.clone(),
            second.url("/f.jar"),
            refusing.clone(),
            third.url("/f.jar"),
            refusing,
        ],
    )
    .await;
    let sources = SourcePlan::with_resolver(
        vec![MirrorSource::Official, MirrorSource::BmclApi],
        Arc::new(TwoSources {
            official: format!("{}/f.jar", origin.uri()),
            mirror: mirror.url("/f.jar"),
        }),
    );
    let downloader = Downloader::new(client(), config(one_at_a_time(MIB), sources));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.jar");
    let task = DownloadTask::new("https://official.example/f.jar", &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader
        .download(&task)
        .await
        .expect("应在第二个源上下完");

    assert_eq!(sha1_of_file(&dest).await, sha1);
    assert_eq!(
        origin_gets(&origin).await,
        5,
        "两次尝试各取终点并换一次，第三次取到终点后判慢不再换"
    );
    assert_eq!(
        unavailable.range_starts(),
        vec![0, MIB, 0, MIB],
        "只换过去两次，每次两片都被拒"
    );
    assert_eq!(mirror.range_starts(), vec![0, MIB], "第二个源上从头下完");
    only_dest_left(dir.path(), &dest);
}
