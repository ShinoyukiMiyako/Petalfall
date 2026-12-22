//! 对计划里要放入的文件核对内容门槛：从远端按范围读，或从下到暂存区的整包读。
//!
//! 覆盖文件远端读时每个条目只取开头（[`RemotePackReader::read_entry_head`]），本地读从暂存包里按条目序号读；
//! 资源包与光影目录下开头是压缩包的，整个条目解进内存列出内层目录。走到这里的清单远程文件是平台反查不到的那些
//! （GitHub、GitLab 上的，或 CDN 上反查不到的）：对它的地址发 `Range: bytes=0-7` 只取文件头，落在资源包、光影目录
//! 且开头是压缩包的整份下到 [`StagingDir::blob_path`]（暂存那一步按同一位置复用），再读目录。远程文件的地址都出自
//! 清单解析，主机已按清单的白名单核过。
//!
//! 任一读取没有完整成功，整次报 [`SyncError::Unverified`]：内容门槛是「放入之前先问」的依据，读不全就无从判断，
//! 不当成没命中放行。哪个落点、为什么没读成记进日志，不进给玩家看的原文。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::future::{Future, poll_fn};
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use petalfall_download::DownloadTask;
use petalfall_modpack::OverrideEntry;

use super::error::SyncError;
use super::model::{DesiredFile, DesiredState, FileFetch, PathKey, StagingDir};
use super::policy::{GateRule, needs_header, needs_nested};
use super::sniff::{HeaderKind, content_gate, header_kind};
use crate::error::{CoreError, Result};
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::modpack_summary::RemotePackReader;

/// 远端逐个读的条目超过这么多时先下整包：每个条目至少一个范围请求，条目多了整包更省。只数包里的条目，
/// 清单远程文件不在包里，下整包帮不上它们。
const REMOTE_ENTRY_LIMIT: usize = 32;
/// 同时在飞的远端读取。
const REMOTE_CONCURRENCY: usize = 8;
/// 规则 2 看的文件头字节数。
const HEAD_BYTES: usize = 8;
/// 内层压缩包解进内存的上限，挡住压缩炸弹；超过的按读取没有完整成功处理。
const NESTED_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// 远程文件取文件头的单次请求时限，与读包尾的范围请求相同。
const HEAD_TIMEOUT: Duration = Duration::from_secs(20);
/// 报给玩家的原文里核对的是什么。
const WHAT: &str = "整合包文件的内容";

#[derive(Clone, Copy)]
pub enum ProbeSource<'a> {
    Remote(&'a RemotePackReader),
    Local(&'a Path),
}

/// 要核对的条目超过 32 个，或其中有 resourcepacks/、shaderpacks/ 下的覆盖文件：先把包下到暂存区再核对。
pub fn needs_local(desired: &DesiredState, keys: &[PathKey]) -> bool {
    let entries: Vec<&DesiredFile> = targets(desired, keys)
        .into_iter()
        .filter(|file| matches!(file.fetch, FileFetch::PackEntry(_)))
        .collect();
    entries.len() > REMOTE_ENTRY_LIMIT
        || entries.iter().any(|file| needs_nested(file.path.as_str()))
}

impl Petalfall {
    /// 对 keys 里的文件判规则 2、3，返回命中的。任一读取没有完整成功报 SyncError::Unverified。
    pub async fn probe_pack_content(
        &self,
        desired: &DesiredState,
        keys: &[PathKey],
        source: ProbeSource<'_>,
        staging: &StagingDir,
        events: Option<&EventSink>,
    ) -> Result<HashMap<PathKey, GateRule>> {
        let mut entries = Vec::new();
        let mut remote = Vec::new();
        for file in targets(desired, keys) {
            match &file.fetch {
                FileFetch::PackEntry(entry) => entries.push(EntryTarget {
                    key: file.key.clone(),
                    path: file.path.as_str().to_owned(),
                    entry: entry.clone(),
                    nested: needs_nested(file.path.as_str()),
                }),
                FileFetch::Remote { urls } => remote.push((file, urls.as_slice())),
                FileFetch::Guarded { .. } => {}
                FileFetch::CurseForge { download_url, .. } => {
                    if let Some(url) = download_url {
                        remote.push((file, std::slice::from_ref(url)));
                    }
                }
            }
        }
        let mut facts = match (source, entries.is_empty()) {
            (_, true) => Vec::new(),
            (ProbeSource::Local(pack), false) => read_local_entries(pack, entries).await?,
            (ProbeSource::Remote(reader), false) => read_remote_entries(reader, &entries).await?,
        };
        facts.extend(self.read_remote_files(&remote, staging, events).await?);
        Ok(facts
            .into_iter()
            .filter_map(|fact| {
                content_gate(&fact.path, &fact.head, fact.nested.as_deref())
                    .map(|rule| (fact.key, rule))
            })
            .collect())
    }

    /// 清单远程文件：先按范围取文件头，资源包、光影目录下开头是压缩包的再整份下到暂存区读目录。
    async fn read_remote_files(
        &self,
        files: &[(&DesiredFile, &[String])],
        staging: &StagingDir,
        events: Option<&EventSink>,
    ) -> Result<Vec<Fact>> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let http = self.http();
        let jobs = files
            .iter()
            .map(|&(file, urls)| {
                Box::pin(remote_head(&http, file.path.as_str(), urls, file.size))
                    as Job<'_, Vec<u8>>
            })
            .collect();
        let heads = run_bounded(jobs, REMOTE_CONCURRENCY)
            .await
            .map_err(unverified)?;

        let whole: Vec<(&DesiredFile, &[String], PathBuf)> = files
            .iter()
            .zip(&heads)
            .filter(|((file, _), head)| {
                needs_nested(file.path.as_str()) && header_kind(head) == HeaderKind::Zip
            })
            .map(|(&(file, urls), _)| (file, urls, staging.blob_path(&file.key)))
            .collect();
        self.download_whole(&whole, events).await?;
        let blobs: Vec<(PathKey, String, PathBuf)> = whole
            .into_iter()
            .map(|(file, _, blob)| (file.key.clone(), file.path.as_str().to_owned(), blob))
            .collect();
        let mut nested: HashMap<PathKey, Vec<String>> = tokio::task::spawn_blocking(move || {
            blobs
                .into_iter()
                .map(|(key, path, blob)| {
                    blob_names(&blob)
                        .map(|names| (key, names))
                        .map_err(|reason| failure(&path, reason))
                })
                .collect::<std::result::Result<HashMap<_, _>, ReadFailure>>()
        })
        .await?
        .map_err(unverified)?;

        Ok(files
            .iter()
            .zip(heads)
            .map(|(&(file, _), head)| Fact {
                key: file.key.clone(),
                path: file.path.as_str().to_owned(),
                nested: nested.remove(&file.key),
                head,
            })
            .collect())
    }

    /// 整份下载远程文件，带 sha1 与大小；失败的有备用地址就换地址再下一轮。取消与下载池自身的故障照原样报出，
    /// 某个文件所有地址都下不成报 Unverified。
    async fn download_whole(
        &self,
        files: &[(&DesiredFile, &[String], PathBuf)],
        events: Option<&EventSink>,
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        struct Pending {
            path: String,
            task: DownloadTask,
            fallbacks: Vec<String>,
        }
        let mut pending = Vec::with_capacity(files.len());
        for (file, urls, blob) in files {
            let (first, rest) = urls
                .split_first()
                .expect("取到文件头的远程文件至少有一个地址");
            let mut task = DownloadTask::new(first.clone(), blob.clone()).with_size(file.size);
            if let Some(sha1) = file.pack.as_str().strip_prefix("sha1:") {
                task = task.with_sha1(sha1);
            }
            pending.push(Pending {
                path: file.path.as_str().to_owned(),
                task,
                fallbacks: rest.to_vec(),
            });
        }
        let pool = self.download_pool_reporting(events);
        while !pending.is_empty() {
            // 还有备用地址可换的文件失败了立刻换，不在同一个地址上多等几轮收尾重试。
            let tasks = pending
                .iter()
                .map(|item| {
                    let task = item.task.clone();
                    if item.fallbacks.is_empty() {
                        task
                    } else {
                        task.without_tail_retry()
                    }
                })
                .collect();
            let report = pool.download_all(tasks, None).await?;
            let mut failed: HashMap<PathBuf, petalfall_download::Error> = report
                .failures
                .into_iter()
                .map(|failure| (failure.task.dest, failure.error))
                .collect();
            let mut retry = Vec::new();
            for mut item in pending {
                let Some(error) = failed.remove(&item.task.dest) else {
                    continue;
                };
                if item.fallbacks.is_empty() {
                    return Err(unverified(failure(&item.path, describe(&error))));
                }
                tracing::warn!(url = %item.task.url, error = %describe(&error), "整合包文件下载失败，换备用地址");
                item.task.url = item.fallbacks.remove(0);
                retry.push(item);
            }
            pending = retry;
        }
        Ok(())
    }
}

/// 包里的一个覆盖文件要读什么。
struct EntryTarget {
    key: PathKey,
    path: String,
    entry: OverrideEntry,
    /// 在资源包、光影目录下：开头是压缩包时还要读内层目录。
    nested: bool,
}

/// 一个文件读到的事实。
struct Fact {
    key: PathKey,
    path: String,
    head: Vec<u8>,
    nested: Option<Vec<String>>,
}

/// 一次读取没有完整成功：哪个落点、为什么。
struct ReadFailure {
    path: String,
    reason: String,
}

fn failure(path: &str, reason: impl Into<String>) -> ReadFailure {
    ReadFailure {
        path: path.to_owned(),
        reason: reason.into(),
    }
}

fn unverified(failure: ReadFailure) -> CoreError {
    tracing::warn!(path = %failure.path, reason = %failure.reason, "核对整合包文件的内容时没有读完整，这次不更新");
    SyncError::Unverified {
        what: WHAT.to_owned(),
    }
    .into()
}

/// 错误连同它的来源链写成一行，进日志用。
fn describe(err: &(dyn std::error::Error + 'static)) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push('：');
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// keys 里要读字节才能判的文件：规则 2 要文件头，或规则 3 要内层目录。
fn targets<'a>(desired: &'a DesiredState, keys: &[PathKey]) -> Vec<&'a DesiredFile> {
    let wanted: HashSet<&PathKey> = keys.iter().collect();
    desired
        .files
        .iter()
        .filter(|file| {
            let path = file.path.as_str();
            wanted.contains(&file.key) && (needs_header(path) || needs_nested(path))
        })
        .collect()
}

/// 从暂存的整包里按序号读条目，放在阻塞线程上。
async fn read_local_entries(pack: &Path, targets: Vec<EntryTarget>) -> Result<Vec<Fact>> {
    let pack = pack.to_path_buf();
    tokio::task::spawn_blocking(move || read_pack_entries(&pack, targets))
        .await?
        .map_err(unverified)
}

fn read_pack_entries(
    pack: &Path,
    targets: Vec<EntryTarget>,
) -> std::result::Result<Vec<Fact>, ReadFailure> {
    let pack_name = pack.display().to_string();
    let file = std::fs::File::open(pack).map_err(|err| {
        failure(
            &pack_name,
            format!("打开暂存的整合包失败：{}", describe(&err)),
        )
    })?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file)).map_err(|err| {
        failure(
            &pack_name,
            format!("暂存的整合包读不出目录：{}", describe(&err)),
        )
    })?;
    targets
        .into_iter()
        .map(|target| {
            let failed = |reason: String| failure(&target.path, reason);
            let mut file = archive
                .by_index(target.entry.index)
                .map_err(|err| failed(format!("打开条目失败：{}", describe(&err))))?;
            // 序号对不上名字说明暂存包已不是列目录时的那一个。
            let name = petalfall_modpack::entry_name(&file)
                .map_err(|err| failed(format!("读条目名失败：{}", describe(&err))))?;
            if name != target.entry.entry_name {
                return Err(failed(format!(
                    "第 {} 个条目是 {name}，不是 {}",
                    target.entry.index, target.entry.entry_name
                )));
            }
            let mut head = Vec::with_capacity(HEAD_BYTES);
            file.by_ref()
                .take(HEAD_BYTES as u64)
                .read_to_end(&mut head)
                .map_err(|err| failed(format!("读条目开头失败：{}", describe(&err))))?;
            let nested = if target.nested && header_kind(&head) == HeaderKind::Zip {
                if target.entry.size > NESTED_MAX_BYTES {
                    return Err(failed(format!(
                        "内层压缩包 {} 字节，超过 {NESTED_MAX_BYTES} 字节的上限",
                        target.entry.size
                    )));
                }
                // 读到条目结尾时 zip 顺带核对 CRC。
                let mut bytes = head.clone();
                file.take(NESTED_MAX_BYTES + 1 - head.len() as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|err| failed(format!("读内层压缩包失败：{}", describe(&err))))?;
                if bytes.len() as u64 > NESTED_MAX_BYTES {
                    return Err(failed(format!(
                        "内层压缩包解压后超过 {NESTED_MAX_BYTES} 字节的上限"
                    )));
                }
                Some(zip_names(Cursor::new(bytes)).map_err(failed)?)
            } else {
                None
            };
            Ok(Fact {
                key: target.key,
                path: target.path,
                head,
                nested,
            })
        })
        .collect()
}

/// 远端按范围读条目，至多 [`REMOTE_CONCURRENCY`] 个一起。
async fn read_remote_entries(
    reader: &RemotePackReader,
    targets: &[EntryTarget],
) -> Result<Vec<Fact>> {
    let jobs = targets
        .iter()
        .map(|target| Box::pin(read_remote_entry(reader, target)) as Job<'_, Fact>)
        .collect();
    run_bounded(jobs, REMOTE_CONCURRENCY)
        .await
        .map_err(unverified)
}

/// 远端读一个条目的开头；资源包、光影目录下开头是压缩包的，整个条目读进内存列目录（调用方一般已改走本地，
/// 见 [`needs_local`]）。
async fn read_remote_entry(
    reader: &RemotePackReader,
    target: &EntryTarget,
) -> std::result::Result<Fact, ReadFailure> {
    let failed = |reason: String| failure(&target.path, reason);
    let entry = reader
        .entry(target.entry.index)
        .filter(|entry| entry.name == target.entry.entry_name)
        .ok_or_else(|| {
            failed(format!(
                "包里第 {} 个条目已不是 {}",
                target.entry.index, target.entry.entry_name
            ))
        })?;
    let head = reader
        .read_entry_head(entry, HEAD_BYTES)
        .await
        .map_err(|err| failed(format!("读条目开头失败：{}", describe(&err))))?;
    let nested = if target.nested && header_kind(&head) == HeaderKind::Zip {
        let bytes = reader
            .read_entry_bytes(entry, NESTED_MAX_BYTES)
            .await
            .map_err(|err| failed(format!("读内层压缩包失败：{}", describe(&err))))?;
        let names = tokio::task::spawn_blocking(move || zip_names(Cursor::new(bytes)))
            .await
            .map_err(|err| failed(format!("列内层目录的线程异常结束：{err}")))?
            .map_err(failed)?;
        Some(names)
    } else {
        None
    };
    Ok(Fact {
        key: target.key.clone(),
        path: target.path.clone(),
        head,
        nested,
    })
}

/// 远程文件的开头：按顺序试各个地址，取到为止。
async fn remote_head(
    http: &reqwest::Client,
    path: &str,
    urls: &[String],
    size: u64,
) -> std::result::Result<Vec<u8>, ReadFailure> {
    let want = usize::try_from(size).map_or(HEAD_BYTES, |size| size.min(HEAD_BYTES));
    if want == 0 {
        return Ok(Vec::new());
    }
    let mut last = "清单里没有下载地址".to_owned();
    for url in urls {
        match fetch_head(http, url, want).await {
            Ok(head) => return Ok(head),
            Err(reason) => {
                tracing::warn!(%url, %reason, "取整合包文件的开头失败");
                last = format!("{url}：{reason}");
            }
        }
    }
    Err(failure(path, last))
}

/// 对一个地址发 `Range: bytes=0-<want-1>`，读够 `want` 字节。不按范围给、回 200 整个文件的服务器也只读到够数，
/// 剩下的随响应一起丢掉。
async fn fetch_head(
    http: &reqwest::Client,
    url: &str,
    want: usize,
) -> std::result::Result<Vec<u8>, String> {
    let mut response = http
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes=0-{}", want - 1))
        .timeout(HEAD_TIMEOUT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|err| describe(&err))?;
    let mut head = Vec::with_capacity(want);
    while head.len() < want {
        let Some(chunk) = response.chunk().await.map_err(|err| describe(&err))? else {
            break;
        };
        let take = chunk.len().min(want - head.len());
        head.extend_from_slice(&chunk[..take]);
    }
    if head.len() < want {
        return Err(format!("只读到 {} 字节，应有 {want} 字节", head.len()));
    }
    Ok(head)
}

/// 下到暂存区的压缩包的条目名。
fn blob_names(blob: &Path) -> std::result::Result<Vec<String>, String> {
    let file = std::fs::File::open(blob)
        .map_err(|err| format!("打开 {} 失败：{}", blob.display(), describe(&err)))?;
    zip_names(BufReader::new(file))
}

fn zip_names(reader: impl Read + Seek) -> std::result::Result<Vec<String>, String> {
    let archive = zip::ZipArchive::new(reader)
        .map_err(|err| format!("内层压缩包读不出目录：{}", describe(&err)))?;
    archive
        .file_names()
        .map(|name| name.map(Cow::into_owned))
        .collect::<std::result::Result<_, _>>()
        .map_err(|err| format!("内层压缩包读不出条目名：{}", describe(&err)))
}

type Job<'a, T> = Pin<Box<dyn Future<Output = std::result::Result<T, ReadFailure>> + Send + 'a>>;

/// 至多 `limit` 个一起跑，结果按输入顺序；任一失败即返回它，其余的随之丢弃。这些读取借着同一个远端读包器，
/// 交不给要求 `'static` 的 `JoinSet`，所以在当前任务里轮流推进。
async fn run_bounded<T: Send>(
    jobs: Vec<Job<'_, T>>,
    limit: usize,
) -> std::result::Result<Vec<T>, ReadFailure> {
    let mut done: Vec<Option<T>> = jobs.iter().map(|_| None).collect();
    let mut queue = jobs.into_iter().enumerate();
    let mut running: Vec<(usize, Job<'_, T>)> = queue.by_ref().take(limit.max(1)).collect();
    poll_fn(|cx| {
        let mut at = 0;
        while at < running.len() {
            match running[at].1.as_mut().poll(cx) {
                Poll::Pending => at += 1,
                Poll::Ready(Err(failure)) => return Poll::Ready(Err(failure)),
                Poll::Ready(Ok(value)) => {
                    // 换到 at 上的那一个、补进来的新任务都还没在这一轮推过，at 不前进。
                    let (index, _) = running.swap_remove(at);
                    done[index] = Some(value);
                    running.extend(queue.next());
                }
            }
        }
        if running.is_empty() {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    })
    .await?;
    Ok(done
        .into_iter()
        .map(|value| value.expect("每个任务都恰好完成一次"))
        .collect())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Arc;

    use petalfall_modpack::SafeRelativePath;
    use petalfall_modplatform::Platform;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};
    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::instances::tests::petalfall_at;
    use crate::pack_sync::hash::{Checksum, ChecksumAlgo, checksum_bytes};
    use crate::pack_sync::model::{Binding, PackFile, VersionRef};
    use crate::pack_sync::policy::policy_for;
    use crate::pack_sync::store::FileOrigin;

    const PE: &[u8] = b"MZ\x90\x00\x03\x00\x00\x00\x04\x00 program body";
    const MANIFEST: &str = r#"{"formatVersion":1,"game":"minecraft","versionId":"1.0.0","name":"测试包","files":[],"dependencies":{"minecraft":"1.21.1"}}"#;

    /// 按 Range 回 206 与对应片段；不带 Range 回 200 整个文件。
    struct Ranged(Arc<Vec<u8>>);

    impl Respond for Ranged {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body = self.0.as_slice();
            let Some(spec) = request
                .headers
                .get("range")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("bytes="))
            else {
                return ResponseTemplate::new(200).set_body_bytes(body);
            };
            let (start, end) = spec.split_once('-').unwrap();
            let start: usize = start.parse().unwrap();
            let end = end.parse::<usize>().unwrap().min(body.len() - 1);
            ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes {start}-{end}/{}", body.len()).as_str(),
                )
                .set_body_bytes(&body[start..=end])
        }
    }

    async fn serve(server: &MockServer, at: &str, body: &[u8]) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(Ranged(Arc::new(body.to_vec())))
            .mount(server)
            .await;
    }

    /// `at` 收到的请求各自带的 Range，按到达顺序。
    async fn ranges(server: &MockServer, at: &str) -> Vec<Option<String>> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == at)
            .map(|request| {
                request
                    .headers
                    .get("range")
                    .map(|value| value.to_str().unwrap().to_owned())
            })
            .collect()
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, body) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(body).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// 包里的覆盖文件，落点与内容。
    fn pack_overrides() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("config/readme.txt", PE.to_vec()),
            ("config/sodium.json", br#"{"a":1}"#.to_vec()),
            ("config/empty.zip", zip_of(&[])),
            ("config/helper.jar.disabled", zip_of(&[("a.class", b"x")])),
            (
                "kubejs/server_scripts/x.js",
                b"ServerEvents.recipes(event => {})".to_vec(),
            ),
            ("kubejs/assets/x.zip", zip_of(&[("a.txt", b"a")])),
            (
                "shaderpacks/sneaky.zip",
                zip_of(&[
                    ("shaders/final.fsh", b"void main() {}"),
                    ("x/Payload.CLASS", b"\xca\xfe\xba\xbe"),
                ]),
            ),
            (
                "resourcepacks/plain.zip",
                zip_of(&[
                    ("pack.mcmeta", b"{}"),
                    ("assets/minecraft/textures/a.png", b"png"),
                ]),
            ),
            ("resourcepacks/empty.zip", zip_of(&[])),
            (
                "resourcepacks/jarlike.zip",
                zip_of(&[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0")]),
            ),
        ]
    }

    fn pack_bytes() -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "modrinth.index.json",
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(MANIFEST.as_bytes()).unwrap();
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (path, body) in pack_overrides() {
            writer
                .start_file(format!("overrides/{path}"), deflated)
                .unwrap();
            writer.write_all(&body).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn entry(index: usize, path: &str) -> OverrideEntry {
        OverrideEntry {
            index,
            entry_name: format!("overrides/{path}"),
            path: SafeRelativePath::new(path).unwrap(),
            size: 10,
            crc32: 0,
        }
    }

    /// 期望状态：覆盖文件取自包的目录，远程文件给落点、地址与内容。
    fn desired_state(
        overrides: Vec<OverrideEntry>,
        remote: &[(&str, Vec<String>, &[u8])],
    ) -> DesiredState {
        let mut files: Vec<DesiredFile> = overrides
            .into_iter()
            .map(|entry| DesiredFile {
                key: PathKey::of(entry.path.as_str()),
                path: entry.path.clone(),
                origin: FileOrigin::Override,
                policy: policy_for(entry.path.as_str()),
                pack: Checksum::crc32(entry.crc32),
                size: entry.size,
                sha512: None,
                fetch: FileFetch::PackEntry(entry),
                optional: false,
                rewrite: None,
            })
            .collect();
        let override_files = files.len();
        files.extend(remote.iter().map(|(path, urls, body)| DesiredFile {
            key: PathKey::of(path),
            path: SafeRelativePath::new(*path).unwrap(),
            origin: FileOrigin::Remote,
            policy: policy_for(path),
            pack: checksum_bytes(body, ChecksumAlgo::Sha1),
            size: body.len() as u64,
            sha512: None,
            fetch: FileFetch::Remote { urls: urls.clone() },
            optional: false,
            rewrite: None,
        }));
        files.sort_by(|a, b| a.key.cmp(&b.key));
        DesiredState {
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "AbCd1234".into(),
            }),
            signed: None,
            version: VersionRef {
                version_id: "Ver00001".into(),
                version_number: Some("1.0.0".into()),
                name: None,
                published_at: None,
            },
            pack: PackFile {
                url: "https://cdn.modrinth.com/data/AbCd1234/versions/Ver00001/pack.mrpack".into(),
                file_name: "pack.mrpack".into(),
                sha1: None,
                sha512: Some("0".repeat(128)),
                size: 0,
                send_cdn_credential: false,
            },
            name: "测试包".into(),
            minecraft: "1.21.1".into(),
            loader: None,
            recommended_ram_mb: None,
            source_format: None,
            files,
            remote_files: remote.len(),
            override_files,
        }
    }

    fn keys_of(desired: &DesiredState) -> Vec<PathKey> {
        desired.files.iter().map(|file| file.key.clone()).collect()
    }

    fn staging_for(root: &Path, desired: &DesiredState) -> StagingDir {
        StagingDir::for_target(&root.join(".minecraft/versions/Pack"), desired)
    }

    fn is_unverified(err: &CoreError) -> bool {
        matches!(err, CoreError::PackSync(SyncError::Unverified { what }) if what == "整合包文件的内容")
    }

    #[test]
    fn needs_local_counts_pack_entries_and_looks_for_pack_directories() {
        let configs = |n: usize| {
            (0..n)
                .map(|i| entry(i, &format!("config/c{i}.txt")))
                .collect::<Vec<_>>()
        };
        let at_limit = desired_state(configs(32), &[]);
        assert!(!needs_local(&at_limit, &keys_of(&at_limit)));
        let over = desired_state(configs(33), &[]);
        assert!(needs_local(&over, &keys_of(&over)));
        // 只数要读的：不在 keys 里的、路径规则已经命中不必读的都不算。
        assert!(!needs_local(&over, &keys_of(&over)[..32]));
        let mut with_mod = configs(32);
        with_mod.push(entry(32, "mods/a.jar"));
        let with_mod = desired_state(with_mod, &[]);
        assert!(!needs_local(&with_mod, &keys_of(&with_mod)));
        // 资源包、光影目录下的覆盖文件一个就够。
        let shader = desired_state(vec![entry(0, "ShaderPacks/a.zip")], &[]);
        assert!(needs_local(&shader, &keys_of(&shader)));
        assert!(!needs_local(&shader, &[]));
        // 清单远程文件不在包里，下整包帮不上它们。
        let paths: Vec<String> = (0..40).map(|i| format!("config/r{i}.dat")).collect();
        let mut remote: Vec<(&str, Vec<String>, &[u8])> = paths
            .iter()
            .map(|path| (path.as_str(), vec!["https://github.com/a/b".to_owned()], PE))
            .collect();
        remote.push((
            "resourcepacks/r.zip",
            vec!["https://github.com/a/r.zip".to_owned()],
            PE,
        ));
        let remote = desired_state(Vec::new(), &remote);
        assert!(!needs_local(&remote, &keys_of(&remote)));
    }

    /// 同一个包，远端按范围读与下到暂存区后本地读，判出的门槛完全一样；四条规则里要读字节的两条各有正反例。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn remote_and_local_reads_find_the_same_gates() {
        let server = MockServer::start().await;
        let pack = pack_bytes();
        serve(&server, "/pack.mrpack", &pack).await;
        let remote_zip = zip_of(&[("net/x/Hook.class", b"\xca\xfe\xba\xbe")]);
        let plain_zip = zip_of(&[("pack.mcmeta", b"{}")]);
        let remote_files: [(&str, &str, &[u8]); 5] = [
            ("config/tool.dat", "/gh/tool.dat", PE),
            ("config/tiny.txt", "/gh/tiny.txt", b"abc"),
            ("resourcepacks/remote.zip", "/gh/remote.zip", &remote_zip),
            (
                "resourcepacks/remote-plain.zip",
                "/gh/plain.zip",
                &plain_zip,
            ),
            // 路径规则已经命中，不读：这个地址没挂，读了就会失败。
            ("mods/remote.jar", "/gh/remote.jar", b"PK\x03\x04"),
        ];
        for (_, at, body) in &remote_files[..4] {
            serve(&server, at, body).await;
        }
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let reader = petalfall
            .open_remote_pack(&format!("{}/pack.mrpack", server.uri()), Platform::Modrinth)
            .await
            .unwrap();
        let remote: Vec<(&str, Vec<String>, &[u8])> = remote_files
            .iter()
            .map(|&(path, at, body)| (path, vec![format!("{}{at}", server.uri())], body))
            .collect();
        let desired = desired_state(reader.overrides().unwrap(), &remote);
        let keys = keys_of(&desired);
        let staging = staging_for(tmp.path(), &desired);
        let expected: HashMap<PathKey, GateRule> = [
            ("config/readme.txt", GateRule::BinaryHeader),
            ("config/empty.zip", GateRule::BinaryHeader),
            ("kubejs/assets/x.zip", GateRule::BinaryHeader),
            ("shaderpacks/sneaky.zip", GateRule::CodeInPack),
            ("resourcepacks/jarlike.zip", GateRule::CodeInPack),
            ("config/tool.dat", GateRule::BinaryHeader),
            ("resourcepacks/remote.zip", GateRule::CodeInPack),
        ]
        .into_iter()
        .map(|(path, rule)| (PathKey::of(path), rule))
        .collect();
        assert!(needs_local(&desired, &keys));

        let from_remote = petalfall
            .probe_pack_content(
                &desired,
                &keys,
                ProbeSource::Remote(&reader),
                &staging,
                None,
            )
            .await
            .unwrap();
        assert_eq!(from_remote, expected);

        let pack_requests = ranges(&server, "/pack.mrpack").await.len();
        std::fs::create_dir_all(&staging.root).unwrap();
        std::fs::write(staging.pack_path(), &pack).unwrap();
        let from_local = petalfall
            .probe_pack_content(
                &desired,
                &keys,
                ProbeSource::Local(&staging.pack_path()),
                &staging,
                None,
            )
            .await
            .unwrap();
        assert_eq!(from_local, expected);
        assert_eq!(
            ranges(&server, "/pack.mrpack").await.len(),
            pack_requests,
            "本地读不再向包的地址发请求"
        );

        // 资源包目录下开头是压缩包的远程文件整份下到了暂存位置；其余远程文件只取开头，比 8 字节短的按实际长度取。
        for (path, body) in [
            ("resourcepacks/remote.zip", &remote_zip),
            ("resourcepacks/remote-plain.zip", &plain_zip),
        ] {
            assert_eq!(
                &std::fs::read(staging.blob_path(&PathKey::of(path))).unwrap(),
                body,
                "{path}"
            );
        }
        assert!(!staging.blob_path(&PathKey::of("config/tool.dat")).exists());
        let head = Some("bytes=0-7".to_owned());
        assert_eq!(ranges(&server, "/gh/tool.dat").await, vec![head.clone(); 2]);
        assert_eq!(
            ranges(&server, "/gh/tiny.txt").await,
            vec![Some("bytes=0-2".to_owned()); 2]
        );
        assert_eq!(
            ranges(&server, "/gh/remote.jar").await,
            Vec::<Option<String>>::new()
        );
    }

    /// 远程文件的地址按顺序换：前一个回 500 就试下一个；一个都读不成，整次报 Unverified。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_range_read_of_a_remote_file_stops_the_check() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/broken"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        serve(&server, "/tool.dat", PE).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let broken = format!("{}/broken", server.uri());
        let good = format!("{}/tool.dat", server.uri());
        // 没有包里的条目要读时不碰包：这个路径并不存在。
        let no_pack = ProbeSource::Local(Path::new("absent.mrpack"));

        let desired = desired_state(
            Vec::new(),
            &[("config/tool.dat", vec![broken.clone(), good], PE)],
        );
        let staging = staging_for(tmp.path(), &desired);
        let gates = petalfall
            .probe_pack_content(&desired, &keys_of(&desired), no_pack, &staging, None)
            .await
            .unwrap();
        assert_eq!(
            gates,
            HashMap::from([(PathKey::of("config/tool.dat"), GateRule::BinaryHeader)])
        );

        let desired = desired_state(Vec::new(), &[("config/tool.dat", vec![broken], PE)]);
        let err = petalfall
            .probe_pack_content(&desired, &keys_of(&desired), no_pack, &staging, None)
            .await
            .unwrap_err();
        assert!(is_unverified(&err), "{err:?}");
    }

    /// 远端读包里的条目时范围请求回 500：整次报 Unverified，不把读不到的条目当成没命中。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_range_read_of_a_pack_entry_stops_the_check() {
        let server = MockServer::start().await;
        serve(&server, "/pack.mrpack", &pack_bytes()).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let reader = petalfall
            .open_remote_pack(&format!("{}/pack.mrpack", server.uri()), Platform::Modrinth)
            .await
            .unwrap();
        let desired = desired_state(reader.overrides().unwrap(), &[]);
        let keys = [PathKey::of("config/sodium.json")];
        let staging = staging_for(tmp.path(), &desired);
        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/pack.mrpack"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let err = petalfall
            .probe_pack_content(
                &desired,
                &keys,
                ProbeSource::Remote(&reader),
                &staging,
                None,
            )
            .await
            .unwrap_err();
        assert!(is_unverified(&err), "{err:?}");
    }
}
