//! 受守卫下载路径（`host_policy` / `Route::Guarded`）、流式 `sha256` 校验、
//! `size_limit` 硬截断与 `PolicyConflict` 互斥校验的集成测试。
//!
//! 全部走本地 wiremock 或原生 `TcpListener` 回环端口，不碰外网。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use petalfall_base::http::HttpConfig;
use petalfall_base::proxy::{ManualProxy, ProxyProtocol, ProxySetting};
use petalfall_base::retry::RetryPolicy;
use petalfall_download::{
    ChunkConfig, ChunkPlan, DownloadConfig, DownloadCredential, DownloadPool, DownloadProgress,
    DownloadTask, Downloader, Error, HostPolicy, HostRefusal, MirrorSource, SourceHealth,
    SourcePlan, WatchdogConfig,
};
use tokio::sync::watch;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn client() -> reqwest::Client {
    petalfall_base::http::build_client_with(&direct_http()).expect("构建共享客户端")
}

fn manual_client() -> reqwest::Client {
    petalfall_base::http::build_manual_redirect_client_with(&direct_http())
        .expect("构建不跳转客户端")
}

fn direct_http() -> HttpConfig {
    HttpConfig {
        proxy: ProxySetting::Direct,
        ..HttpConfig::default()
    }
}

fn fast_retry(max_attempts: u32) -> RetryPolicy {
    RetryPolicy {
        max_attempts,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(4),
        multiplier: 2.0,
        jitter: false,
    }
}

fn whole_only() -> ChunkConfig {
    ChunkConfig {
        enabled: false,
        ..ChunkConfig::default()
    }
}

fn small_chunks() -> ChunkConfig {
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

fn config(chunk: ChunkConfig, max_attempts: u32) -> DownloadConfig {
    DownloadConfig {
        chunk,
        retry: fast_retry(max_attempts),
        sources: SourcePlan::new(vec![MirrorSource::Official]),
        watchdog: WatchdogConfig::default(),
    }
}

fn downloader(chunk: ChunkConfig, max_attempts: u32) -> Downloader {
    Downloader::new(client(), config(chunk, max_attempts))
        .with_manual_redirect_client(manual_client())
        .with_guarded_http_config(direct_http())
}

fn temp_of(dest: &Path) -> PathBuf {
    PathBuf::from(format!("{}.petalfall-tmp", dest.display()))
}

fn part_of(dest: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.petalfall-part{index}", dest.display()))
}

fn payload(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

async fn sha256_of(bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hash.bin");
    tokio::fs::write(&file, bytes).await.unwrap();
    petalfall_base::fs::sha256_hex(&file).await.unwrap()
}

async fn sha1_of(bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hash.bin");
    tokio::fs::write(&file, bytes).await.unwrap();
    petalfall_base::fs::sha1_hex(&file).await.unwrap()
}

/// 给解终点的 `bytes=0-0` 挂 206 与首字节：引擎见 206 才按分片下，否则整个文件一次取，分片的路径就验不到。
async fn mount_probe(server: &MockServer, route: &str, content: &[u8]) {
    Mock::given(method("GET"))
        .and(path(route))
        .and(header("range", "bytes=0-0"))
        .respond_with(
            ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes 0-0/{}", content.len()).as_str(),
                )
                .set_body_bytes(content[..1].to_vec()),
        )
        .mount(server)
        .await;
}

async fn mount_ranges(server: &MockServer, route: &str, content: &[u8], plan: &ChunkPlan) {
    let total = content.len();
    for chunk in &plan.chunks {
        let slice = content[chunk.start as usize..=chunk.end as usize].to_vec();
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
                    .set_body_bytes(slice),
            )
            .mount(server)
            .await;
    }
}

/// 手写一次 HTTP/1.1 应答后关闭连接，不带 Content-Length 以测试未知长度流的硬截断。
fn raw_stream_reply(headers: &str, body: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/stream.bin", listener.local_addr().unwrap());
    let reply = [
        format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n").into_bytes(),
        body,
    ]
    .concat();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if stream.read_exact(&mut byte).is_err() {
                    return;
                }
                head.push(byte[0]);
            }
            let _ = stream.write_all(&reply);
        }
    });
    url
}

/// 正向：带 `host_policy`（放行局域网与 http）+ `sha256` 单流与分片均通过，且二次运行直接跳过。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_download_verifies_sha256_on_single_and_chunked_and_skips_when_complete() {
    let server = MockServer::start().await;
    let small_body = b"signed-manifest-payload".to_vec();
    let small_sha256 = sha256_of(&small_body).await;
    let small_sha1 = sha1_of(&small_body).await;

    Mock::given(method("GET"))
        .and(path("/small.bin"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(small_body.clone()))
        .expect(1)
        .mount(&server)
        .await;

    let big_body = payload(1000);
    let big_sha256 = sha256_of(&big_body).await;
    let plan = ChunkPlan::compute(1000, 300, 8);
    mount_probe(&server, "/big.jar", &big_body).await;
    mount_ranges(&server, "/big.jar", &big_body, &plan).await;

    let policy = Arc::new(HostPolicy::new(["127.0.0.1".into()], true, true));
    let engine = downloader(small_chunks(), 2);
    let dir = tempfile::tempdir().unwrap();

    // 单流 + sha1 与 sha256 双校验。
    let small_dest = dir.path().join("small.bin");
    let small_task = DownloadTask::new(format!("{}/small.bin", server.uri()), &small_dest)
        .with_sha1(&small_sha1)
        .with_sha256(&small_sha256)
        .with_host_policy(Arc::clone(&policy));
    engine.download(&small_task).await.unwrap();
    assert_eq!(tokio::fs::read(&small_dest).await.unwrap(), small_body);

    // 再次执行：已存在且 sha1 + sha256 均匹配，直接跳过不发请求（expect(1) 守住）。
    engine.download(&small_task).await.unwrap();

    // 分片 + sha256 校验。
    let big_dest = dir.path().join("big.jar");
    let big_task = DownloadTask::new(format!("{}/big.jar", server.uri()), &big_dest)
        .with_size(1000)
        .with_sha256(&big_sha256)
        .with_host_policy(Arc::clone(&policy));
    engine.download(&big_task).await.unwrap();
    assert_eq!(tokio::fs::read(&big_dest).await.unwrap(), big_body);
    for chunk in &plan.chunks {
        assert!(!part_of(&big_dest, chunk.index).exists());
    }

    server.verify().await;
}

/// 受守卫的请求同时在途时也各用组内的一个客户端，放行局域网与拒绝局域网的是两组；主机白名单照旧逐个请求核对。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_guarded_requests_each_take_their_own_client() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            // 拖一下，三个请求才会同时在途。
            ResponseTemplate::new(200)
                .set_body_string("tiny")
                .set_delay(std::time::Duration::from_millis(300)),
        )
        .mount(&server)
        .await;
    let lanes = |name: &str, count: usize, allow_lan: bool| -> Vec<reqwest::Client> {
        (0..count)
            .map(|i| {
                petalfall_base::http::build_guarded_client_with(
                    &HttpConfig {
                        user_agent: format!("{name}-{i}"),
                        ..direct_http()
                    },
                    allow_lan,
                )
                .expect("构建受守卫客户端")
            })
            .collect()
    };
    let engine = Downloader::new(client(), config(whole_only(), 1)).with_guarded(
        Arc::new(direct_http()),
        lanes("public", 2, false),
        lanes("lan", 3, true),
    );
    let dir = tempfile::tempdir().unwrap();
    let batch = |policy: &Arc<HostPolicy>| -> Vec<DownloadTask> {
        (0..3)
            .map(|i| {
                DownloadTask::new(
                    format!("{}/f{i}", server.uri()),
                    dir.path().join(format!("f{i}")),
                )
                .with_size(4)
                .with_host_policy(Arc::clone(policy))
            })
            .collect()
    };

    let allowed = Arc::new(HostPolicy::new(["127.0.0.1".into()], true, true));
    let report = DownloadPool::new(engine.clone(), 3)
        .download_all(batch(&allowed), None)
        .await
        .unwrap();
    assert!(report.is_success(), "{:?}", report.failures);

    let requests = server.received_requests().await.unwrap();
    let mut agents: Vec<&str> = requests
        .iter()
        .map(|r| r.headers.get("user-agent").unwrap().to_str().unwrap())
        .collect();
    agents.sort_unstable();
    assert_eq!(agents, ["lan-0", "lan-1", "lan-2"]);

    // 主机不在白名单里，或是局域网地址而策略不放行：不论用哪个客户端都在发出前拒绝。
    for refused in [
        HostPolicy::new(["elsewhere.example".into()], true, true),
        HostPolicy::new(["127.0.0.1".into()], false, true),
    ] {
        for i in 0..3 {
            let _ = tokio::fs::remove_file(dir.path().join(format!("f{i}"))).await;
        }
        let report = DownloadPool::new(engine.clone(), 3)
            .download_all(batch(&Arc::new(refused)), None)
            .await
            .unwrap();
        assert_eq!(report.failures.len(), 3);
        for failure in &report.failures {
            assert!(
                matches!(failure.error, Error::HostRefused { .. }),
                "{:?}",
                failure.error
            );
        }
    }
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        3,
        "被拒绝的一个请求都没有发出"
    );
}

/// sha256 不符触发重下，耗尽重试后报 SHA-256 校验失败，不留目标与临时文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sha256_mismatch_retries_then_fails_cleanly() {
    let server = MockServer::start().await;
    let body = b"tampered-content".to_vec();
    let real_sha1 = sha1_of(&body).await;
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    Mock::given(method("GET"))
        .and(path("/bad.jar"))
        .respond_with(move |_req: &Request| {
            counter.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_bytes(body.clone())
        })
        .mount(&server)
        .await;

    let policy = Arc::new(HostPolicy::new(["127.0.0.1".into()], true, true));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("bad.jar");
    // sha1 故意给对、sha256 给错，验证两者都给时两个都会被比对。
    let task = DownloadTask::new(format!("{}/bad.jar", server.uri()), &dest)
        .with_sha1(real_sha1)
        .with_sha256("0".repeat(64))
        .with_host_policy(policy);

    let err = downloader(whole_only(), 3)
        .download(&task)
        .await
        .expect_err("sha256 不符必须失败");
    let Error::AllSourcesExhausted { last, .. } = err else {
        panic!("应以多源耗尽结束：{err:?}");
    };
    match *last {
        Error::Base(petalfall_base::Error::HashMismatch { algorithm, .. }) => {
            assert_eq!(algorithm, "SHA-256");
        }
        other => panic!("期望 SHA-256 HashMismatch，实际：{other:?}"),
    }
    assert_eq!(hits.load(Ordering::SeqCst), 3, "哈希不符应按重试策略重下");
    assert!(!dest.exists(), "失败后不应留下目标文件");
    assert!(!temp_of(&dest).exists(), "失败后不应留下临时文件");
}

/// `size_limit` 硬截断：恰好等于上限通过；声明超限与无 Content-Length 流式超限均报 `TooLarge`、不重试、不留临时文件。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn size_limit_accepts_exact_and_rejects_overlong_with_too_large() {
    let server = MockServer::start().await;
    let limit = 64u64;
    let exact_body = payload(limit as usize);
    let over_body = payload(limit as usize + 1);
    let over_hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&over_hits);

    Mock::given(method("GET"))
        .and(path("/exact.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(exact_body.clone()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/over.json"))
        .respond_with(move |_req: &Request| {
            counter.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_bytes(over_body.clone())
        })
        .mount(&server)
        .await;

    let policy = Arc::new(HostPolicy::new(["127.0.0.1".into()], true, true));
    let engine = downloader(whole_only(), 3);
    let dir = tempfile::tempdir().unwrap();

    // 恰好等于上限：通过。
    let exact_dest = dir.path().join("exact.json");
    engine
        .download(
            &DownloadTask::new(format!("{}/exact.json", server.uri()), &exact_dest)
                .with_size_limit(limit)
                .with_host_policy(Arc::clone(&policy)),
        )
        .await
        .unwrap();
    assert_eq!(tokio::fs::read(&exact_dest).await.unwrap(), exact_body);

    // 带 Content-Length 超限：立即报 TooLarge，不重试。
    let over_dest = dir.path().join("over.json");
    let over_url = format!("{}/over.json", server.uri());
    let err = engine
        .download(
            &DownloadTask::new(&over_url, &over_dest)
                .with_size_limit(limit)
                .with_host_policy(Arc::clone(&policy)),
        )
        .await
        .unwrap_err();
    match err {
        Error::TooLarge {
            url,
            limit: reported,
        } => {
            assert_eq!(url, over_url);
            assert_eq!(reported, limit);
        }
        other => panic!("期望 Error::TooLarge，实际：{other:?}"),
    }
    assert_eq!(
        over_hits.load(Ordering::SeqCst),
        1,
        "TooLarge 不可重试，只请求一次"
    );
    assert!(!over_dest.exists());
    assert!(!temp_of(&over_dest).exists());

    // 无 Content-Length 的未知长度流：写超后中途截断报 TooLarge，进度不超过上限。
    let stream_limit = 16 * 1024u64;
    let stream_url = raw_stream_reply("", payload(256 * 1024));
    let stream_dest = dir.path().join("stream.json");
    let pool = DownloadPool::new(engine, 1).with_sample_interval(Duration::from_millis(10));
    let (tx, rx) = watch::channel(DownloadProgress::default());
    let report = pool
        .download_all(
            vec![
                DownloadTask::new(&stream_url, &stream_dest)
                    .with_size_limit(stream_limit)
                    .with_host_policy(policy),
            ],
            Some(tx),
        )
        .await
        .unwrap();
    assert_eq!(report.succeeded, 0);
    assert_eq!(report.failures.len(), 1);
    match &report.failures[0].error {
        Error::TooLarge {
            url,
            limit: reported,
        } => {
            assert_eq!(url, &stream_url);
            assert_eq!(*reported, stream_limit);
        }
        other => panic!("期望 Error::TooLarge，实际：{other:?}"),
    }
    assert!(!stream_dest.exists());
    assert!(!temp_of(&stream_dest).exists());
    let snap = *rx.borrow();
    assert!(
        snap.transferred <= stream_limit,
        "超出的那一段不计进度，传输量 {} 不该超过上限 {stream_limit}",
        snap.transferred
    );
    assert_eq!(snap.bytes, 0);
}

/// 不放行局域网时，`127.0.0.1` IP 字面量与解析到回环地址的 `localhost` 域名均被拒，不发请求且不记源故障。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disallowing_lan_refuses_loopback_ip_and_localhost_domain_under_direct_and_proxy() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("secret"))
        .mount(&server)
        .await;
    let port = server.address().port();
    let dir = tempfile::tempdir().unwrap();

    // 1. IP 字面量 127.0.0.1 被 HostPolicy::admits 拦截。
    let ip_policy = Arc::new(HostPolicy::new(["127.0.0.1".into()], false, true));
    let health = Arc::new(SourceHealth::with_policy(1, Duration::from_secs(60)));
    let direct_engine =
        Downloader::with_health(client(), config(whole_only(), 3), Arc::clone(&health))
            .with_guarded_http_config(direct_http());
    let ip_url = format!("http://127.0.0.1:{port}/secret");
    let err = direct_engine
        .download(
            &DownloadTask::new(&ip_url, dir.path().join("ip.bin")).with_host_policy(ip_policy),
        )
        .await
        .unwrap_err();
    match err {
        Error::HostRefused {
            url,
            reason: HostRefusal::LanAddress { host },
        } => {
            assert_eq!(url, ip_url);
            assert_eq!(host, "127.0.0.1");
        }
        other => panic!("期望 LanAddress，实际：{other:?}"),
    }
    assert!(!health.is_tripped(&ip_url), "策略拒收不应污染源健康表");

    // 2. 直连模式下，域名 localhost 通过 HostPolicy::admits，但在 GuardedDnsResolver 解析出回环地址时整次拒绝。
    let domain_policy = Arc::new(HostPolicy::new(["localhost".into()], false, true));
    let domain_url = format!("http://localhost:{port}/secret");
    let err = direct_engine
        .download(
            &DownloadTask::new(&domain_url, dir.path().join("domain-direct.bin"))
                .with_host_policy(Arc::clone(&domain_policy)),
        )
        .await
        .unwrap_err();
    match err {
        Error::HostRefused {
            url,
            reason: HostRefusal::LanAddress { host },
        } => {
            assert_eq!(url, domain_url);
            assert_eq!(host, "localhost");
        }
        other => panic!("直连 DNS 解析器应拒收 localhost：{other:?}"),
    }

    // 3. 代理模式下，发请求前经 check_host_not_lan 本地预检拒收 localhost，代理与目标均不收到请求。
    let proxy_server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("via-proxy"))
        .mount(&proxy_server)
        .await;
    let proxy_http = HttpConfig {
        proxy: ProxySetting::Manual(
            ManualProxy::new(
                ProxyProtocol::Http,
                "127.0.0.1",
                proxy_server.address().port(),
            )
            .unwrap(),
        ),
        ..HttpConfig::default()
    };
    let proxied_engine =
        Downloader::new(client(), config(whole_only(), 3)).with_guarded_http_config(proxy_http);
    let err = proxied_engine
        .download(
            &DownloadTask::new(&domain_url, dir.path().join("domain-proxy.bin"))
                .with_host_policy(domain_policy),
        )
        .await
        .unwrap_err();
    match err {
        Error::HostRefused {
            url,
            reason: HostRefusal::LanAddress { host },
        } => {
            assert_eq!(url, domain_url);
            assert_eq!(host, "localhost");
        }
        other => panic!("代理预检应拒收 localhost：{other:?}"),
    }

    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "局域网拒收后目标服务器不应收到任何请求"
    );
    assert!(
        proxy_server.received_requests().await.unwrap().is_empty(),
        "代理预检拒收后代理服务器不应收到任何请求"
    );
}

/// 逐跳重定向校验：跳到白名单外主机、非法协议或带凭据地址时一律拒收，且绝不向目标发请求；
/// 白名单内允许最多 10 跳，第 11 跳报 `TooManyRedirects`。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirect_hops_are_validated_against_host_policy_and_capped() {
    let origin = MockServer::start().await;
    let forbidden = MockServer::start().await;
    let origin_port = origin.address().port();

    let forbidden_target = format!("{}/stolen.jar", forbidden.uri());
    Mock::given(method("GET"))
        .and(path("/to-evil"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", forbidden_target.as_str()),
        )
        .mount(&origin)
        .await;
    Mock::given(method("GET"))
        .and(path("/to-ftp"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("ftp://localhost:{origin_port}/x.jar")),
        )
        .mount(&origin)
        .await;
    Mock::given(method("GET"))
        .and(path("/to-cred"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            "location",
            format!("http://user:pass@localhost:{origin_port}/x.jar"),
        ))
        .mount(&origin)
        .await;
    Mock::given(method("GET"))
        .and(path("/stolen.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_string("should-never-hit"))
        .mount(&forbidden)
        .await;

    // 跳转链：/chain{len}/{n}
    Mock::given(method("GET"))
        .and(|req: &Request| req.url.path().starts_with("/chain"))
        .respond_with(|req: &Request| {
            let segs: Vec<&str> = req.url.path().trim_start_matches('/').split('/').collect();
            let len: u32 = segs[0].trim_start_matches("chain").parse().unwrap();
            let n: u32 = segs[1].parse().unwrap();
            if n < len {
                ResponseTemplate::new(302)
                    .insert_header("location", format!("/chain{len}/{}", n + 1))
            } else {
                ResponseTemplate::new(200).set_body_string(format!("hops-{len}"))
            }
        })
        .mount(&origin)
        .await;

    // 白名单只放行 localhost，不放行 127.0.0.1（forbidden 使用 127.0.0.1）。
    let policy = Arc::new(HostPolicy::new(["localhost".into()], true, true));
    let engine = downloader(whole_only(), 2);
    let dir = tempfile::tempdir().unwrap();

    // 1. 跳到表外主机（127.0.0.1）：拒收且 forbidden 收到 0 请求。
    let err = engine
        .download(
            &DownloadTask::new(
                format!("http://localhost:{origin_port}/to-evil"),
                dir.path().join("evil.jar"),
            )
            .with_host_policy(Arc::clone(&policy)),
        )
        .await
        .unwrap_err();
    match err {
        Error::HostRefused {
            url,
            reason: HostRefusal::NotAllowed { host },
        } => {
            assert_eq!(url, forbidden_target);
            assert_eq!(host, "127.0.0.1");
        }
        other => panic!("期望表外主机 NotAllowed，实际：{other:?}"),
    }
    assert!(
        forbidden.received_requests().await.unwrap().is_empty(),
        "表外主机那一跳绝不能发出"
    );

    // 2. 跳到非法协议 ftp：拒收。
    let err = engine
        .download(
            &DownloadTask::new(
                format!("http://localhost:{origin_port}/to-ftp"),
                dir.path().join("ftp.jar"),
            )
            .with_host_policy(Arc::clone(&policy)),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::HostRefused {
                reason: HostRefusal::Scheme { .. },
                ..
            }
        ),
        "期望 Scheme 拒收，实际：{err:?}"
    );

    // 3. 跳到带用户凭据的 URL：拒收。
    let err = engine
        .download(
            &DownloadTask::new(
                format!("http://localhost:{origin_port}/to-cred"),
                dir.path().join("cred.jar"),
            )
            .with_host_policy(Arc::clone(&policy)),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::HostRefused {
                reason: HostRefusal::Credentials { .. },
                ..
            }
        ),
        "期望 Credentials 拒收，实际：{err:?}"
    );

    // 4. 白名单内恰好 10 跳通过；第 11 跳报 TooManyRedirects。
    let ten_dest = dir.path().join("ten.bin");
    engine
        .download(
            &DownloadTask::new(
                format!("http://localhost:{origin_port}/chain10/0"),
                &ten_dest,
            )
            .with_host_policy(Arc::clone(&policy)),
        )
        .await
        .unwrap();
    assert_eq!(tokio::fs::read(&ten_dest).await.unwrap(), b"hops-10");

    let eleven_url = format!("http://localhost:{origin_port}/chain11/0");
    let err = engine
        .download(
            &DownloadTask::new(&eleven_url, dir.path().join("eleven.bin")).with_host_policy(policy),
        )
        .await
        .unwrap_err();
    let Error::AllSourcesExhausted { last, .. } = err else {
        panic!("期望 AllSourcesExhausted(TooManyRedirects)，实际：{err:?}");
    };
    assert!(
        matches!(*last, Error::TooManyRedirects { ref url } if url == &eleven_url),
        "实际：{last:?}"
    );
}

/// 同时设 `credential` 与 `host_policy` 在开工前即报 `PolicyConflict`，不发请求、不碰磁盘、不记源故障。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setting_both_credential_and_host_policy_fails_with_policy_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("never"))
        .mount(&server)
        .await;

    let health = Arc::new(SourceHealth::with_policy(1, Duration::from_secs(60)));
    let engine = Downloader::with_health(client(), config(whole_only(), 3), Arc::clone(&health))
        .with_manual_redirect_client(manual_client())
        .with_guarded_http_config(direct_http());
    let dir = tempfile::tempdir().unwrap();
    let url = format!("{}/conflict.jar", server.uri());
    let task = DownloadTask::new(&url, dir.path().join("conflict.jar"))
        .with_credential(DownloadCredential::curseforge("key-123").unwrap())
        .with_host_policy(Arc::new(HostPolicy::new(["127.0.0.1".into()], true, true)));

    let err = engine.download(&task).await.unwrap_err();
    match err {
        Error::PolicyConflict { url: reported } => assert_eq!(reported, url),
        other => panic!("期望 PolicyConflict，实际：{other:?}"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(!health.is_tripped(&url));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// 不带 `host_policy` 的普通任务行为不变：跨主机 302 照常由共享客户端自动跟随。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_without_host_policy_behave_unchanged() {
    let origin = MockServer::start().await;
    let target = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/plain.bin"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/final.bin", target.uri())),
        )
        .mount(&origin)
        .await;
    Mock::given(method("GET"))
        .and(path("/final.bin"))
        .respond_with(ResponseTemplate::new(200).set_body_string("unguarded-ok"))
        .mount(&target)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("plain.bin");
    let origin_port = origin.address().port();
    downloader(whole_only(), 2)
        .download(&DownloadTask::new(
            format!("http://localhost:{origin_port}/plain.bin"),
            &dest,
        ))
        .await
        .unwrap();
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), b"unguarded-ok");
    assert_eq!(origin.received_requests().await.unwrap().len(), 1);
    assert_eq!(target.received_requests().await.unwrap().len(), 1);
}

/// 分片下载遇到 sha256 不符时清理坏分片并重下；第二次拿到正确内容后落位成功。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunked_sha256_mismatch_discards_parts_and_recovers_on_retry() {
    let server = MockServer::start().await;
    let good = payload(1000);
    let mut bad = good.clone();
    bad[500] ^= 0xff;
    let good_sha256 = sha256_of(&good).await;
    let plan = ChunkPlan::compute(1000, 300, 8);

    mount_probe(&server, "/recover.jar", &good).await;

    // 第 1 次分片请求给坏块，第 2 次起给正确块。
    for chunk in &plan.chunks {
        let bad_slice = bad[chunk.start as usize..=chunk.end as usize].to_vec();
        let good_slice = good[chunk.start as usize..=chunk.end as usize].to_vec();
        let content_range = format!("bytes {}-{}/1000", chunk.start, chunk.end);
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        Mock::given(method("GET"))
            .and(path("/recover.jar"))
            .and(header(
                "range",
                format!("bytes={}-{}", chunk.start, chunk.end).as_str(),
            ))
            .respond_with(move |_req: &Request| {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                let slice = if n == 0 {
                    bad_slice.clone()
                } else {
                    good_slice.clone()
                };
                ResponseTemplate::new(206)
                    .insert_header("content-range", content_range.as_str())
                    .set_body_bytes(slice)
            })
            .mount(&server)
            .await;
    }

    let policy = Arc::new(HostPolicy::new(["127.0.0.1".into()], true, true));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("recover.jar");
    let task = DownloadTask::new(format!("{}/recover.jar", server.uri()), &dest)
        .with_size(1000)
        .with_sha256(good_sha256)
        .with_host_policy(policy);

    downloader(small_chunks(), 2).download(&task).await.unwrap();
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), good);
    for chunk in &plan.chunks {
        assert!(!part_of(&dest, chunk.index).exists());
    }
    assert!(!temp_of(&dest).exists());
}

/// 域名配置的本地代理（`localhost`）在 `allow_lan = false` 下允许连接代理本身，
/// 同时仍对指向 `localhost` 的目标地址经 `check_host_not_lan` 拒收。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_client_exempts_domain_proxy_host_while_still_blocking_lan_targets() {
    let proxy_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string("via-localhost-proxy"))
        .mount(&proxy_server)
        .await;

    let proxy_http = HttpConfig {
        proxy: ProxySetting::Manual(
            ManualProxy::new(
                ProxyProtocol::Http,
                "localhost",
                proxy_server.address().port(),
            )
            .unwrap(),
        ),
        ..HttpConfig::default()
    };
    let engine =
        Downloader::new(client(), config(whole_only(), 2)).with_guarded_http_config(proxy_http);
    let dir = tempfile::tempdir().unwrap();

    // 1. 目标是非局域网域名，经 localhost 域名代理建连应成功（GuardedDnsResolver 豁免代理自身主机）。
    let public_policy = Arc::new(HostPolicy::new(
        ["petalfall-proxy-target.invalid".into()],
        false,
        true,
    ));
    let dest = dir.path().join("manifest.json");
    engine
        .download(
            &DownloadTask::new("http://petalfall-proxy-target.invalid/manifest.json", &dest)
                .with_host_policy(public_policy),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::fs::read(&dest).await.unwrap(),
        b"via-localhost-proxy"
    );
    assert_eq!(proxy_server.received_requests().await.unwrap().len(), 1);

    // 2. 目标本身是 localhost（与代理同名），allow_lan = false 仍必须由目标预检拒收且不再发往代理。
    let lan_policy = Arc::new(HostPolicy::new(["localhost".into()], false, true));
    let lan_url = format!("http://localhost:{}/secret", proxy_server.address().port());
    let err = engine
        .download(
            &DownloadTask::new(&lan_url, dir.path().join("lan-secret.bin"))
                .with_host_policy(lan_policy),
        )
        .await
        .unwrap_err();
    match err {
        Error::HostRefused {
            url,
            reason: HostRefusal::LanAddress { host },
        } => {
            assert_eq!(url, lan_url);
            assert_eq!(host, "localhost");
        }
        other => panic!("目标 localhost 仍应报 LanAddress，实际：{other:?}"),
    }
    assert_eq!(
        proxy_server.received_requests().await.unwrap().len(),
        1,
        "局域网目标被拒后不应再经代理发出请求"
    );
}

/// BMCLAPI 镜像优先策略下，带 `host_policy` 的受守卫任务必须跳过镜像改写，
/// 不把白名单内 `MIRROR_TABLE` 主机（如 `libraries.minecraft.net`）改写为未放行的镜像域名导致误拒。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_task_skips_mirror_rewrite_under_bmclapi_first() {
    let proxy_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/com/example/lib.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_string("original-host-ok"))
        .mount(&proxy_server)
        .await;

    let mut cfg = config(whole_only(), 2);
    cfg.sources = SourcePlan::new(vec![MirrorSource::BmclApi, MirrorSource::Official]);
    let proxy_http = HttpConfig {
        proxy: ProxySetting::Manual(
            ManualProxy::new(
                ProxyProtocol::Http,
                "localhost",
                proxy_server.address().port(),
            )
            .unwrap(),
        ),
        ..HttpConfig::default()
    };
    let engine = Downloader::new(client(), cfg).with_guarded_http_config(proxy_http);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("lib.jar");

    // 仅允许 libraries.minecraft.net，不包含 bmclapi2.bangbang93.com。
    let policy = Arc::new(HostPolicy::new(
        ["libraries.minecraft.net".into()],
        false,
        true,
    ));
    engine
        .download(
            &DownloadTask::new("http://libraries.minecraft.net/com/example/lib.jar", &dest)
                .with_host_policy(policy),
        )
        .await
        .unwrap();
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), b"original-host-ok");
    let requests = proxy_server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]
            .headers
            .get("host")
            .and_then(|v| v.to_str().ok()),
        Some("libraries.minecraft.net")
    );
}
