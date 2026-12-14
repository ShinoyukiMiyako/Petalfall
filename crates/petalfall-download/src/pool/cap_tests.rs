//! 限速较低时压低同时下载的文件数：wiremock 记下每个请求到达的时刻、隔一会儿再回应，以此数出同时在途的文件数。

use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::gate::CONNECTION_FLOOR_BYTES_PER_SEC;
use crate::{ChunkConfig, DownloadConfig, MirrorSource, SourcePlan};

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
