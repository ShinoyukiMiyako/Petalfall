//! 发布服务器整合包时向 CurseForge 认文件。
//!
//! Modrinth 认不出的启用 jar 与资源包、光影、TaCZ 枪包 zip 按 CurseForge 指纹反查，认出的写成平台文件：清单只写 CurseForge
//! CDN 的地址，服主不用托管。作者不允许第三方分发的文件，平台的文件对象与 download-url 端点都不给地址，文件却仍在
//! CDN 上：按文件编号拼出地址、探测能下才认，并在清单里标记，订阅端据此决定下载它要不要依赖「自动下载受限的
//! CurseForge 文件」。
//!
//! 这一段只是让服主少托管一些文件，认不出来的照旧由服主托管，所以除取消以外的错误都不让发布失败。

use std::collections::HashMap;
use std::path::PathBuf;

use petalfall_modpack::sync_manifest::SyncCurseForgeRef;
use petalfall_modplatform::{
    CurseForgeClient, CurseForgeFile, CurseForgeFileState, fingerprint_file,
};
use reqwest::Url;

use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, PublishStage, emit};
use crate::facade::Petalfall;
use crate::modfs::{bounded_map, local_concurrency};
use crate::pack_signed::publish::{PlatformMatch, is_cancelled_error};
use crate::resources::{curseforge_download_url, is_safe_platform_file_name};

/// 每次指纹反查请求带的指纹数。接口文档没写上限，与按文件号批量取文件对象用同一个批量。
const FINGERPRINT_BATCH: usize = 200;

/// 写进清单的 CurseForge 地址只认这两个主机：清单的平台主机白名单里 CurseForge 只有它们，订阅端核对来源也只认它们。
const CURSEFORGE_CDN_HOSTS: [&str; 2] = ["edge.forgecdn.net", "mediafilez.forgecdn.net"];

/// 一个待向 CurseForge 认的本地文件。
pub(super) struct CurseForgeCandidate {
    /// 实例相对路径，即清单里的 `path`。
    pub(super) path: String,
    pub(super) source: PathBuf,
    pub(super) sha1: String,
    /// 本地实际字节数。
    pub(super) size: u64,
}

impl Petalfall {
    /// 向 CurseForge 认 `candidates`，返回「实例相对路径 -> 平台文件」。
    ///
    /// 没有候选时不构造客户端、不发请求。没有 CurseForge key 时记一条 info，一个也不认。取消照常报错；其余错误
    /// （平台 5xx、网络不通、探测报错、读文件失败）记 warn，出错前已认出的保留，其余由服主托管。
    pub(super) async fn identify_publish_on_curseforge(
        &self,
        candidates: Vec<CurseForgeCandidate>,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
        events: Option<&EventSink>,
    ) -> Result<HashMap<String, PlatformMatch>> {
        let mut hits = HashMap::new();
        let total = candidates.len();
        match self
            .recognize_on_curseforge(candidates, curseforge, events, &mut hits)
            .await
        {
            Ok(()) => {}
            Err(err) if is_cancelled_error(&err) => return Err(err),
            Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing)) => {
                tracing::info!(
                    candidates = total,
                    "未配置 CurseForge API key，发布时不向 CurseForge 认文件，这些文件按服主自托管处理"
                );
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    candidates = total,
                    recognized = hits.len(),
                    "发布时向 CurseForge 认文件失败，已认出的保留，其余按服主自托管处理"
                );
            }
        }
        Ok(hits)
    }

    /// 认出一个就往 `hits` 里放一个：中途出错时调用方要保留出错前认出的。
    async fn recognize_on_curseforge(
        &self,
        candidates: Vec<CurseForgeCandidate>,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
        events: Option<&EventSink>,
        hits: &mut HashMap<String, PlatformMatch>,
    ) -> Result<()> {
        if candidates.is_empty() {
            return Ok(());
        }
        let client = curseforge()?;
        emit(
            events,
            CoreEvent::Publish(PublishStage::QueryCurseforge {
                count: candidates.len(),
            }),
        );

        let cancel = self.cancel_token().cloned();
        let fingerprinted = bounded_map(
            candidates,
            local_concurrency(),
            move |candidate: CurseForgeCandidate| {
                let cancel = cancel.clone();
                async move {
                    if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                        return Err(petalfall_modpack::Error::Cancelled.into());
                    }
                    let fingerprint = fingerprint_file(&candidate.source).await?;
                    Ok((fingerprint, candidate))
                }
            },
        )
        .await?;

        let mut by_fingerprint: HashMap<u32, Vec<CurseForgeCandidate>> = HashMap::new();
        for (fingerprint, candidate) in fingerprinted {
            by_fingerprint
                .entry(fingerprint)
                .or_default()
                .push(candidate);
        }
        let mut fingerprints: Vec<u32> = by_fingerprint.keys().copied().collect();
        fingerprints.sort_unstable();

        for batch in fingerprints.chunks(FINGERPRINT_BATCH) {
            let matches = self
                .cancellable(client.fingerprint_matches(batch))
                .await??;
            let mut files_by_fingerprint: HashMap<u32, Vec<CurseForgeFile>> = HashMap::new();
            for hit in matches {
                // 请求侧的指纹是 32 位，装不进 u32 的返回值不可能来自本次请求。
                if let Ok(fingerprint) = u32::try_from(hit.file.file_fingerprint) {
                    files_by_fingerprint
                        .entry(fingerprint)
                        .or_default()
                        .push(hit.file);
                }
            }
            for fingerprint in batch {
                let Some(files) = files_by_fingerprint.get(fingerprint) else {
                    continue;
                };
                for candidate in &by_fingerprint[fingerprint] {
                    let Some(file) = matching_file(files, candidate) else {
                        continue;
                    };
                    if let Some((url, restricted)) =
                        self.curseforge_publish_url(&client, file).await?
                    {
                        hits.insert(
                            candidate.path.clone(),
                            PlatformMatch {
                                url,
                                curseforge: Some(SyncCurseForgeRef {
                                    project: file.mod_id,
                                    file: file.id,
                                    restricted,
                                }),
                            },
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// 定出写进清单的下载地址，以及它是不是按文件编号拼出来的（作者不允许第三方分发）。定不出返回 `None`。
    ///
    /// 平台给了地址（文件对象自带或端点给的）而主机不对时不再往下拼：文件开放了分发，拼出来再标成受限，订阅端就会
    /// 平白要求开启一项本不需要的设置。
    async fn curseforge_publish_url(
        &self,
        client: &CurseForgeClient,
        file: &CurseForgeFile,
    ) -> Result<Option<(Url, bool)>> {
        if let Some(raw) = file
            .download_url
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())
        {
            return Ok(forgecdn_url(raw).map(|url| (url, false)));
        }
        if let Some(raw) = self
            .cancellable(curseforge_download_url(client, file.mod_id, file.id))
            .await??
        {
            return Ok(forgecdn_url(&raw).map(|url| (url, false)));
        }
        let Some(probe) = client.derived_download_url(file.id, &file.file_name) else {
            return Ok(None);
        };
        if self
            .cancellable(client.probe_derived_download(&probe))
            .await??
            .is_none()
        {
            return Ok(None);
        }
        // 探测用的地址跟着客户端的 CDN 根走，清单要发给别的机器，写的必须是线上地址。
        let Some(raw) = CurseForgeClient::canonical_download_url(file.id, &file.file_name) else {
            return Ok(None);
        };
        let url = Url::parse(&raw).map_err(|source| petalfall_base::Error::UrlParse {
            url: raw.clone(),
            source,
        })?;
        Ok(Some((url, true)))
    }
}

/// 指纹命中的文件里与本地这个文件是同一份、能写进清单的那个。
///
/// 指纹只有 32 位，同一指纹可能命中多个文件，逐个比 SHA-1 与长度，对不上的不认。编号为 0 的写进清单会让清单无效，
/// 平台数据出了这种岔子不该让整次发布失败。
fn matching_file<'a>(
    files: &'a [CurseForgeFile],
    candidate: &CurseForgeCandidate,
) -> Option<&'a CurseForgeFile> {
    files.iter().find(|file| {
        file.sha1()
            .is_some_and(|sha1| sha1.eq_ignore_ascii_case(&candidate.sha1))
            && file.file_length == Some(candidate.size)
            && file.state() == CurseForgeFileState::Usable
            && is_safe_platform_file_name(&file.file_name)
            && file.id > 0
            && file.mod_id > 0
    })
}

fn forgecdn_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let on_cdn = url.scheme() == "https"
        && url.host_str().is_some_and(|host| {
            CURSEFORGE_CDN_HOSTS
                .iter()
                .any(|cdn| host.eq_ignore_ascii_case(cdn))
        });
    on_cdn.then_some(url)
}
