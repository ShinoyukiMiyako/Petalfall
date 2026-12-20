//! 合计在途请求没有富余时大文件不多开分片：几个大文件同时下时服务器同时见到的请求数压在上限附近，只有一个大文件
//! 时照样开到多路。
//!
//! 服务器用标准库手写：每个请求读完请求头即记为在途，停一会儿让同时在途的请求叠得起来，回响应之前先减掉。客户端
//! 的名额要等响应读完才让出，所以服务器数到的在途请求不会多于客户端占着的名额。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    ChunkConfig, DownloadConfig, DownloadPool, DownloadTask, Downloader, MirrorSource, SourcePlan,
    WatchdogConfig,
};

const KIB: usize = 1024;
/// 每个文件的大小：按 16 KiB 一片切成 8 片。
const SIZE: usize = 128 * KIB;
/// 每个请求回响应之前停的时长。
const HOLD: Duration = Duration::from_millis(40);

/// 同时在途的请求数与见过的最大值。
#[derive(Default)]
struct Load {
    now: AtomicUsize,
    peak: AtomicUsize,
}

/// 第 `seed` 个文件的内容。
fn body(seed: u8) -> Vec<u8> {
    (0..SIZE)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// 读完一个请求头，返回路径与 Range 区间；连接关了返回 `None`。
fn read_request(stream: &mut TcpStream) -> Option<(String, Option<(usize, usize)>)> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
    let path = text.split_whitespace().nth(1)?.to_owned();
    let range = text
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .and_then(|spec| {
            let (start, end) = spec.trim().split_once('-')?;
            Some((start.parse().ok()?, end.parse().ok()?))
        });
    Some((path, range))
}

fn handle(mut stream: TcpStream, load: Arc<Load>) {
    while let Some((path, range)) = read_request(&mut stream) {
        let seed: u8 = path.trim_start_matches("/f").parse().expect("路径形如 /f0");
        let data = body(seed);
        let now = load.now.fetch_add(1, Ordering::SeqCst) + 1;
        load.peak.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(HOLD);
        load.now.fetch_sub(1, Ordering::SeqCst);
        let (status, slice, extra) = match range {
            Some((start, end)) => (
                "206 Partial Content",
                &data[start..=end],
                format!("Content-Range: bytes {start}-{end}/{SIZE}\r\n"),
            ),
            None => ("200 OK", &data[..], String::new()),
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n{extra}\r\n",
            slice.len()
        );
        if stream.write_all(head.as_bytes()).is_err() || stream.write_all(slice).is_err() {
            return;
        }
    }
}

fn serve(load: Arc<Load>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
    let addr = listener.local_addr().expect("本地地址");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let load = load.clone();
            std::thread::spawn(move || handle(stream, load));
        }
    });
    addr
}

fn config(split_below_requests: usize) -> DownloadConfig {
    DownloadConfig {
        chunk: ChunkConfig {
            enabled: true,
            min_split_size: 1,
            chunk_size: 16 * KIB as u64,
            max_chunks: 8,
            chunk_concurrency: 4,
            split_below_requests,
            excluded_hosts: Vec::new(),
        },
        retry: RetryPolicy::default(),
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig::default(),
    }
}

/// 下 `files` 个文件，返回服务器见到的最多同时在途请求数；每个文件都要下完且 sha1 对得上。
async fn peak_while_downloading(files: u8, split_below_requests: usize) -> usize {
    let load = Arc::new(Load::default());
    let addr = serve(load.clone());
    let dir = tempfile::tempdir().unwrap();
    let expected = tempfile::tempdir().unwrap();
    let mut tasks = Vec::new();
    let mut sums = Vec::new();
    for seed in 0..files {
        let reference = expected.path().join(format!("f{seed}"));
        std::fs::write(&reference, body(seed)).unwrap();
        let sha1 = petalfall_base::fs::sha1_hex(&reference).await.unwrap();
        let dest = dir.path().join(format!("f{seed}.bin"));
        tasks.push(
            DownloadTask::new(format!("http://{addr}/f{seed}"), &dest)
                .with_size(SIZE as u64)
                .with_sha1(sha1.clone()),
        );
        sums.push((dest, sha1));
    }
    let client = petalfall_base::http::build_client().expect("构建客户端");
    let pool = DownloadPool::new(
        Downloader::new(client, config(split_below_requests)),
        usize::from(files),
    );
    pool.download_all(tasks, None).await.expect("全部下完");
    for (dest, sha1) in sums {
        let actual = petalfall_base::fs::sha1_hex(&dest).await.unwrap();
        assert_eq!(actual, sha1, "{} 的内容不对", dest.display());
    }
    load.peak.load(Ordering::SeqCst)
}

/// 上限 2、三个大文件同时下：多开的只在合计低于 2 时给，至多一路。别的文件正处在两个请求之间（上一片刚下完、
/// 下一片还没占上名额）时闸上看不到它，那一刻给出的富余之后会与它们的下一片叠在一起，所以上界是上限加文件数减一，
/// 不是上限加一。不设上限时三个文件各开四路。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crowded_files_download_one_chunk_at_a_time() {
    let peak = peak_while_downloading(3, 2).await;
    assert!(peak <= 4, "同时在途 {peak} 个请求");
    let unbounded = peak_while_downloading(3, 64).await;
    assert!(
        unbounded > 4,
        "有富余时应多开分片，同时在途 {unbounded} 个请求"
    );
}

/// 只有一个大文件时合计远没到上限，照样开到多路。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lone_file_still_splits() {
    let peak = peak_while_downloading(1, 64).await;
    assert!(peak > 1, "只有一个文件时应多开分片，同时在途 {peak} 个请求");
}
