//! 分片断点续传：没下完的分片从断点接着要，接错了由合并后的校验兜底并从头来。
//!
//! 下载终点用测试里手写的 tokio TCP 服务器扮演：按请求的 Range 决定发完、发一截就断开，或者回一个起点
//! 对不上的 206；记下每个分片请求的区间，分片与别的请求（解终点的 `bytes=0-0`、不带 Range 的整文件）
//! 送出的响应体字节分开计数。

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    ChunkConfig, DownloadConfig, DownloadTask, Downloader, MirrorSource, SourcePlan, WatchdogConfig,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;

/// 服务器对一个 Range 请求怎么答。
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// 照请求的区间发完。
    Full,
    /// 响应头声明整段长度，只发这么多字节就断开连接。
    CutAfter(u64),
    /// 不管请求从哪开始，都从所在 MiB 的起点发到请求的终点，Content-Range 如实写这个起点。
    Realign,
}

/// 按本次请求的区间起点与此前收到的全部请求决定怎么答。
type AnswerFn = fn(u64, &[(u64, u64)]) -> Answer;

struct Server {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<(u64, u64)>>>,
    sent: Arc<AtomicU64>,
    /// 解终点与不带 Range 的请求送出的响应体字节。
    extra: Arc<AtomicU64>,
}

impl Server {
    async fn start(body: Arc<Vec<u8>>, answer: AnswerFn) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sent = Arc::new(AtomicU64::new(0));
        let extra = Arc::new(AtomicU64::new(0));
        let (log, counter, other) = (seen.clone(), sent.clone(), extra.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(
                    stream,
                    body.clone(),
                    log.clone(),
                    counter.clone(),
                    other.clone(),
                    answer,
                ));
            }
        });
        Self {
            addr,
            seen,
            sent,
            extra,
        }
    }

    fn url(&self) -> String {
        format!("http://{}/big.jar", self.addr)
    }

    /// 收到的 Range 请求的起点，按到达顺序。
    fn starts(&self) -> Vec<u64> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|(start, _)| *start)
            .collect()
    }

    /// 分片请求送出的响应体字节总数。
    fn sent(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }

    /// 所有请求送出的响应体字节总数。
    fn sent_all(&self) -> u64 {
        self.sent() + self.extra.load(Ordering::SeqCst)
    }
}

/// 读完请求头，返回 Range 区间（不带 Range 为 `Some(None)`）；连接提前断开返回 `None`。
async fn read_range(stream: &mut TcpStream) -> Option<Option<(u64, u64)>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buf).await.ok()?;
        if read == 0 {
            return None;
        }
        head.extend_from_slice(&buf[..read]);
    }
    let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
    Some(
        text.lines()
            .find_map(|line| line.strip_prefix("range: bytes="))
            .and_then(|spec| {
                let (start, end) = spec.trim().split_once('-')?;
                Some((start.parse().ok()?, end.parse().ok()?))
            }),
    )
}

async fn serve(
    mut stream: TcpStream,
    body: Arc<Vec<u8>>,
    log: Arc<Mutex<Vec<(u64, u64)>>>,
    sent: Arc<AtomicU64>,
    extra: Arc<AtomicU64>,
    answer: AnswerFn,
) {
    let Some(range) = read_range(&mut stream).await else {
        return;
    };
    let total = body.len();
    // 不带 Range 的请求像真服务器那样整份往外送，客户端不读了才停：送出的都记进 `extra`。
    let Some((start, end)) = range else {
        let head =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
        if stream.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        for piece in body.chunks(64 * KIB as usize) {
            if stream.write_all(piece).await.is_err() {
                return;
            }
            extra.fetch_add(piece.len() as u64, Ordering::SeqCst);
        }
        let _ = stream.shutdown().await;
        return;
    };
    // 分片前解终点的 `bytes=0-0`：如实回一个字节，不算分片请求。
    if (start, end) == (0, 0) {
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/{total}\r\nConnection: close\r\n\r\n"
        );
        if stream.write_all(head.as_bytes()).await.is_ok()
            && stream.write_all(&body[..1]).await.is_ok()
        {
            extra.fetch_add(1, Ordering::SeqCst);
        }
        let _ = stream.shutdown().await;
        return;
    }
    let answer = {
        let mut seen = log.lock().unwrap();
        let answer = answer(start, &seen);
        seen.push((start, end));
        answer
    };
    let from = match answer {
        Answer::Realign => start / MIB * MIB,
        Answer::Full | Answer::CutAfter(_) => start,
    };
    let slice = &body[from as usize..=end as usize];
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{end}/{total}\r\nConnection: close\r\n\r\n",
        slice.len()
    );
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let slice = match answer {
        Answer::CutAfter(n) => &slice[..n as usize],
        Answer::Full | Answer::Realign => slice,
    };
    if stream.write_all(slice).await.is_ok() {
        sent.fetch_add(slice.len() as u64, Ordering::SeqCst);
    }
    let _ = stream.shutdown().await;
}

/// 1 MiB 一片、一次只下一片：请求的先后顺序确定。
fn downloader() -> Downloader {
    let config = DownloadConfig {
        chunk: ChunkConfig {
            enabled: true,
            min_split_size: 1,
            chunk_size: MIB,
            max_chunks: 16,
            chunk_concurrency: 1,
            split_below_requests: petalfall_download::chunk::SPLIT_BELOW_REQUESTS,
            excluded_hosts: Vec::new(),
        },
        retry: RetryPolicy {
            max_attempts: 3,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(4),
            multiplier: 2.0,
            jitter: false,
        },
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig::default(),
    };
    Downloader::new(
        petalfall_base::http::build_client().expect("构建客户端"),
        config,
    )
}

/// 确定性但不规则的负载：拼错位置会改变 sha1。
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

fn part(dest: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.petalfall-part{index}", dest.display()))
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

/// 首片下到 600 KiB 时连接断开：重试时首片从落了盘的断点接着要，服务器送出的字节只比文件多出没落盘的那一截。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chunk_cut_midway_resumes_from_what_reached_the_disk() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let server = Server::start(body.clone(), |start, seen| {
        if start == 0 && seen.is_empty() {
            Answer::CutAfter(600 * KIB)
        } else {
            Answer::Full
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    let task = DownloadTask::new(server.url(), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader()
        .download(&task)
        .await
        .expect("断开后应续传下完");

    assert_eq!(std::fs::read(&dest).unwrap(), *body);
    let starts = server.starts();
    assert_eq!(
        starts.len(),
        3,
        "断开的首片、第二片、续传的首片：{starts:?}"
    );
    assert_eq!(starts[0], 0);
    assert_eq!(starts[1], MIB, "首片断开不拦着派第二片：{starts:?}");
    let resumed = starts[2];
    assert!(
        resumed > 0 && resumed <= 600 * KIB,
        "首片应从落了盘的断点接着要：{starts:?}"
    );
    assert_eq!(
        server.sent(),
        total + (600 * KIB - resumed),
        "多送的只有断开时没落盘的那一截"
    );
    assert!(server.sent() <= total + 256 * KIB, "送出 {}", server.sent());
    only_dest_left(dir.path(), &dest);
}

/// 分片里留着的断点内容是坏的：接着续出来的文件校验不过，全部分片清掉，下一次尝试每片都从头要，最终下对。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupt_resume_point_fails_verification_and_starts_over() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let server = Server::start(body.clone(), |_, _| Answer::Full).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    std::fs::write(part(&dest, 0), vec![0xA5u8; 300 * KIB as usize]).unwrap();
    let task = DownloadTask::new(server.url(), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader()
        .download(&task)
        .await
        .expect("校验不过后应从头下对");

    assert_eq!(std::fs::read(&dest).unwrap(), *body);
    assert_eq!(
        server.starts(),
        vec![300 * KIB, MIB, 0, MIB],
        "第一次从坏断点接着续，校验不过后每片都从头要"
    );
    only_dest_left(dir.path(), &dest);
}

/// 没有任何校验值的任务不从断点接：接错了认不出来，留着的半片照样从头下。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_task_without_hashes_never_resumes_a_chunk() {
    let total = 2 * MIB;
    let body = payload(total);
    let server = Server::start(body.clone(), |_, _| Answer::Full).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    std::fs::write(part(&dest, 0), vec![0xA5u8; 300 * KIB as usize]).unwrap();
    let task = DownloadTask::new(server.url(), &dest).with_size(total);

    downloader().download(&task).await.expect("应下完");

    assert_eq!(std::fs::read(&dest).unwrap(), *body);
    assert_eq!(server.starts(), vec![0, MIB]);
    only_dest_left(dir.path(), &dest);
}

/// 续传回的 206 起点不是断点：送来的字节接不上，这一片清空从头要。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_answered_from_another_offset_restarts_the_chunk() {
    let total = 2 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let server = Server::start(body.clone(), |start, _| {
        if start % MIB == 0 {
            Answer::Full
        } else {
            Answer::Realign
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    std::fs::write(part(&dest, 0), &body[..300 * KIB as usize]).unwrap();
    let task = DownloadTask::new(server.url(), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader().download(&task).await.expect("应下完");

    assert_eq!(std::fs::read(&dest).unwrap(), *body);
    assert_eq!(
        server.starts(),
        vec![300 * KIB, 0, MIB],
        "起点不符的那次之后首片从头要，只要一次"
    );
    only_dest_left(dir.path(), &dest);
}

/// 8 MiB 分片下载，第三片下到 32 KiB 时断开：解终点只要一个字节，重试时完整的分片（首片也一样）不再重下，
/// 服务器总共写出的正文不超过文件大小加 64 KiB。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chunked_download_sends_little_more_than_the_file() {
    let total = 8 * MIB;
    let body = payload(total);
    let sha1 = sha1_of(&body).await;
    let server = Server::start(body.clone(), |start, seen| {
        if start == 2 * MIB && !seen.iter().any(|(s, _)| *s == 2 * MIB) {
            Answer::CutAfter(32 * KIB)
        } else {
            Answer::Full
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.jar");
    let task = DownloadTask::new(server.url(), &dest)
        .with_size(total)
        .with_sha1(&sha1);

    downloader()
        .download(&task)
        .await
        .expect("断开后应续传下完");

    assert_eq!(std::fs::read(&dest).unwrap(), *body);
    let starts = server.starts();
    assert_eq!(
        starts.iter().filter(|start| **start == 0).count(),
        1,
        "首片完整后重试不再重下：{starts:?}"
    );
    assert_eq!(
        starts
            .iter()
            .filter(|start| **start != 2 * MIB && **start % MIB == 0)
            .count(),
        7,
        "断开的第三片之外，每片只要一次：{starts:?}"
    );
    assert!(
        server.sent_all() <= total + 64 * KIB,
        "送出 {}，文件 {total}",
        server.sent_all()
    );
    only_dest_left(dir.path(), &dest);
}
