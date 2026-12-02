//! 暂存：把包与要放入的文件下进或解进实例 .petalfall/ 下的暂存区并校验，落地时只需同卷改名。
//!
//! 暂存区按目标版本分目录（见 [`StagingDir`]），里面已有且对得上的文件直接用：计划时下好的包、被取消的那一次已经
//! 下完的文件，下一次都不再重下。改写集合里的文件（options.txt 与三份模组默认设置）按导入的同一个函数改写后
//! 覆盖暂存那份，账本记的就是落盘后的字节。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use petalfall_download::DownloadTask;
use petalfall_modpack::OverrideEntry;
use sha1::{Digest, Sha1};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use super::error::SyncError;
use super::hash::{Checksum, ChecksumAlgo, FileMark, checksum_bytes, mark_bytes};
use super::model::{
    Action, DesiredFile, DesiredState, FileFetch, PackFile, PathKey, Plan, StagedFile, StagedSet,
    StagingDir,
};
use super::policy::strip_disabled;
use super::store::{SYNC_JOURNAL_FILE, SYNC_STAGING_DIR, meta_dir};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;
use crate::game_lang::{Rewritten, is_rewrite_target, rewrite_pack_bytes};

/// 暂存目录多久没动过算残留。再慢的一次更新也用不了这么久，不会删到正在用的目录。
const STALE_STAGING_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 进程内的暂存目录锁表，写法同模板目录锁。计划命令与更新任务共用同一份包：两边同时往一个目录里下载、解压
/// 或清理，会互相截断对方写了一半的文件。键是暂存目录的路径。
static STAGING_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn staging_lock(root: &Path) -> Arc<AsyncMutex<()>> {
    let mut table = STAGING_LOCKS
        .lock()
        .expect("锁表只在本函数里短暂持有，不会在持有时 panic");
    table
        .entry(root.to_owned())
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

async fn lock_staging(root: &Path) -> OwnedMutexGuard<()> {
    staging_lock(root).lock_owned().await
}

/// 一个要下载的远程文件。
struct RemoteFetch {
    key: PathKey,
    task: DownloadTask,
    /// 第一个地址下不成时依次换用的地址。
    fallbacks: Vec<String>,
    /// 清单里的 sha1（小写）与大小。
    sha1: String,
    size: u64,
    sha512: Option<String>,
}

/// 暂存区里一份覆盖文件读出来的样子：一遍读出 sha1 与 CRC32，大文件不必读两遍。
struct BlobFacts {
    sha1: String,
    crc32: u32,
    size: u64,
}

impl BlobFacts {
    fn matches(&self, entry: &OverrideEntry) -> bool {
        self.size == entry.size && self.crc32 == entry.crc32
    }
}

impl Petalfall {
    /// 下到 StagingDir::pack_path，核 sha1、大小、sha512；暂存区里已有且对得上就直接用。
    pub async fn stage_pack(
        &self,
        staging: &StagingDir,
        pack: &PackFile,
        events: Option<&EventSink>,
    ) -> Result<PathBuf> {
        let _guard = lock_staging(&staging.root).await;
        let dest = staging.pack_path();
        if pack_in_place(&dest, pack).await? {
            return Ok(dest);
        }
        emit(
            events,
            CoreEvent::stage(format!("下载整合包 {}", pack.file_name)),
        );
        let mut task = DownloadTask::new(pack.url.clone(), &dest).with_size(pack.size);
        if let Some(sha1) = &pack.sha1 {
            task = task.with_sha1(sha1.clone());
        }
        self.download_with_fallbacks(vec![(task, Vec::new())], events)
            .await?;
        let actual = petalfall_base::fs::sha512_hex(&dest).await?;
        if !actual.eq_ignore_ascii_case(&pack.sha512) {
            remove_if_present(&dest).await?;
            return Err(SyncError::PackHashMismatch {
                expected: pack.sha512.clone(),
                actual,
            }
            .into());
        }
        Ok(dest)
    }

    /// Add、Replace 的文件下进或解进暂存区并校验；改写集合里的文件按 rewrite_pack_bytes 改写后再算 mark 与 written。
    pub async fn stage_files(
        &self,
        staging: &StagingDir,
        pack_path: &Path,
        plan: &Plan,
        desired: &DesiredState,
        events: Option<&EventSink>,
    ) -> Result<StagedSet> {
        let _guard = lock_staging(&staging.root).await;
        let by_key: HashMap<&PathKey, &DesiredFile> =
            desired.files.iter().map(|file| (&file.key, file)).collect();
        let mut wanted: Vec<&DesiredFile> = Vec::new();
        let mut remote = Vec::new();
        let mut entries = Vec::new();
        for item in &plan.items {
            if !matches!(item.action, Action::Add | Action::Replace { .. }) {
                continue;
            }
            let file = *by_key
                .get(&item.key)
                .expect("计划里要放入的文件都取自同一份期望状态");
            let blob = staging.blob_path(&file.key);
            match &file.fetch {
                FileFetch::Remote { urls } => remote.push(remote_fetch(file, urls, blob)?),
                FileFetch::PackEntry(entry) => {
                    entries.push((file.key.clone(), entry.clone(), blob))
                }
            }
            wanted.push(file);
        }

        let mut staged: HashMap<PathKey, StagedFile> = HashMap::with_capacity(wanted.len());
        if !remote.is_empty() {
            emit(
                events,
                CoreEvent::stage(format!("下载 {} 个整合包文件", remote.len())),
            );
            let tasks = remote
                .iter()
                .map(|fetch| (fetch.task.clone(), fetch.fallbacks.clone()))
                .collect();
            self.download_with_fallbacks(tasks, events).await?;
            for fetch in remote {
                // 引擎按 sha1 与大小核过；平台另给的 sha512 更难伪造，落盘后再核一遍。
                if let Some(expected) = &fetch.sha512 {
                    verify_sha512(&fetch.task.dest, expected).await?;
                }
                staged.insert(
                    fetch.key,
                    StagedFile {
                        blob: fetch.task.dest,
                        mark: FileMark {
                            sha1: fetch.sha1.clone(),
                            size: fetch.size,
                        },
                        written: Checksum::sha1(&fetch.sha1),
                        sha1: Some(fetch.sha1),
                    },
                );
            }
        }

        if !entries.is_empty() {
            emit(
                events,
                CoreEvent::stage(format!("解压 {} 个覆盖文件", entries.len())),
            );
            let pack = pack_path.to_owned();
            let cancel = self.cancel_token().cloned();
            let extracted = tokio::task::spawn_blocking(move || {
                let is_cancelled = || cancel.as_ref().is_some_and(|t| t.is_cancelled());
                extract_checked(&pack, entries, &is_cancelled)
            })
            .await??;
            for (key, blob, facts) in extracted {
                let sha1 = wants_sha1(key.as_str()).then(|| facts.sha1.clone());
                staged.insert(
                    key,
                    StagedFile {
                        blob,
                        mark: FileMark {
                            sha1: facts.sha1,
                            size: facts.size,
                        },
                        written: Checksum::crc32(facts.crc32),
                        sha1,
                    },
                );
            }
        }

        let drop_language = self.config().follow_system_game_language;
        for file in wanted {
            if !is_rewrite_target(file.path.as_str()) {
                continue;
            }
            let staged_file = staged
                .get_mut(&file.key)
                .expect("上面两段为每个要放入的文件都记了一份暂存");
            rewrite_staged(file, staged_file, drop_language).await?;
        }
        Ok(StagedSet { files: staged })
    }

    /// 批量下载；失败的文件有备用地址就换下一个地址再下一轮。
    async fn download_with_fallbacks(
        &self,
        mut pending: Vec<(DownloadTask, Vec<String>)>,
        events: Option<&EventSink>,
    ) -> Result<()> {
        let pool = self.download_pool_reporting(events);
        loop {
            let tasks = pending.iter().map(|(task, _)| task.clone()).collect();
            let report = pool.download_all(tasks, None).await?;
            if report.failures.is_empty() {
                return Ok(());
            }
            let mut failed: HashMap<PathBuf, petalfall_download::Error> = report
                .failures
                .into_iter()
                .map(|failure| (failure.task.dest, failure.error))
                .collect();
            let mut retry = Vec::new();
            for (mut task, mut fallbacks) in pending {
                let Some(error) = failed.remove(&task.dest) else {
                    continue;
                };
                if fallbacks.is_empty() {
                    return Err(error.into());
                }
                tracing::warn!(url = %task.url, error = %error, "整合包文件下载失败，换备用地址");
                task.url = fallbacks.remove(0);
                retry.push((task, fallbacks));
            }
            pending = retry;
        }
    }
}

/// 删掉整个暂存目录，目录已经不在也算删掉了。应用日志还在时不能删：续做与撤回要从这里改名。
pub async fn discard_staging(staging: &StagingDir) -> Result<()> {
    let _guard = lock_staging(&staging.root).await;
    match tokio::fs::remove_dir_all(&staging.root).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(&staging.root, source)),
    }
}

/// 清掉 sync-staging 下超过 7 天没动过的目录。
///
/// 只是清残留，出错只记日志、不让调用它的流程失败。实例带着应用日志时一个都不清：续做与撤回要从日志记着的暂存区
/// 改名，那个目录再旧也还在用。正被计划或更新占着的目录跳过。
pub async fn sweep_stale_staging(version_dir: &Path, now: SystemTime) {
    let meta = meta_dir(version_dir);
    let journal = meta.join(SYNC_JOURNAL_FILE);
    match tokio::fs::symlink_metadata(&journal).await {
        Ok(_) => return,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(path = %journal.display(), error = %err, "判断不了有没有应用日志，这次不清暂存残留");
            return;
        }
    }
    let root = meta.join(SYNC_STAGING_DIR);
    let mut entries = match tokio::fs::read_dir(&root).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            tracing::warn!(dir = %root.display(), error = %err, "读不了暂存目录，这次不清残留");
            return;
        }
    };
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(dir = %root.display(), error = %err, "读不了暂存目录，这次不清残留");
                return;
            }
        };
        let dir = entry.path();
        // 不跟随链接：暂存区里只该有落樱自己建的目录，别的东西不归这里删。
        match entry.file_type().await {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => continue,
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "读不了暂存残留的类型，留着");
                continue;
            }
        }
        let stale = match entry.metadata().await.and_then(|meta| meta.modified()) {
            Ok(modified) => now
                .duration_since(modified)
                .is_ok_and(|age| age > STALE_STAGING_AGE),
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "读不了暂存残留的修改时间，留着");
                false
            }
        };
        if !stale {
            continue;
        }
        let Ok(_guard) = staging_lock(&dir).try_lock_owned() else {
            continue;
        };
        if let Err(err) = tokio::fs::remove_dir_all(&dir).await {
            tracing::warn!(dir = %dir.display(), error = %err, "清不掉暂存残留，留到下次");
        }
    }
}

/// 暂存区里的包与平台给的大小、sha512 都对得上。对不上的旧副本删掉，免得下载引擎只凭大小把它当成下完了。
async fn pack_in_place(dest: &Path, pack: &PackFile) -> Result<bool> {
    let meta = match tokio::fs::symlink_metadata(dest).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io_error(dest, source)),
    };
    if meta.is_file()
        && meta.len() == pack.size
        && petalfall_base::fs::sha512_hex(dest)
            .await?
            .eq_ignore_ascii_case(&pack.sha512)
    {
        return Ok(true);
    }
    remove_if_present(dest).await?;
    Ok(false)
}

fn remote_fetch(file: &DesiredFile, urls: &[String], blob: PathBuf) -> Result<RemoteFetch> {
    let Some((first, rest)) = urls.split_first() else {
        return Err(petalfall_modpack::Error::ManifestInvalid {
            document: "modrinth.index.json",
            reason: format!("{} 没有下载地址", file.path.as_str()),
        }
        .into());
    };
    let sha1 = match file.pack.algo() {
        Some(ChecksumAlgo::Sha1) => file.pack.as_str()["sha1:".len()..].to_owned(),
        _ => {
            return Err(SyncError::Unverified {
                what: "整合包文件的校验值".into(),
            }
            .into());
        }
    };
    Ok(RemoteFetch {
        key: file.key.clone(),
        task: DownloadTask::new(first.clone(), blob)
            .with_sha1(sha1.clone())
            .with_size(file.size),
        fallbacks: rest.to_vec(),
        sha1,
        size: file.size,
        sha512: file.sha512.clone(),
    })
}

async fn verify_sha512(path: &Path, expected: &str) -> Result<()> {
    let actual = petalfall_base::fs::sha512_hex(path).await?;
    if actual.eq_ignore_ascii_case(expected) {
        return Ok(());
    }
    tracing::warn!(path = %path.display(), expected, actual = %actual, "暂存的整合包文件与清单的 SHA-512 不符，已删掉");
    remove_if_present(path).await?;
    Err(petalfall_base::Error::HashMismatch {
        algorithm: "SHA-512",
        expected: expected.to_owned(),
        actual,
    }
    .into())
}

/// 把覆盖文件解到各自的暂存位置并核对 CRC32 与大小。已在且对得上的不重解；对不上的（上次被取消时解了一半、
/// 或上次改写过）删掉重解。
fn extract_checked(
    pack: &Path,
    entries: Vec<(PathKey, OverrideEntry, PathBuf)>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<(PathKey, PathBuf, BlobFacts)>> {
    let mut done = Vec::with_capacity(entries.len());
    let mut pending = Vec::new();
    for (key, entry, blob) in entries {
        if is_cancelled() {
            return Err(petalfall_modpack::Error::Cancelled.into());
        }
        match blob_facts(&blob)? {
            Some(facts) if facts.matches(&entry) => done.push((key, blob, facts)),
            Some(_) => {
                std::fs::remove_file(&blob).map_err(|source| io_error(&blob, source))?;
                pending.push((key, entry, blob));
            }
            None => pending.push((key, entry, blob)),
        }
    }
    if pending.is_empty() {
        return Ok(done);
    }
    let targets: Vec<(OverrideEntry, PathBuf)> = pending
        .iter()
        .map(|(_, entry, blob)| (entry.clone(), blob.clone()))
        .collect();
    petalfall_modpack::extract_entries_to(pack, &targets, is_cancelled)?;
    for (key, entry, blob) in pending {
        if is_cancelled() {
            return Err(petalfall_modpack::Error::Cancelled.into());
        }
        let facts = blob_facts(&blob)?.ok_or_else(|| {
            io_error(
                &blob,
                std::io::Error::new(std::io::ErrorKind::NotFound, "刚解出的文件不见了"),
            )
        })?;
        if !facts.matches(&entry) {
            std::fs::remove_file(&blob).map_err(|source| io_error(&blob, source))?;
            return Err(petalfall_base::Error::HashMismatch {
                algorithm: "CRC32",
                expected: format!("{:08x}（{} 字节）", entry.crc32, entry.size),
                actual: format!("{:08x}（{} 字节）", facts.crc32, facts.size),
            }
            .into());
        }
        done.push((key, blob, facts));
    }
    Ok(done)
}

/// 不存在为 None。分块读，不把几百 MB 的资源包整个读进内存。
fn blob_facts(path: &Path) -> Result<Option<BlobFacts>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    let mut sha1 = Sha1::new();
    let mut crc32 = crc32fast::Hasher::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|source| io_error(path, source))?;
        if read == 0 {
            break;
        }
        sha1.update(&buf[..read]);
        crc32.update(&buf[..read]);
        size += read as u64;
    }
    Ok(Some(BlobFacts {
        sha1: sha1.finalize().iter().map(|b| format!("{b:02x}")).collect(),
        crc32: crc32.finalize(),
        size,
    }))
}

/// 改写集合里的文件：按导入那两步的规则改写暂存那份，mark、written 与 sha1 跟着换成改写后的字节。
async fn rewrite_staged(
    file: &DesiredFile,
    staged: &mut StagedFile,
    drop_language: bool,
) -> Result<()> {
    let bytes = tokio::fs::read(&staged.blob)
        .await
        .map_err(|source| io_error(&staged.blob, source))?;
    let content = match rewrite_pack_bytes(file.path.as_str(), &bytes, drop_language) {
        Rewritten::Same => return Ok(()),
        Rewritten::Changed(content) => content,
        // 计划按期望状态里算好的改写结果把会被删掉的 options.txt 排成不放；走到这里说明两次改写的结果不同
        // （比如中途改了语言设置），照着旧计划落地账本就会记错。
        Rewritten::Removed => {
            return Err(SyncError::Unverified {
                what: "改写后的设置文件".into(),
            }
            .into());
        }
    };
    tokio::fs::write(&staged.blob, &content)
        .await
        .map_err(|source| io_error(&staged.blob, source))?;
    let algo = match file.fetch {
        FileFetch::Remote { .. } => ChecksumAlgo::Sha1,
        FileFetch::PackEntry(_) => ChecksumAlgo::Crc32,
    };
    staged.mark = mark_bytes(&content);
    staged.written = checksum_bytes(&content, algo);
    if staged.sha1.is_some() {
        staged.sha1 = Some(staged.mark.sha1.clone());
    }
    Ok(())
}

/// 覆盖文件里的 .jar 与 .zip（含停用名）另记 sha1：Mod 与资源包按它反查平台。
fn wants_sha1(key: &str) -> bool {
    let name = strip_disabled(key);
    name.ends_with(".jar") || name.ends_with(".zip")
}

async fn remove_if_present(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use petalfall_modpack::SafeRelativePath;
    use petalfall_modplatform::Platform;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::pack_sync::hash::{checksum_file, mark_file};
    use crate::pack_sync::model::{Binding, LineChange, PlanItem, StashClass, VersionRef};
    use crate::pack_sync::policy::policy_for;
    use crate::pack_sync::store::{
        Established, FileOrigin, HashSource, Lenient, PackRecord, Provenance, SYNC_STATE_FORMAT,
        SyncState,
    };

    fn facade(root: &Path, config: PetalfallConfig) -> Petalfall {
        Petalfall::for_test(config, root.join("data"), root.join("mc"))
    }

    fn version_dir(root: &Path) -> PathBuf {
        root.join("mc").join("versions").join("Pack")
    }

    fn hex(bytes: &[u8], algo: ChecksumAlgo) -> String {
        let checksum = checksum_bytes(bytes, algo);
        checksum.as_str().split_once(':').unwrap().1.to_owned()
    }

    fn pack_file(url: String, bytes: &[u8]) -> PackFile {
        PackFile {
            url,
            file_name: "测试包-2.mrpack".into(),
            sha1: Some(hex(bytes, ChecksumAlgo::Sha1)),
            sha512: hex(bytes, ChecksumAlgo::Sha512),
            size: bytes.len() as u64,
        }
    }

    fn remote(path: &str, bytes: &[u8], urls: Vec<String>) -> DesiredFile {
        DesiredFile {
            key: PathKey::of(path),
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Remote,
            policy: policy_for(path),
            pack: Checksum::sha1(&hex(bytes, ChecksumAlgo::Sha1)),
            size: bytes.len() as u64,
            sha512: Some(hex(bytes, ChecksumAlgo::Sha512)),
            fetch: FileFetch::Remote { urls },
            optional: false,
            rewrite: None,
        }
    }

    fn overridden(entry: &OverrideEntry) -> DesiredFile {
        let path = entry.path.as_str();
        DesiredFile {
            key: PathKey::of(path),
            path: entry.path.clone(),
            origin: FileOrigin::Override,
            policy: policy_for(path),
            pack: Checksum::crc32(entry.crc32),
            size: entry.size,
            sha512: None,
            fetch: FileFetch::PackEntry(entry.clone()),
            optional: false,
            rewrite: None,
        }
    }

    fn desired(files: Vec<DesiredFile>) -> DesiredState {
        DesiredState {
            binding: Binding {
                platform: Platform::Modrinth,
                project_id: "proj".into(),
            },
            version: VersionRef {
                version_id: "v2".into(),
                version_number: None,
                name: None,
                published_at: None,
            },
            pack: PackFile {
                url: String::new(),
                file_name: "测试包-2.mrpack".into(),
                sha1: None,
                sha512: "0123abcd".repeat(16),
                size: 0,
            },
            name: "测试包".into(),
            minecraft: "1.21.1".into(),
            loader: None,
            recommended_ram_mb: None,
            remote_files: files
                .iter()
                .filter(|f| f.origin == FileOrigin::Remote)
                .count(),
            override_files: files
                .iter()
                .filter(|f| f.origin == FileOrigin::Override)
                .count(),
            files,
        }
    }

    fn empty_ledger() -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 0,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("proj".into()),
                version: None,
                sha512: None,
                size: None,
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.21.1".into(),
                loader: None,
                extra: Default::default(),
            },
            files: Vec::new(),
            extra: Default::default(),
        }
    }

    /// 期望状态里每个文件一个条目，动作由 `action` 定。
    fn plan(desired: &DesiredState, action: impl Fn(&DesiredFile) -> Action) -> Plan {
        Plan {
            from: None,
            target: desired.version.clone(),
            target_key: desired.key(),
            line_change: LineChange::Same,
            items: desired
                .files
                .iter()
                .map(|file| PlanItem {
                    key: file.key.clone(),
                    path: file.path.as_str().to_owned(),
                    action: action(file),
                    policy: file.policy,
                    origin: file.origin,
                    provenance: Provenance::Unknown,
                    project_id: None,
                    title: None,
                    as_disabled: false,
                    expect: Some(file.pack.clone()),
                    size: file.size,
                    notes: Vec::new(),
                })
                .collect(),
            unchanged: 0,
            tracked_before: 0,
            download_bytes: 0,
            ledger_after: empty_ledger(),
            backfill: None,
        }
    }

    /// 写一个只有覆盖文件的 .mrpack，返回读包列出的覆盖文件。
    fn write_pack(dest: &Path, entries: &[(&str, &[u8])]) -> Vec<OverrideEntry> {
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("modrinth.index.json", options).unwrap();
        writer
            .write_all(
                serde_json::json!({
                    "formatVersion": 1, "game": "minecraft", "versionId": "2", "name": "测试包",
                    "files": [], "dependencies": { "minecraft": "1.21.1" }
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
        petalfall_modpack::read_pack(dest).unwrap().overrides
    }

    async fn serve(server: &MockServer, route: &str, bytes: &[u8], times: u64) {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
            .expect(times)
            .mount(server)
            .await;
    }

    fn staged_of<'a>(set: &'a StagedSet, path: &str) -> &'a StagedFile {
        set.files
            .get(&PathKey::of(path))
            .unwrap_or_else(|| panic!("{path} 应在暂存里"))
    }

    #[tokio::test]
    async fn the_pack_is_checked_against_sha512_and_reused_on_the_second_call() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 pretend this is a modpack".to_vec();
        serve(&server, "/pack.mrpack", &bytes, 1).await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &desired(Vec::new()));
        let pack = pack_file(format!("{}/pack.mrpack", server.uri()), &bytes);

        let first = petalfall.stage_pack(&staging, &pack, None).await.unwrap();
        assert_eq!(first, staging.pack_path());
        assert_eq!(std::fs::read(&first).unwrap(), bytes);
        // 第二次直接用暂存区里的那份：mock 只许被请求一次。
        let second = petalfall.stage_pack(&staging, &pack, None).await.unwrap();
        assert_eq!(second, first);
        assert_eq!(std::fs::read(&second).unwrap(), bytes);
    }

    #[tokio::test]
    async fn a_pack_whose_sha512_differs_is_deleted() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 swapped after publishing".to_vec();
        serve(&server, "/pack.mrpack", &bytes, 1).await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &desired(Vec::new()));
        let mut pack = pack_file(format!("{}/pack.mrpack", server.uri()), &bytes);
        pack.sha512 = "ab".repeat(64);

        let err = petalfall
            .stage_pack(&staging, &pack, None)
            .await
            .unwrap_err();
        match err {
            CoreError::PackSync(SyncError::PackHashMismatch { expected, actual }) => {
                assert_eq!(expected, "ab".repeat(64));
                assert_eq!(actual, hex(&bytes, ChecksumAlgo::Sha512));
            }
            other => panic!("应报包校验值不符，实际：{other:?}"),
        }
        assert!(!staging.pack_path().exists(), "对不上的包要删掉");
    }

    #[tokio::test]
    async fn a_stale_pack_copy_is_replaced() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 the real pack".to_vec();
        serve(&server, "/pack.mrpack", &bytes, 1).await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &desired(Vec::new()));
        let mut pack = pack_file(format!("{}/pack.mrpack", server.uri()), &bytes);
        // 没有 sha1 时下载引擎只凭大小认「已下完」：同样大小的旧副本必须先删掉。
        pack.sha1 = None;
        std::fs::create_dir_all(&staging.root).unwrap();
        std::fs::write(staging.pack_path(), vec![b'x'; bytes.len()]).unwrap();

        let staged = petalfall.stage_pack(&staging, &pack, None).await.unwrap();
        assert_eq!(std::fs::read(staged).unwrap(), bytes);
    }

    #[tokio::test]
    async fn remote_files_fall_back_to_the_next_url_and_are_not_downloaded_twice() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let jar = b"PK\x03\x04 sodium".to_vec();
        Mock::given(method("GET"))
            .and(path("/gone.jar"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        serve(&server, "/sodium.jar", &jar, 1).await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let want = desired(vec![
            remote(
                "mods/sodium.jar",
                &jar,
                vec![
                    format!("{}/gone.jar", server.uri()),
                    format!("{}/sodium.jar", server.uri()),
                ],
            ),
            // 不是 Add、Replace 的不进暂存：地址没人应答，下了就会失败。
            remote(
                "mods/kept.jar",
                b"kept",
                vec!["http://127.0.0.1:9/kept.jar".into()],
            ),
        ]);
        let plan = plan(&want, |file| {
            if file.path.as_str() == "mods/kept.jar" {
                Action::Keep
            } else {
                Action::Add
            }
        });
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);
        let pack_path = staging.pack_path();

        for _ in 0..2 {
            let set = petalfall
                .stage_files(&staging, &pack_path, &plan, &want, None)
                .await
                .unwrap();
            assert_eq!(set.files.len(), 1);
            let staged = staged_of(&set, "mods/sodium.jar");
            let sha1 = hex(&jar, ChecksumAlgo::Sha1);
            assert_eq!(
                staged,
                &StagedFile {
                    blob: staging.blob_path(&PathKey::of("mods/sodium.jar")),
                    mark: mark_bytes(&jar),
                    written: Checksum::sha1(&sha1),
                    sha1: Some(sha1),
                }
            );
            assert_eq!(std::fs::read(&staged.blob).unwrap(), jar);
        }
    }

    #[tokio::test]
    async fn a_remote_file_whose_sha512_differs_is_deleted() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let jar = b"PK\x03\x04 lithium".to_vec();
        serve(&server, "/lithium.jar", &jar, 1).await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let mut file = remote(
            "mods/lithium.jar",
            &jar,
            vec![format!("{}/lithium.jar", server.uri())],
        );
        file.sha512 = Some("cd".repeat(64));
        let want = desired(vec![file]);
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);

        let err = petalfall
            .stage_files(
                &staging,
                &staging.pack_path(),
                &plan(&want, |_| Action::Add),
                &want,
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Base(petalfall_base::Error::HashMismatch { algorithm: "SHA-512", expected, actual })
                    if *expected == "cd".repeat(64) && *actual == hex(&jar, ChecksumAlgo::Sha512)
            ),
            "实际：{err:?}"
        );
        assert!(!staging.blob_path(&PathKey::of("mods/lithium.jar")).exists());
    }

    #[tokio::test]
    async fn override_entries_are_extracted_checked_and_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let jar: &[u8] = b"PK\x03\x04 bundled mod";
        let config: &[u8] = b"{\"fog\": false}";
        let built = tmp.path().join("built").join("pack.mrpack");
        let entries = write_pack(
            &built,
            &[
                ("overrides/mods/Bundled.jar.disabled", jar),
                ("overrides/config/fog.json", config),
            ],
        );
        let want = desired(entries.iter().map(overridden).collect());
        let plan = plan(&want, |_| Action::Replace {
            stash: StashClass::Pack,
        });
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);

        let set = petalfall
            .stage_files(&staging, &built, &plan, &want, None)
            .await
            .unwrap();
        let staged_jar = staged_of(&set, "mods/Bundled.jar.disabled");
        assert_eq!(std::fs::read(&staged_jar.blob).unwrap(), jar);
        assert_eq!(staged_jar.mark, mark_bytes(jar));
        assert_eq!(staged_jar.written, checksum_bytes(jar, ChecksumAlgo::Crc32));
        assert_eq!(
            staged_jar.sha1,
            Some(hex(jar, ChecksumAlgo::Sha1)),
            "覆盖文件里的 jar 另记 sha1"
        );
        let staged_config = staged_of(&set, "config/fog.json");
        assert_eq!(
            staged_config.written,
            checksum_bytes(config, ChecksumAlgo::Crc32)
        );
        assert_eq!(staged_config.mark, mark_bytes(config));
        assert_eq!(staged_config.sha1, None);

        // 暂存的都对得上时不再打开包：包没了也照样交出同一份结果。
        std::fs::remove_file(&built).unwrap();
        let again = petalfall
            .stage_files(&staging, &built, &plan, &want, None)
            .await
            .unwrap();
        assert_eq!(again, set);

        // 解了一半的（上次被取消）删掉重解。
        write_pack(
            &built,
            &[
                ("overrides/mods/Bundled.jar.disabled", jar),
                ("overrides/config/fog.json", config),
            ],
        );
        std::fs::write(&staged_config.blob, b"{\"fo").unwrap();
        let repaired = petalfall
            .stage_files(&staging, &built, &plan, &want, None)
            .await
            .unwrap();
        assert_eq!(repaired, set);
        assert_eq!(std::fs::read(&staged_config.blob).unwrap(), config);
    }

    /// 改写集合里的文件：暂存那份的字节、mark 与 written 要与导入走完那两步后盘上的一模一样。
    #[tokio::test]
    async fn rewritten_settings_match_what_an_import_leaves_on_disk() {
        let options: &[u8] = b"version:3953\nlang:en_us\nfov:90\n";
        let defaults: &[u8] = b"lang:en_us\r\nguiScale:2\r\n";
        let untouched: &[u8] = b"lang:en_us\n";
        for follow in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let config = PetalfallConfig {
                follow_system_game_language: follow,
                ..PetalfallConfig::default()
            };
            let petalfall = facade(tmp.path(), config);
            let built = tmp.path().join("built").join("pack.mrpack");
            let entries = write_pack(
                &built,
                &[
                    ("overrides/options.txt", options),
                    ("overrides/config/yosbr/options.txt", defaults),
                    ("overrides/config/other/options.txt", untouched),
                ],
            );
            let want = desired(entries.iter().map(overridden).collect());
            let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);
            let set = petalfall
                .stage_files(&staging, &built, &plan(&want, |_| Action::Add), &want, None)
                .await
                .unwrap();

            // 导入的做法：解出覆盖文件，开关开着时去默认语言行，再删空 options.txt。
            let imported = tmp.path().join("imported");
            petalfall_modpack::extract_overrides(&built, &entries, &imported, &|| false).unwrap();
            if follow {
                crate::game_lang::drop_pack_default_language(&imported)
                    .await
                    .unwrap();
            }
            assert!(
                !crate::game_lang::remove_blank_options_file(&imported)
                    .await
                    .unwrap()
            );
            for relative in [
                "options.txt",
                "config/yosbr/options.txt",
                "config/other/options.txt",
            ] {
                let on_disk = imported.join(relative);
                let staged = staged_of(&set, relative);
                assert_eq!(
                    std::fs::read(&staged.blob).unwrap(),
                    std::fs::read(&on_disk).unwrap(),
                    "{relative}（跟随系统语言：{follow}）"
                );
                assert_eq!(
                    staged.written,
                    checksum_file(&on_disk, ChecksumAlgo::Crc32).await.unwrap(),
                    "{relative}"
                );
                assert_eq!(
                    Some(staged.mark.clone()),
                    mark_file(&on_disk).await.unwrap()
                );
            }
            let staged_options = std::fs::read(&staged_of(&set, "options.txt").blob).unwrap();
            if follow {
                assert_eq!(staged_options, b"version:3953\nfov:90\n");
            } else {
                assert_eq!(staged_options, options);
            }
            // 不在改写集合里的同名文件原样留着。
            assert_eq!(
                std::fs::read(&staged_of(&set, "config/other/options.txt").blob).unwrap(),
                untouched
            );
        }
    }

    #[tokio::test]
    async fn options_that_rewrite_to_nothing_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let built = tmp.path().join("built").join("pack.mrpack");
        let entries = write_pack(&built, &[("overrides/options.txt", b"lang:en_us\n")]);
        let want = desired(entries.iter().map(overridden).collect());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);
        let err = petalfall
            .stage_files(&staging, &built, &plan(&want, |_| Action::Add), &want, None)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::PackSync(SyncError::Unverified { what }) if what == "改写后的设置文件"),
            "实际：{err:?}"
        );
    }

    #[tokio::test]
    async fn cancelling_keeps_what_was_already_staged_for_the_next_run() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let a: &[u8] = b"PK\x03\x04 first";
        let b: &[u8] = b"PK\x03\x04 second";
        // 三次调用合起来每个文件只下一次。
        serve(&server, "/a.jar", a, 1).await;
        serve(&server, "/b.jar", b, 1).await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let file_a = remote("mods/a.jar", a, vec![format!("{}/a.jar", server.uri())]);
        let file_b = remote("mods/b.jar", b, vec![format!("{}/b.jar", server.uri())]);
        let only_a = desired(vec![file_a.clone()]);
        let both = desired(vec![file_a, file_b]);
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &both);
        assert_eq!(
            staging,
            StagingDir::for_target(&version_dir(tmp.path()), &only_a)
        );
        petalfall
            .stage_files(
                &staging,
                &staging.pack_path(),
                &plan(&only_a, |_| Action::Add),
                &only_a,
                None,
            )
            .await
            .unwrap();

        let token = crate::CancellationToken::new();
        token.cancel();
        let cancelled = facade(tmp.path(), PetalfallConfig::default()).with_cancel(token);
        let err = cancelled
            .stage_files(
                &staging,
                &staging.pack_path(),
                &plan(&both, |_| Action::Add),
                &both,
                None,
            )
            .await
            .unwrap_err();
        assert!(err.is_cancelled(), "实际：{err:?}");
        let blob_a = staging.blob_path(&PathKey::of("mods/a.jar"));
        assert_eq!(std::fs::read(&blob_a).unwrap(), a, "取消后已下好的留着");

        let set = petalfall
            .stage_files(
                &staging,
                &staging.pack_path(),
                &plan(&both, |_| Action::Add),
                &both,
                None,
            )
            .await
            .unwrap();
        assert_eq!(set.files.len(), 2);
        assert_eq!(
            std::fs::read(&staged_of(&set, "mods/b.jar").blob).unwrap(),
            b
        );
    }

    #[tokio::test]
    async fn discarding_removes_the_whole_directory_and_tolerates_its_absence() {
        let tmp = tempfile::tempdir().unwrap();
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &desired(Vec::new()));
        std::fs::create_dir_all(staging.root.join("files")).unwrap();
        std::fs::write(staging.pack_path(), b"pack").unwrap();
        std::fs::write(staging.root.join("files").join("x.bin"), b"x").unwrap();

        discard_staging(&staging).await.unwrap();
        assert!(!staging.root.exists());
        discard_staging(&staging).await.unwrap();
    }

    #[tokio::test]
    async fn sweeping_clears_old_directories_unless_a_journal_or_a_run_holds_them() {
        let tmp = tempfile::tempdir().unwrap();
        let version_dir = version_dir(tmp.path());
        // 暂存目录还不存在时什么都不做。
        sweep_stale_staging(&version_dir, SystemTime::now()).await;

        let root = meta_dir(&version_dir).join(SYNC_STAGING_DIR);
        let old = root.join("v1-0123abcd");
        std::fs::create_dir_all(old.join("files")).unwrap();
        std::fs::write(old.join("pack.mrpack"), b"pack").unwrap();
        std::fs::write(root.join("stray.txt"), b"not ours").unwrap();
        let later = SystemTime::now() + STALE_STAGING_AGE + Duration::from_secs(60);

        sweep_stale_staging(&version_dir, SystemTime::now()).await;
        assert!(old.is_dir(), "没过期的留着");

        let journal = meta_dir(&version_dir).join(SYNC_JOURNAL_FILE);
        std::fs::write(&journal, b"{}").unwrap();
        sweep_stale_staging(&version_dir, later).await;
        assert!(old.is_dir(), "有应用日志时一个都不清");
        std::fs::remove_file(&journal).unwrap();

        let guard = lock_staging(&old).await;
        sweep_stale_staging(&version_dir, later).await;
        assert!(old.is_dir(), "正被占着的跳过");
        drop(guard);

        sweep_stale_staging(&version_dir, later).await;
        assert!(!old.exists());
        assert!(root.join("stray.txt").is_file(), "不是目录的不归这里删");
    }
}
