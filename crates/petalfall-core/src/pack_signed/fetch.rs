//! 经下载引擎拉取自托管签名整合包的清单与签名文件。
//!
//! 两者均走 [`DownloadTask`] 附带 [`HostPolicy`] 与大小上限（清单 `MAX_MANIFEST_BYTES`，签名 `MAX_SIGNATURE_TEXT`），
//! 先落盘到临时目录（实例侧为 `.petalfall/pack-sync-signed/incoming/`，订阅预览期为数据目录临时区），
//! 读进内存后立即删除临时文件。请求不带 `If-None-Match`；网络不通、超时与非 2xx 一律归为
//! [`SignedSyncError::Unreachable`]，主机策略拒收归为 [`SignedSyncError::HostRefused`]。

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use petalfall_base::minisign::{MAX_SIGNATURE_TEXT, SignatureError};
use petalfall_base::net_guard::HostPolicy;
use petalfall_download::{CancellationToken, DownloadTask, Error as DownloadError, TaskFailure};
use petalfall_instance::PETALFALL_META_DIR;
use petalfall_modpack::sync_manifest::{MAX_MANIFEST_BYTES, SyncManifestError};
use reqwest::Url;

use super::link::signature_url_of;
use super::{SIGNED_DIR, SignedSyncError};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 拉回内存的原始清单字节与对应 minisign 签名文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FetchedManifest {
    pub bytes: Vec<u8>,
    pub signature: String,
}

impl Petalfall {
    /// 经下载引擎取清单与签名，临时落到实例 `.petalfall/pack-sync-signed/incoming/`，读进内存后删掉。
    pub(crate) async fn fetch_signed_manifest(
        &self,
        version_dir: &Path,
        manifest_url: &Url,
        policy: Arc<HostPolicy>,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchedManifest> {
        let incoming = version_dir
            .join(PETALFALL_META_DIR)
            .join(SIGNED_DIR)
            .join("incoming");
        self.fetch_signed_manifest_to(&incoming, manifest_url, policy, cancel)
            .await
    }

    /// 经下载引擎取清单与签名并临时落到指定目录 `dir`（订阅前尚无实例目录时使用），读进内存后删掉。
    pub(crate) async fn fetch_signed_manifest_to(
        &self,
        dir: &Path,
        manifest_url: &Url,
        policy: Arc<HostPolicy>,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchedManifest> {
        if cancel.is_some_and(CancellationToken::is_cancelled)
            || self
                .cancel_token()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(CoreError::Download(DownloadError::Cancelled));
        }

        let signature_url = signature_url_of(manifest_url);
        policy
            .admits(manifest_url)
            .map_err(|reason| SignedSyncError::HostRefused(reason.to_string()))?;
        policy
            .admits(&signature_url)
            .map_err(|reason| SignedSyncError::HostRefused(reason.to_string()))?;

        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: dir.to_path_buf(),
                source,
            })?;

        // 每次拉取用独立随机名，避免并发预览/检查写同一路径，也避免命中盘上旧文件。
        let nonce = fastrand::u64(..);
        let manifest_path = dir.join(format!("manifest-{nonce:016x}.json"));
        let sig_path = dir.join(format!("manifest-{nonce:016x}.json.minisig"));

        let outcome = self
            .download_and_read_manifest(
                manifest_url,
                &signature_url,
                &manifest_path,
                &sig_path,
                policy,
                cancel,
            )
            .await;

        remove_if_exists(&manifest_path).await;
        remove_if_exists(&sig_path).await;
        outcome
    }

    async fn download_and_read_manifest(
        &self,
        manifest_url: &Url,
        signature_url: &Url,
        manifest_path: &Path,
        sig_path: &Path,
        policy: Arc<HostPolicy>,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchedManifest> {
        let manifest_task = DownloadTask::new(manifest_url.as_str(), manifest_path)
            .with_host_policy(Arc::clone(&policy))
            .with_size_limit(MAX_MANIFEST_BYTES);
        let sig_task = DownloadTask::new(signature_url.as_str(), sig_path)
            .with_host_policy(policy)
            .with_size_limit(MAX_SIGNATURE_TEXT as u64);

        let mut pool = self.download_pool();
        if let Some(token) = cancel {
            pool = pool.with_cancel(token.clone());
        }

        let report = pool
            .download_all(vec![manifest_task, sig_task], None)
            .await?;

        if !report.failures.is_empty() {
            return Err(select_fetch_failure(report.failures, sig_path));
        }

        let bytes =
            tokio::fs::read(manifest_path)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: manifest_path.to_path_buf(),
                    source,
                })?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(
                SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                    "清单大小超过上限 {MAX_MANIFEST_BYTES} 字节"
                )))
                .into(),
            );
        }

        let sig_bytes =
            tokio::fs::read(sig_path)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: sig_path.to_path_buf(),
                    source,
                })?;
        if sig_bytes.len() > MAX_SIGNATURE_TEXT {
            return Err(SignedSyncError::Manifest(SyncManifestError::Signature(
                SignatureError::TooLong {
                    found: sig_bytes.len(),
                    limit: MAX_SIGNATURE_TEXT,
                },
            ))
            .into());
        }

        let signature = String::from_utf8(sig_bytes).map_err(|err| {
            SignedSyncError::Manifest(SyncManifestError::Signature(SignatureError::Malformed(
                format!("签名文件不是有效的 UTF-8 文本：{err}"),
            )))
        })?;

        Ok(FetchedManifest { bytes, signature })
    }
}

/// 剥开多源耗尽与分片回退包装，拿到触发失败的最内层下载错误。
fn root_download_error(err: &DownloadError) -> &DownloadError {
    match err {
        DownloadError::AllSourcesExhausted { last, .. } => root_download_error(last),
        DownloadError::ChunkedFallbackFailed { fallback, .. } => root_download_error(fallback),
        other => other,
    }
}

/// 清单与签名并发拉取都可能失败：按「取消 > 主机拒收 > 超限 > 清单优先于签名」挑出最明确的错误。
fn select_fetch_failure(mut failures: Vec<TaskFailure>, sig_path: &Path) -> CoreError {
    if let Some(index) = failures
        .iter()
        .position(|f| matches!(root_download_error(&f.error), DownloadError::Cancelled))
    {
        let _ = failures.swap_remove(index);
        return CoreError::Download(DownloadError::Cancelled);
    }
    if let Some(index) = failures.iter().position(|f| {
        matches!(
            root_download_error(&f.error),
            DownloadError::HostRefused { .. }
        )
    }) {
        return map_task_failure(failures.swap_remove(index), sig_path);
    }
    if let Some(index) = failures.iter().position(|f| {
        matches!(
            root_download_error(&f.error),
            DownloadError::TooLarge { .. }
        )
    }) {
        return map_task_failure(failures.swap_remove(index), sig_path);
    }
    if let Some(index) = failures.iter().position(|f| f.task.dest != sig_path) {
        return map_task_failure(failures.swap_remove(index), sig_path);
    }
    map_task_failure(
        failures
            .into_iter()
            .next()
            .expect("调用方已确认失败列表非空"),
        sig_path,
    )
}

fn map_task_failure(failure: TaskFailure, sig_path: &Path) -> CoreError {
    let is_signature = failure.task.dest == sig_path;
    match root_download_error(&failure.error) {
        DownloadError::Cancelled => CoreError::Download(DownloadError::Cancelled),
        DownloadError::HostRefused { reason, .. } => {
            SignedSyncError::HostRefused(reason.to_string()).into()
        }
        DownloadError::TooLarge { limit, .. } => {
            if is_signature {
                SignedSyncError::Manifest(SyncManifestError::Signature(SignatureError::TooLong {
                    found: (*limit as usize).saturating_add(1),
                    limit: MAX_SIGNATURE_TEXT,
                }))
                .into()
            } else {
                SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                    "清单大小超过上限 {limit} 字节"
                )))
                .into()
            }
        }
        DownloadError::PolicyConflict { .. }
        | DownloadError::Base(petalfall_base::Error::Io { .. }) => {
            CoreError::Download(failure.error)
        }
        root => SignedSyncError::Unreachable {
            url: failure.task.url,
            reason: root.to_string(),
        }
        .into(),
    }
}

async fn remove_if_exists(path: &Path) {
    if let Err(err) = tokio::fs::remove_file(path).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), error = %err, "清理清单临时文件失败");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_facade(root: &Path) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("game"),
        )
    }

    fn lan_http_policy(url: &Url) -> Arc<HostPolicy> {
        Arc::new(HostPolicy::new(
            url.host_str().map(str::to_owned),
            true,
            true,
        ))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fetch_signed_manifest_downloads_both_and_cleans_incoming() {
        let server = MockServer::start().await;
        let manifest_body = br#"{"format":"petalfall-sync"}"#;
        let sig_body =
            "untrusted comment: petalfall-sync signature\nRWQ=\ntrusted comment: ok\nAA==\n";

        Mock::given(method("GET"))
            .and(path("/pack/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest_body.as_slice()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/pack/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sig_body))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let version_dir = dir.path().join("game/versions/demo");
        let manifest_url = Url::parse(&format!("{}/pack/manifest.json", server.uri())).unwrap();

        let fetched = facade
            .fetch_signed_manifest(
                &version_dir,
                &manifest_url,
                lan_http_policy(&manifest_url),
                None,
            )
            .await
            .unwrap();
        assert_eq!(fetched.bytes, manifest_body);
        assert_eq!(fetched.signature, sig_body);

        let incoming = version_dir
            .join(PETALFALL_META_DIR)
            .join(SIGNED_DIR)
            .join("incoming");
        let remaining = std::fs::read_dir(&incoming).unwrap().count();
        assert_eq!(remaining, 0, "读入内存后应删除全部临时文件");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fetch_signed_manifest_maps_missing_signature_to_unreachable() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"{}".as_slice()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/manifest.json.minisig"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let incoming = dir.path().join("tmp");
        let manifest_url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();

        let err = facade
            .fetch_signed_manifest_to(
                &incoming,
                &manifest_url,
                lan_http_policy(&manifest_url),
                None,
            )
            .await
            .unwrap_err();
        match err {
            CoreError::SignedSync(SignedSyncError::Unreachable { url, .. }) => {
                assert!(url.ends_with("/manifest.json.minisig"), "{url}");
            }
            other => panic!("应映射为 Unreachable，实际为 {other:?}"),
        }
        assert_eq!(std::fs::read_dir(&incoming).unwrap().count(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fetch_signed_manifest_refuses_disallowed_host_without_request() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let manifest_url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
        let policy = Arc::new(HostPolicy::new(["allowed.example".into()], false, false));

        let err = facade
            .fetch_signed_manifest_to(&dir.path().join("tmp"), &manifest_url, policy, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::SignedSync(SignedSyncError::HostRefused(_))),
            "实际为 {err:?}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fetch_signed_manifest_respects_cancellation_token() {
        let dir = tempfile::tempdir().unwrap();
        let facade = test_facade(dir.path());
        let manifest_url = Url::parse("https://pack.example/manifest.json").unwrap();
        let policy = Arc::new(HostPolicy::new(["pack.example".into()], false, false));
        let token = CancellationToken::new();
        token.cancel();

        let err = facade
            .fetch_signed_manifest_to(&dir.path().join("tmp"), &manifest_url, policy, Some(&token))
            .await
            .unwrap_err();
        assert!(err.is_cancelled(), "实际为 {err:?}");
    }
}
