//! 声明了大小的任务按声明值截断响应体的集成测试。
//!
//! 覆盖：单流响应体超长时中止并报 `SizeMismatch`、不留目标与临时文件、进度不超过声明大小；
//! 分片的 Range 响应体超出区间时同样失败（首片与中间的分片各一次），超长的分片文件不留；
//! 恰好等于声明大小的照常成功；没声明大小的照常下完。全部走 wiremock 本地端口。

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    ChunkConfig, ChunkPlan, DownloadConfig, DownloadPool, DownloadProgress, DownloadTask,
    Downloader, Error, MirrorSource, SourcePlan, WatchdogConfig,
};
use tokio::sync::watch;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn client() -> reqwest::Client {
    petalfall_base::http::build_client().expect("构建客户端")
}

/// 只试一次：超长是确定性的，重试只会重复同一个结果；一次尝试的传输量才能拿来和声明大小比。
fn single_attempt() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 1,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(1),
        multiplier: 1.0,
        jitter: false,
    }
}

fn config(chunk: ChunkConfig) -> DownloadConfig {
    DownloadConfig {
        chunk,
        retry: single_attempt(),
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig::default(),
    }
}

fn no_chunk() -> ChunkConfig {
    ChunkConfig {
        enabled: false,
        ..ChunkConfig::default()
    }
}

fn small_chunk_config() -> ChunkConfig {
    ChunkConfig {
        enabled: true,
        min_split_size: 100,
        chunk_size: 300,
        max_chunks: 8,
        chunk_concurrency: 4,
        split_below_requests: petalfall_download::chunk::SPLIT_BELOW_REQUESTS,
        excluded_hosts: Vec::new(),
    }
}

fn payload(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

fn without_range(request: &Request) -> bool {
    !request.headers.contains_key("range")
}

fn temp_of(dest: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.petalfall-tmp", dest.display()))
}

fn part_of(dest: &Path, index: usize) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.petalfall-part{index}", dest.display()))
}

/// 挂一个不带 Range 的整文件应答，返回命中计数。
async fn mount_whole(server: &MockServer, route: &str, body: Vec<u8>) -> Arc<AtomicUsize> {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    Mock::given(method("GET"))
        .and(path(route))
        .and(without_range)
        .respond_with(move |_req: &Request| {
            counter.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_bytes(body.clone())
        })
        .mount(server)
        .await;
    hits
}

/// 给每个分片挂 206 应答；`overlong` 指定的那一片在区间之后多带 `extra` 个字节。分片前解终点的
/// `bytes=0-0` 也回 206：引擎见 206 才按分片下，否则整个文件一次取，分片的路径就验不到。
async fn mount_ranges(
    server: &MockServer,
    route: &str,
    content: &[u8],
    plan: &ChunkPlan,
    overlong: Option<(usize, usize)>,
) {
    let total = content.len();
    Mock::given(method("GET"))
        .and(path(route))
        .and(header("range", "bytes=0-0"))
        .respond_with(
            ResponseTemplate::new(206)
                .insert_header("content-range", format!("bytes 0-0/{total}").as_str())
                .set_body_bytes(content[..1].to_vec()),
        )
        .mount(server)
        .await;
    for chunk in &plan.chunks {
        let mut body = content[chunk.start as usize..=chunk.end as usize].to_vec();
        if let Some((index, extra)) = overlong
            && index == chunk.index
        {
            body.extend(std::iter::repeat_n(0xAB, extra));
        }
        let content_range = format!("bytes {}-{}/{}", chunk.start, chunk.end, total);
        Mock::given(method("GET"))
            .and(path(route))
            .and(header(
                "range",
                format!("bytes={}-{}", chunk.start, chunk.end).as_str(),
            ))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-range", content_range.as_str())
                    .set_body_bytes(body),
            )
            .mount(server)
            .await;
    }
}

/// 单流：响应体比声明的大小长，读到超出的那一段即中止。目标与临时文件都不留，传输量不超过声明大小。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlong_single_stream_is_cut_at_the_declared_size() {
    let server = MockServer::start().await;
    let declared = 64 * 1024u64;
    // 远长于声明值：截断失效时传输量会是它，而不是声明值以内。
    let served = 1024 * 1024usize;
    let hits = mount_whole(&server, "/file", payload(served)).await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let task = DownloadTask::new(format!("{}/file", server.uri()), &dest).with_size(declared);
    let downloader = Downloader::new(client(), config(no_chunk()));
    let pool = DownloadPool::new(downloader, 1).with_sample_interval(Duration::from_millis(10));
    let (tx, rx) = watch::channel(DownloadProgress::default());

    let report = pool.download_all(vec![task], Some(tx)).await.unwrap();

    assert_eq!(report.succeeded, 0);
    assert_eq!(report.failures.len(), 1);
    let Error::AllSourcesExhausted { last, .. } = &report.failures[0].error else {
        panic!("应以多源耗尽结束: {:?}", report.failures[0].error);
    };
    let Error::SizeMismatch {
        expected, actual, ..
    } = **last
    else {
        panic!("超长的响应体应报大小不符: {last:?}");
    };
    assert_eq!(expected, declared, "期望值是声明的大小");
    assert!(
        actual > declared,
        "实际值是读到超出那一段为止的累计: {actual}"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1, "只试一次");

    assert!(!dest.exists(), "目标文件不应存在");
    assert!(!temp_of(&dest).exists(), "临时文件不应留下");

    let snap = *rx.borrow();
    assert!(
        snap.transferred <= declared,
        "超出的那一段不计进度，传输量 {} 不该超过声明的 {declared}",
        snap.transferred
    );
    assert_eq!(snap.bytes, 0, "失败的文件不计有效字节");
}

/// 分片：Range 响应体比请求的区间长时这一片失败，报大小不符而不是写完了再比。首片（起点与解终点的
/// `bytes=0-0` 相同）与中间的分片各验一次。整文件回退同样超长，最终两个阶段都是大小不符。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlong_range_response_fails_the_chunk() {
    for overlong in [0usize, 2] {
        let server = MockServer::start().await;
        let total = 1000u64;
        let content = payload(total as usize);
        let plan = ChunkPlan::compute(total, 300, 8);
        assert_eq!(plan.chunks.len(), 4, "预期切成 4 块");
        // 整文件回退打这一条：服务器整体多送 500 字节。
        let mut whole = content.clone();
        whole.extend(std::iter::repeat_n(0xCD, 500));
        mount_whole(&server, "/file", whole).await;
        mount_ranges(&server, "/file", &content, &plan, Some((overlong, 200))).await;

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.bin");
        let task = DownloadTask::new(format!("{}/file", server.uri()), &dest).with_size(total);
        let downloader = Downloader::new(client(), config(small_chunk_config()));

        let err = downloader
            .download(&task)
            .await
            .expect_err("超长的分片应让下载失败");

        let Error::AllSourcesExhausted { last, .. } = &err else {
            panic!("应以多源耗尽结束: {err:?}");
        };
        let Error::ChunkedFallbackFailed {
            chunked, fallback, ..
        } = &**last
        else {
            panic!("分片与整文件回退都应失败: {last:?}");
        };
        let chunk_len = plan.chunks[overlong].byte_len();
        match **chunked {
            Error::SizeMismatch {
                expected, actual, ..
            } => {
                assert_eq!(expected, chunk_len, "分片 {overlong} 的期望值是区间长度");
                assert!(
                    actual > chunk_len,
                    "分片 {overlong} 读到了超出的部分: {actual}"
                );
            }
            ref other => panic!("分片 {overlong} 应报大小不符: {other:?}"),
        }
        match **fallback {
            Error::SizeMismatch {
                expected, actual, ..
            } => {
                assert_eq!(expected, total, "整文件回退的期望值是声明的大小");
                assert!(actual > total, "{actual}");
            }
            ref other => panic!("整文件回退应报大小不符: {other:?}"),
        }

        assert!(!dest.exists(), "目标文件不应存在");
        assert!(!temp_of(&dest).exists(), "临时文件不应留下");
        assert!(
            !part_of(&dest, overlong).exists(),
            "超长的分片 {overlong} 不应留下，否则续传可能把它当成完整的分片"
        );
    }
}

/// 响应体恰好等于声明的大小：单流与分片都照常成功，进度恰为文件大小。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_size_bodies_download_normally() {
    let server = MockServer::start().await;

    let size = 64 * 1024u64;
    let single = payload(size as usize);
    mount_whole(&server, "/single", single.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let single_dest = dir.path().join("single.bin");
    let task = DownloadTask::new(format!("{}/single", server.uri()), &single_dest).with_size(size);
    let pool = DownloadPool::new(Downloader::new(client(), config(no_chunk())), 1);
    let (tx, rx) = watch::channel(DownloadProgress::default());
    let report = pool.download_all(vec![task], Some(tx)).await.unwrap();
    assert!(report.is_success(), "{:?}", report.failures);
    assert_eq!(tokio::fs::read(&single_dest).await.unwrap(), single);
    let snap = *rx.borrow();
    assert_eq!((snap.bytes, snap.transferred), (size, size));

    let total = 1000u64;
    let content = payload(total as usize);
    let plan = ChunkPlan::compute(total, 300, 8);
    mount_whole(&server, "/chunked", content.clone()).await;
    mount_ranges(&server, "/chunked", &content, &plan, None).await;
    let chunked_dest = dir.path().join("chunked.bin");
    let task =
        DownloadTask::new(format!("{}/chunked", server.uri()), &chunked_dest).with_size(total);
    Downloader::new(client(), config(small_chunk_config()))
        .download(&task)
        .await
        .expect("每片恰好等于区间长度时应成功");
    assert_eq!(tokio::fs::read(&chunked_dest).await.unwrap(), content);
    for chunk in &plan.chunks {
        assert!(!part_of(&chunked_dest, chunk.index).exists());
    }
}

/// 没声明大小的任务不截断，多长都照常下完。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undeclared_size_is_not_capped() {
    let server = MockServer::start().await;
    let body = payload(512 * 1024);
    mount_whole(&server, "/file", body.clone()).await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let task = DownloadTask::new(format!("{}/file", server.uri()), &dest);
    Downloader::new(client(), config(no_chunk()))
        .download(&task)
        .await
        .expect("没声明大小的任务应照常下完");

    assert_eq!(tokio::fs::read(&dest).await.unwrap(), body);
}
