//! 暂存：把包与要放入的文件下进或解进实例 .petalfall/ 下的暂存区并校验，落地时只需同卷改名。
//!
//! 暂存区按目标版本分目录（见 [`StagingDir`]），里面已有且对得上的文件直接用：计划时下好的包、被取消的那一次已经
//! 下完的文件，下一次都不再重下。改写集合里的文件（options.txt 与三份模组默认设置）按导入的同一个函数改写后
//! 覆盖暂存那份，账本记的就是落盘后的字节。

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use petalfall_base::net_guard::HostPolicy;
use petalfall_download::{CredentialScope, DownloadTask};
use petalfall_modpack::OverrideEntry;
use petalfall_modpack::sync_manifest::SyncManifestError;
use sha1::{Digest, Sha1};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use super::error::SyncError;
use super::hash::{
    Checksum, ChecksumAlgo, FileMark, checksum_bytes, checksum_file, mark_bytes, mark_file,
};
use super::model::{
    Action, DesiredFile, DesiredState, FileFetch, PackFile, PathKey, Plan, StagedFile, StagedSet,
    StagingDir,
};
use super::policy::strip_disabled;
use super::store::{SYNC_JOURNAL_FILE, SYNC_STAGING_DIR, meta_dir};
use crate::blocked::{BlockedFile, ClaimedCopy, place_claimed};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;
use crate::game_lang::{Rewritten, is_rewrite_target, rewrite_pack_bytes};
use crate::modpack::RemoteDownload;
use crate::pack_fetch_curseforge::CfFetchItem;
use crate::pack_retry::KeptFile;
use crate::pack_signed::SignedSyncError;
use crate::resources::is_safe_platform_file_name;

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

/// 一个经受控路由下载的自托管签名整合包文件（SHA-256 + 主机策略 + 声明大小硬截断）。
struct GuardedFetch {
    key: PathKey,
    task: DownloadTask,
    fallbacks: Vec<String>,
    sha256: String,
    sha1: Option<String>,
    size: u64,
}

/// 暂存区里校验通过的整合包本体及其本地算出的 SHA-512 与大小。
///
/// 平台未给出包文件 SHA-512（如 CurseForge）时，落地暂存区后本地算出这份值供写入归属账本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedPack {
    pub path: PathBuf,
    pub sha512: String,
    pub size: u64,
}

/// 一个要通过 CurseForge 规划的远程文件。
struct CurseForgeFetch {
    key: PathKey,
    item: CfFetchItem,
    sha1: Option<String>,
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
    ///
    /// CurseForge 整合包本体无远端 sha512 时按 sha1 校验并在本地算出 sha512；受限包本体已按 SHA-1
    /// 认领时从认领暂存位复制进暂存区，不直写实例目录。
    pub async fn stage_pack(
        &self,
        staging: &StagingDir,
        pack: &PackFile,
        events: Option<&EventSink>,
    ) -> Result<PathBuf> {
        self.stage_pack_verified(staging, pack, events)
            .await
            .map(|staged| staged.path)
    }

    /// 同 [`Petalfall::stage_pack`]，额外返回本地算出的包文件 SHA-512 与实际大小，供无远端 SHA-512
    /// 的平台（如 CurseForge）落地后补写归属账本。
    pub async fn stage_pack_verified(
        &self,
        staging: &StagingDir,
        pack: &PackFile,
        events: Option<&EventSink>,
    ) -> Result<StagedPack> {
        let _guard = lock_staging(&staging.root).await;
        let dest = staging.pack_path();
        if let Some(existing) = pack_in_place(&dest, pack).await? {
            return Ok(existing);
        }
        let url = pack.url.trim();
        if is_http_url(url) {
            emit(
                events,
                CoreEvent::stage(format!("下载整合包 {}", pack.file_name)),
            );
            let mut task = DownloadTask::new(url.to_owned(), &dest);
            if pack.size > 0 {
                task = task.with_size(pack.size);
            }
            if let Some(sha1) = non_empty(pack.sha1.as_deref()) {
                task = task.with_sha1(sha1.to_ascii_lowercase());
            }
            if pack.send_cdn_credential
                && let Some(credential) = self.pack_cdn_credential(url)?
            {
                task = task.with_credential(credential);
            }
            self.download_remote(
                vec![RemoteDownload {
                    task,
                    fallbacks: Vec::new(),
                }],
                events,
            )
            .await?;
        } else {
            let claimed_src = self.resolve_claimed_pack(staging, pack).await?;
            emit(
                events,
                CoreEvent::stage(format!("使用手动下载的整合包 {}", pack.file_name)),
            );
            place_claimed(&[ClaimedCopy {
                staged: claimed_src,
                dest: dest.clone(),
            }])
            .await?;
        }
        verify_and_hash_staged_pack(&dest, pack).await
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
        let mut guarded = Vec::new();
        let mut curseforge = Vec::new();
        let mut entries = Vec::new();
        let mut staged: HashMap<PathKey, StagedFile> = HashMap::new();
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
                FileFetch::Guarded {
                    urls,
                    sha256,
                    sha1,
                    host_policy,
                    ..
                } => guarded.push(guarded_fetch(
                    file,
                    urls,
                    sha256,
                    sha1.as_deref(),
                    host_policy,
                    blob,
                )?),
                FileFetch::CurseForge {
                    project_id,
                    file_id,
                    file_name,
                    sub,
                    download_url,
                } => {
                    let sha1 = file
                        .pack
                        .as_str()
                        .strip_prefix("sha1:")
                        .and_then(|hex| non_empty(Some(hex)))
                        .map(str::to_ascii_lowercase);
                    if let Some(existing) = staged_cf_in_place(
                        &blob,
                        sha1.as_deref(),
                        file.size,
                        file.sha512.as_deref(),
                    )
                    .await?
                    {
                        staged.insert(file.key.clone(), existing);
                    } else {
                        curseforge.push(CurseForgeFetch {
                            key: file.key.clone(),
                            item: CfFetchItem {
                                project_id: *project_id,
                                file_id: *file_id,
                                file_name: file_name.clone(),
                                sub,
                                dest: blob,
                                sha1: sha1.clone(),
                                size: (file.size > 0).then_some(file.size),
                                download_url: download_url.clone(),
                            },
                            sha1,
                            size: file.size,
                            sha512: file.sha512.clone(),
                        });
                    }
                }
                FileFetch::PackEntry(entry) => {
                    entries.push((file.key.clone(), entry.clone(), blob))
                }
            }
            wanted.push(file);
        }

        staged.reserve(wanted.len().saturating_sub(staged.len()));
        if !remote.is_empty() {
            emit(
                events,
                CoreEvent::stage(format!("下载 {} 个整合包文件", remote.len())),
            );
            let downloads = remote
                .iter()
                .map(|fetch| RemoteDownload {
                    task: fetch.task.clone(),
                    fallbacks: fetch.fallbacks.clone(),
                })
                .collect();
            self.download_remote(downloads, events).await?;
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

        if !guarded.is_empty() {
            emit(
                events,
                CoreEvent::stage(format!("下载 {} 个整合包文件", guarded.len())),
            );
            let downloads = guarded
                .iter()
                .map(|fetch| RemoteDownload {
                    task: fetch.task.clone(),
                    fallbacks: fetch.fallbacks.clone(),
                })
                .collect();
            self.download_remote(downloads, events)
                .await
                .map_err(|err| match &err {
                    CoreError::Download(dl_err) => {
                        if let petalfall_download::Error::HostRefused { reason, .. } =
                            crate::pack_signed::fetch::root_download_error(dl_err)
                        {
                            SignedSyncError::HostRefused(reason.to_string()).into()
                        } else {
                            err
                        }
                    }
                    _ => err,
                })?;
            for fetch in guarded {
                let mark = match fetch.sha1 {
                    Some(sha1) => FileMark {
                        sha1,
                        size: fetch.size,
                    },
                    None => mark_file(&fetch.task.dest).await?.ok_or_else(|| {
                        io_error(
                            &fetch.task.dest,
                            std::io::Error::new(
                                std::io::ErrorKind::NotFound,
                                "暂存的签名整合包文件不见了",
                            ),
                        )
                    })?,
                };
                let sha1 = mark.sha1.clone();
                staged.insert(
                    fetch.key,
                    StagedFile {
                        blob: fetch.task.dest,
                        mark,
                        written: Checksum::sha256(&fetch.sha256),
                        sha1: Some(sha1),
                    },
                );
            }
        }

        if !curseforge.is_empty() {
            let covered: HashSet<String> = desired
                .files
                .iter()
                .filter(|file| matches!(file.fetch, FileFetch::PackEntry(_)))
                .map(|file| file.key.as_str().to_owned())
                .collect();
            let cf_items: Vec<CfFetchItem> =
                curseforge.iter().map(|fetch| fetch.item.clone()).collect();
            let client = self.curseforge_client()?;
            let cf_plan = self
                .curseforge_fetch_plan(&client, &cf_items, &covered)
                .await?;
            let downloaded_dests: HashSet<PathBuf> = cf_plan
                .downloads
                .iter()
                .map(|task| task.dest.clone())
                .collect();
            let claimed_dests: HashSet<PathBuf> = cf_plan
                .claimed
                .iter()
                .map(|copy| copy.dest.clone())
                .collect();

            if !cf_plan.claimed.is_empty() {
                if self.is_cancelled() {
                    return Err(petalfall_modpack::Error::Cancelled.into());
                }
                emit(
                    events,
                    CoreEvent::stage(format!("放入 {} 个手动下载的文件", cf_plan.claimed.len())),
                );
                place_claimed(&cf_plan.claimed).await?;
            }
            if !cf_plan.downloads.is_empty() {
                emit(
                    events,
                    CoreEvent::stage(format!("下载 {} 个整合包文件", cf_plan.downloads.len())),
                );
                let downloads = cf_plan
                    .downloads
                    .into_iter()
                    .map(|task| RemoteDownload {
                        task,
                        fallbacks: Vec::new(),
                    })
                    .collect();
                self.download_remote(downloads, events).await?;
            }
            for fetch in curseforge {
                let dest = fetch.item.dest;
                let was_downloaded = downloaded_dests.contains(&dest);
                let was_claimed = claimed_dests.contains(&dest);
                if !was_downloaded && !was_claimed {
                    continue;
                }
                if let Some(expected) = &fetch.sha512 {
                    verify_sha512(&dest, expected).await?;
                }
                let (sha1, size) = match fetch.sha1 {
                    Some(sha1) if was_downloaded && fetch.size > 0 => (sha1, fetch.size),
                    Some(sha1) => {
                        let meta = tokio::fs::metadata(&dest)
                            .await
                            .map_err(|source| io_error(&dest, source))?;
                        (sha1, meta.len())
                    }
                    None => {
                        let mark = mark_file(&dest).await?.ok_or_else(|| {
                            io_error(
                                &dest,
                                std::io::Error::new(
                                    std::io::ErrorKind::NotFound,
                                    "暂存的 CurseForge 文件不见了",
                                ),
                            )
                        })?;
                        (mark.sha1, mark.size)
                    }
                };
                staged.insert(
                    fetch.key,
                    StagedFile {
                        blob: dest,
                        mark: FileMark {
                            sha1: sha1.clone(),
                            size,
                        },
                        written: Checksum::sha1(&sha1),
                        sha1: Some(sha1),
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
            if matches!(file.fetch, FileFetch::Guarded { .. })
                || !is_rewrite_target(file.path.as_str())
            {
                continue;
            }
            if let Some(staged_file) = staged.get_mut(&file.key) {
                rewrite_staged(file, staged_file, drop_language).await?;
            }
        }
        Ok(StagedSet { files: staged })
    }

    /// 整合包本体指向 CurseForge CDN 时尽力挂下载凭据；未配置 key 时记日志后继续无凭据尝试，
    /// 以兼容不挂凭据的直连或推导地址。
    fn pack_cdn_credential(
        &self,
        url: &str,
    ) -> Result<Option<petalfall_download::DownloadCredential>> {
        let scope = self.staging_curseforge_cdn_scope();
        let on_cdn = reqwest::Url::parse(url).is_ok_and(|parsed| scope.allows(&parsed));
        if !on_cdn {
            return Ok(None);
        }
        match self.curseforge_client() {
            Ok(client) => Ok(Some(self.curseforge_credential(&client)?)),
            Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing)) => {
                tracing::warn!("整合包地址落在 CurseForge CDN 但未配置密钥，改以无凭据方式下载");
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    fn staging_curseforge_cdn_scope(&self) -> CredentialScope {
        #[cfg(test)]
        if let Some(scope) = self.injected_curseforge_cdn_scope() {
            return scope.clone();
        }
        CredentialScope::curseforge_cdn()
    }

    /// 解析受限整合包本体的认领副本：仅接受带 SHA-1 或 SHA-512 校验且位于认领暂存位目录内的文件，
    /// 绝不退回 32 位指纹，也不允许通过任意本地路径读取认领目录之外的文件。
    async fn resolve_claimed_pack(&self, staging: &StagingDir, pack: &PackFile) -> Result<PathBuf> {
        let unverified = || SyncError::Unverified {
            what: "手动下载的整合包".into(),
        };
        let expected_sha1 = non_empty(pack.sha1.as_deref());
        let expected_sha512 = non_empty(pack.sha512.as_deref());
        if expected_sha1.is_none() && expected_sha512.is_none() {
            return Err(unverified().into());
        }

        let raw_url = pack.url.trim();
        let candidate = if raw_url.is_empty() {
            if !is_safe_platform_file_name(&pack.file_name) {
                return Err(unverified().into());
            }
            let file_id = staging_file_id(&staging.root).ok_or_else(unverified)?;
            if let Some(sha1) = expected_sha1 {
                let probe = BlockedFile {
                    project_id: 0,
                    file_id,
                    file_name: pack.file_name.clone(),
                    web_url: String::new(),
                    destination: pack.file_name.clone(),
                    sha1: Some(sha1.to_ascii_lowercase()),
                    fingerprint: 0,
                    size: (pack.size > 0).then_some(pack.size),
                };
                self.claimed_copy(&probe).await?.ok_or_else(unverified)?
            } else {
                let slot = self
                    .blocked_claims_dir()
                    .join(format!("curseforge-{file_id}"))
                    .join(&pack.file_name);
                match tokio::fs::metadata(&slot).await {
                    Ok(meta) if meta.is_file() => slot,
                    _ => return Err(unverified().into()),
                }
            }
        } else {
            let path = local_claim_path(raw_url).ok_or_else(unverified)?;
            let claims_root = tokio::fs::canonicalize(self.blocked_claims_dir())
                .await
                .map_err(|_| CoreError::from(unverified()))?;
            let resolved = tokio::fs::canonicalize(&path)
                .await
                .map_err(|_| CoreError::from(unverified()))?;
            if !resolved.starts_with(&claims_root) {
                tracing::warn!(
                    path = %resolved.display(),
                    claims_root = %claims_root.display(),
                    "整合包认领路径不在认领暂存位目录内，已拒绝"
                );
                return Err(unverified().into());
            }
            let meta = tokio::fs::metadata(&resolved)
                .await
                .map_err(|source| io_error(&resolved, source))?;
            if !meta.is_file() {
                return Err(unverified().into());
            }
            resolved
        };

        // 实算强哈希复核，防止进程缓存混入只按 32 位指纹验证过的副本。
        let meta = tokio::fs::metadata(&candidate)
            .await
            .map_err(|source| io_error(&candidate, source))?;
        if pack.size > 0 && meta.len() != pack.size {
            return Err(unverified().into());
        }
        if let Some(expected) = expected_sha1 {
            let actual = petalfall_base::fs::sha1_hex(&candidate).await?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(SyncError::PackHashMismatch {
                    expected: expected.to_owned(),
                    actual,
                }
                .into());
            }
        }
        if let Some(expected) = expected_sha512 {
            let actual = petalfall_base::fs::sha512_hex(&candidate).await?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(SyncError::PackHashMismatch {
                    expected: expected.to_owned(),
                    actual,
                }
                .into());
            }
        }
        Ok(candidate)
    }
}

/// 首次订阅没成、实例目录要删掉时值得留下的文件：计划里要放入的远程文件，先下在暂存区，落地后在各自的落点上。
pub(crate) fn keepable_files(
    version_dir: &Path,
    staging: &StagingDir,
    plan: &Plan,
    desired: &DesiredState,
) -> Vec<KeptFile> {
    let placed: HashSet<&PathKey> = plan
        .items
        .iter()
        .filter(|item| matches!(item.action, Action::Add | Action::Replace { .. }))
        .map(|item| &item.key)
        .collect();
    desired
        .files
        .iter()
        .filter(|file| placed.contains(&file.key))
        .filter_map(|file| {
            let blob = staging.blob_path(&file.key);
            let kept = match &file.fetch {
                FileFetch::Guarded { sha256, .. } => KeptFile::sha256(sha256, blob),
                FileFetch::Remote { .. } | FileFetch::CurseForge { .. } => {
                    KeptFile::sha1(file.pack.as_str().strip_prefix("sha1:")?, blob)
                }
                FileFetch::PackEntry(_) => None,
            }?;
            Some(kept.moved_to(file.path.resolve_under(version_dir)))
        })
        .collect()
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

fn non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

fn is_http_url(raw: &str) -> bool {
    reqwest::Url::parse(raw)
        .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.has_host())
}

/// 从暂存目录名（`<file_id>-<哈希前缀>` 或 `<file_id>`）提取 CurseForge 文件 id。
fn staging_file_id(staging_root: &Path) -> Option<u32> {
    let dir_name = staging_root.file_name()?.to_str()?;
    dir_name.split('-').next()?.parse::<u32>().ok()
}

fn local_claim_path(raw: &str) -> Option<PathBuf> {
    if raw.starts_with("file://") {
        reqwest::Url::parse(raw).ok()?.to_file_path().ok()
    } else if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// 暂存区里的包与平台给的大小、校验值（优先 sha512，缺失时退回 sha1）都对得上；通过时同时返回本地 SHA-512。
/// 对不上的旧副本删掉，免得下载引擎只凭大小把它当成下完了。
async fn pack_in_place(dest: &Path, pack: &PackFile) -> Result<Option<StagedPack>> {
    let meta = match tokio::fs::symlink_metadata(dest).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(dest, source)),
    };
    let size_ok = pack.size == 0 || meta.len() == pack.size;
    if meta.is_file() && size_ok {
        if let Some(expected) = non_empty(pack.sha512.as_deref()) {
            let actual = petalfall_base::fs::sha512_hex(dest).await?;
            if actual.eq_ignore_ascii_case(expected) {
                return Ok(Some(StagedPack {
                    path: dest.to_path_buf(),
                    sha512: actual,
                    size: meta.len(),
                }));
            }
        } else if let Some(expected) = non_empty(pack.sha1.as_deref())
            && checksum_file(dest, ChecksumAlgo::Sha1).await? == Checksum::sha1(expected)
        {
            let sha512 = petalfall_base::fs::sha512_hex(dest).await?;
            return Ok(Some(StagedPack {
                path: dest.to_path_buf(),
                sha512,
                size: meta.len(),
            }));
        }
    }
    remove_if_present(dest).await?;
    Ok(None)
}

/// 校验刚落地暂存区的整合包并本地算出 SHA-512：大小、SHA-1（若有）、SHA-512（若有）任一不符均删除文件并报错。
async fn verify_and_hash_staged_pack(dest: &Path, pack: &PackFile) -> Result<StagedPack> {
    let meta = tokio::fs::metadata(dest)
        .await
        .map_err(|source| io_error(dest, source))?;
    if pack.size > 0 && meta.len() != pack.size {
        remove_if_present(dest).await?;
        return Err(SyncError::Unverified {
            what: "整合包的大小".into(),
        }
        .into());
    }
    if let Some(expected) = non_empty(pack.sha1.as_deref()) {
        let actual = petalfall_base::fs::sha1_hex(dest).await?;
        if !actual.eq_ignore_ascii_case(expected) {
            remove_if_present(dest).await?;
            return Err(SyncError::PackHashMismatch {
                expected: expected.to_owned(),
                actual,
            }
            .into());
        }
    }
    let sha512 = petalfall_base::fs::sha512_hex(dest).await?;
    if let Some(expected) = non_empty(pack.sha512.as_deref())
        && !sha512.eq_ignore_ascii_case(expected)
    {
        remove_if_present(dest).await?;
        return Err(SyncError::PackHashMismatch {
            expected: expected.to_owned(),
            actual: sha512,
        }
        .into());
    }
    Ok(StagedPack {
        path: dest.to_path_buf(),
        sha512,
        size: meta.len(),
    })
}

/// 暂存区里已有且与声明 SHA-1（及可选大小、SHA-512）一致的 CurseForge 文件直接复用，免去重复请求与复制；
/// 不符的旧副本删掉重取。
async fn staged_cf_in_place(
    blob: &Path,
    sha1: Option<&str>,
    size: u64,
    sha512: Option<&str>,
) -> Result<Option<StagedFile>> {
    let meta = match tokio::fs::symlink_metadata(blob).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(blob, source)),
    };
    let size_ok = size == 0 || meta.len() == size;
    if meta.is_file()
        && size_ok
        && let Some(expected_sha1) = sha1
    {
        let actual_sha1 = petalfall_base::fs::sha1_hex(blob).await?;
        if actual_sha1.eq_ignore_ascii_case(expected_sha1) {
            let sha512_ok = match non_empty(sha512) {
                Some(expected_sha512) => petalfall_base::fs::sha512_hex(blob)
                    .await?
                    .eq_ignore_ascii_case(expected_sha512),
                None => true,
            };
            if sha512_ok {
                return Ok(Some(StagedFile {
                    blob: blob.to_path_buf(),
                    mark: FileMark {
                        sha1: actual_sha1.clone(),
                        size: meta.len(),
                    },
                    written: Checksum::sha1(&actual_sha1),
                    sha1: Some(actual_sha1),
                }));
            }
        }
    }
    remove_if_present(blob).await?;
    Ok(None)
}

fn guarded_fetch(
    file: &DesiredFile,
    urls: &[String],
    sha256: &str,
    sha1: Option<&str>,
    host_policy: &Arc<HostPolicy>,
    blob: PathBuf,
) -> Result<GuardedFetch> {
    let Some((first, rest)) = urls.split_first() else {
        return Err(
            SignedSyncError::Manifest(SyncManifestError::Invalid(format!(
                "{} 没有下载地址",
                file.path.as_str()
            )))
            .into(),
        );
    };
    let sha256 = sha256.to_ascii_lowercase();
    let sha1 = non_empty(sha1).map(str::to_ascii_lowercase);
    let mut task = DownloadTask::new(first.clone(), blob)
        .with_sha256(sha256.clone())
        .with_size(file.size)
        .with_host_policy(Arc::clone(host_policy));
    if let Some(expected_sha1) = &sha1 {
        task = task.with_sha1(expected_sha1.clone());
    }
    Ok(GuardedFetch {
        key: file.key.clone(),
        task,
        fallbacks: rest.to_vec(),
        sha256,
        sha1,
        size: file.size,
    })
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
        FileFetch::Remote { .. } | FileFetch::CurseForge { .. } => ChecksumAlgo::Sha1,
        FileFetch::Guarded { .. } => ChecksumAlgo::Sha256,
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
            sha512: Some(hex(bytes, ChecksumAlgo::Sha512)),
            size: bytes.len() as u64,
            send_cdn_credential: false,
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
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "proj".into(),
            }),
            signed: None,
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
                sha512: Some("0123abcd".repeat(16)),
                size: 0,
                send_cdn_credential: false,
            },
            name: "测试包".into(),
            minecraft: "1.21.1".into(),
            loader: None,
            recommended_ram_mb: None,
            source_format: None,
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
        pack.sha512 = Some("ab".repeat(64));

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

    fn curseforge_file(
        project_id: u32,
        file_id: u32,
        file_name: &str,
        bytes: &[u8],
        sha1: Option<String>,
        download_url: Option<String>,
    ) -> DesiredFile {
        let relative = format!("mods/{file_name}");
        let pack = match &sha1 {
            Some(digest) => Checksum::sha1(digest),
            None => Checksum::sha1(""),
        };
        DesiredFile {
            key: PathKey::of(&relative),
            path: SafeRelativePath::new(&relative).unwrap(),
            origin: FileOrigin::Remote,
            policy: policy_for(&relative),
            pack,
            size: bytes.len() as u64,
            sha512: None,
            fetch: FileFetch::CurseForge {
                project_id,
                file_id,
                file_name: file_name.to_owned(),
                sub: "mods",
                download_url,
            },
            optional: false,
            rewrite: None,
        }
    }

    fn curseforge_desired(
        version_id: &str,
        pack: PackFile,
        files: Vec<DesiredFile>,
    ) -> DesiredState {
        DesiredState {
            binding: Some(Binding {
                platform: Platform::CurseForge,
                project_id: "925200".into(),
            }),
            signed: None,
            version: VersionRef {
                version_id: version_id.into(),
                version_number: None,
                name: None,
                published_at: None,
            },
            pack,
            name: "CF 测试包".into(),
            minecraft: "1.21.1".into(),
            loader: None,
            recommended_ram_mb: None,
            source_format: None,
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

    fn local_cdn_scope(server: &MockServer) -> CredentialScope {
        let parsed = reqwest::Url::parse(&server.uri()).unwrap();
        CredentialScope::new(vec![parsed.host_str().unwrap().to_owned()], false)
    }

    #[tokio::test]
    async fn curseforge_pack_without_sha512_verifies_sha1_computes_sha512_and_reuses_staged_copy() {
        use wiremock::matchers::header;

        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 curseforge pack payload".to_vec();
        Mock::given(method("GET"))
            .and(path("/files/500/1/cf-pack.zip"))
            .and(header("x-api-key", "cf-pack-key"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
            .expect(1)
            .mount(&cdn)
            .await;

        let petalfall = facade(tmp.path(), PetalfallConfig::default())
            .with_curseforge_key("cf-pack-key")
            .with_curseforge_cdn_scope(local_cdn_scope(&cdn));
        let pack = PackFile {
            url: format!("{}/files/500/1/cf-pack.zip", cdn.uri()),
            file_name: "cf-pack.zip".into(),
            sha1: Some(hex(&bytes, ChecksumAlgo::Sha1)),
            sha512: None,
            size: bytes.len() as u64,
            send_cdn_credential: true,
        };
        let want = curseforge_desired("500001", pack.clone(), Vec::new());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);

        let first = petalfall
            .stage_pack_verified(&staging, &pack, None)
            .await
            .unwrap();
        assert_eq!(first.path, staging.pack_path());
        assert_eq!(first.sha512, hex(&bytes, ChecksumAlgo::Sha512));
        assert_eq!(first.size, bytes.len() as u64);
        assert_eq!(std::fs::read(&first.path).unwrap(), bytes);

        // 第二次复用暂存区里的包，不再请求 CDN，且照样返回本地 SHA-512。
        let second = petalfall
            .stage_pack_verified(&staging, &pack, None)
            .await
            .unwrap();
        assert_eq!(second, first);
    }

    #[tokio::test]
    async fn derived_curseforge_pack_never_sends_api_key_even_on_cdn_scope() {
        use wiremock::matchers::header_exists;

        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 derived curseforge pack payload".to_vec();
        // 只要请求携带了 x-api-key 即判失败，确认推导 CDN 地址绝不挂下载凭据。
        Mock::given(method("GET"))
            .and(path("/files/500/2/derived-pack.zip"))
            .and(header_exists("x-api-key"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&cdn)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/500/2/derived-pack.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
            .expect(1)
            .mount(&cdn)
            .await;

        let petalfall = facade(tmp.path(), PetalfallConfig::default())
            .with_curseforge_key("cf-pack-key")
            .with_curseforge_cdn_scope(local_cdn_scope(&cdn));
        let pack = PackFile {
            url: format!("{}/files/500/2/derived-pack.zip", cdn.uri()),
            file_name: "derived-pack.zip".into(),
            sha1: Some(hex(&bytes, ChecksumAlgo::Sha1)),
            sha512: None,
            size: bytes.len() as u64,
            send_cdn_credential: false,
        };
        let want = curseforge_desired("500009", pack.clone(), Vec::new());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);

        let staged = petalfall
            .stage_pack_verified(&staging, &pack, None)
            .await
            .unwrap();
        assert_eq!(staged.sha512, hex(&bytes, ChecksumAlgo::Sha512));
        assert_eq!(staged.size, bytes.len() as u64);
    }

    #[tokio::test]
    async fn curseforge_pack_with_mismatched_sha1_is_deleted() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 wrong curseforge pack".to_vec();
        // 下载引擎发现 SHA-1 不符会触发重试，这里允许其按重试策略多次请求。
        Mock::given(method("GET"))
            .and(path("/cf-pack.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
            .expect(1..)
            .mount(&server)
            .await;
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let pack = PackFile {
            url: format!("{}/cf-pack.zip", server.uri()),
            file_name: "cf-pack.zip".into(),
            sha1: Some("ab".repeat(20)),
            sha512: None,
            size: bytes.len() as u64,
            send_cdn_credential: false,
        };
        let want = curseforge_desired("500002", pack.clone(), Vec::new());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);

        let err = petalfall
            .stage_pack_verified(&staging, &pack, None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Download(_) | CoreError::PackSync(SyncError::PackHashMismatch { .. })
            ),
            "实际：{err:?}"
        );
        assert!(!staging.pack_path().exists(), "校验不符的包不得留在暂存区");
    }

    #[tokio::test]
    async fn restricted_curseforge_pack_is_copied_from_claimed_slot_into_staging_with_local_sha512()
    {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 restricted cf pack zip".to_vec();
        let petalfall = facade(tmp.path(), PetalfallConfig::default());
        let downloads_dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(downloads_dir.join("restricted-pack.zip"), &bytes).unwrap();

        let claim = BlockedFile {
            project_id: 925200,
            file_id: 600123,
            file_name: "restricted-pack.zip".into(),
            web_url: "https://www.curseforge.com/minecraft/modpacks/demo/files/600123".into(),
            destination: "restricted-pack.zip".into(),
            sha1: Some(hex(&bytes, ChecksumAlgo::Sha1)),
            fingerprint: 0,
            size: Some(bytes.len() as u64),
        };
        assert_eq!(
            petalfall
                .claim_blocked_files(&downloads_dir, &[claim])
                .await
                .unwrap()
                .claimed
                .len(),
            1
        );

        let pack = PackFile {
            url: String::new(),
            file_name: "restricted-pack.zip".into(),
            sha1: Some(hex(&bytes, ChecksumAlgo::Sha1)),
            sha512: None,
            size: bytes.len() as u64,
            send_cdn_credential: false,
        };
        let want = curseforge_desired("600123", pack.clone(), Vec::new());
        let staging = StagingDir::for_target(&version_dir(tmp.path()), &want);

        let staged = petalfall
            .stage_pack_verified(&staging, &pack, None)
            .await
            .unwrap();
        assert_eq!(staged.path, staging.pack_path());
        assert_eq!(staged.sha512, hex(&bytes, ChecksumAlgo::Sha512));
        assert_eq!(staged.size, bytes.len() as u64);
        assert_eq!(std::fs::read(&staged.path).unwrap(), bytes);
        assert!(
            petalfall
                .blocked_claims_dir()
                .join("curseforge-600123")
                .join("restricted-pack.zip")
                .is_file(),
            "原认领暂存位副本应保留"
        );

        // 缺少 SHA-1 与 SHA-512 时拒绝认领，绝不退回 32 位指纹。
        let no_hash_pack = PackFile {
            url: String::new(),
            file_name: "restricted-pack.zip".into(),
            sha1: None,
            sha512: None,
            size: bytes.len() as u64,
            send_cdn_credential: false,
        };
        let staging_no_hash = StagingDir {
            root: tmp.path().join("staging-no-hash").join("600123"),
        };
        let err = petalfall
            .stage_pack_verified(&staging_no_hash, &no_hash_pack, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::PackSync(SyncError::Unverified { .. })),
            "无强哈希应拒绝认领，实际：{err:?}"
        );

        // 指向认领目录之外的本地路径必须被拒绝。
        let outside = tmp.path().join("secret.zip");
        std::fs::write(&outside, &bytes).unwrap();
        let traversal_pack = PackFile {
            url: outside.to_string_lossy().into_owned(),
            file_name: "secret.zip".into(),
            sha1: Some(hex(&bytes, ChecksumAlgo::Sha1)),
            sha512: None,
            size: bytes.len() as u64,
            send_cdn_credential: false,
        };
        let staging_traversal = StagingDir {
            root: tmp.path().join("staging-traversal").join("600124"),
        };
        let err = petalfall
            .stage_pack_verified(&staging_traversal, &traversal_pack, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::PackSync(SyncError::Unverified { .. })),
            "认领目录外路径应被拒绝，实际：{err:?}"
        );
    }

    #[tokio::test]
    async fn stage_files_handles_curseforge_downloads_and_copies_claimed_into_staging_only() {
        use wiremock::matchers::header;

        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let direct_bytes = b"PK\x03\x04 direct cf mod".to_vec();
        let claimed_bytes = b"PK\x03\x04 claimed cf mod".to_vec();
        let derived_bytes = b"PK\x03\x04 derived cf mod".to_vec();

        // 文件 1001：自带下载地址，走带凭据下载。
        Mock::given(method("GET"))
            .and(path("/files/1/1/direct.jar"))
            .and(header("x-api-key", "cf-stage-key"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(direct_bytes.clone()))
            .expect(1)
            .mount(&cdn)
            .await;

        // 文件 1002：受限且 CDN 404，有 SHA-1 认领副本。
        Mock::given(method("GET"))
            .and(path("/v1/mods/10/files/1002/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        Mock::given(method("HEAD"))
            .and(path("/files/1/2/claimed.jar"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&cdn)
            .await;

        // 文件 1234567：受限，开关打开时拼 CDN 地址探测通过，无凭据下载。
        Mock::given(method("GET"))
            .and(path("/v1/mods/11/files/1234567/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        Mock::given(method("HEAD"))
            .and(path("/files/1234/567/derived.jar"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&cdn)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/1234/567/derived.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(derived_bytes.clone()))
            .expect(1)
            .mount(&cdn)
            .await;

        let config = PetalfallConfig {
            download_restricted_curseforge_files: true,
            ..PetalfallConfig::default()
        };
        let petalfall = facade(tmp.path(), config)
            .with_curseforge_base(api.uri())
            .with_curseforge_cdn_base(cdn.uri())
            .with_curseforge_key("cf-stage-key")
            .with_curseforge_cdn_scope(local_cdn_scope(&cdn));

        // 预先认领文件 1002。
        let downloads_dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(downloads_dir.join("claimed.jar"), &claimed_bytes).unwrap();
        let blocked = BlockedFile {
            project_id: 10,
            file_id: 1002,
            file_name: "claimed.jar".into(),
            web_url: "https://www.curseforge.com/minecraft/mc-mods/demo/files/1002".into(),
            destination: "mods/claimed.jar".into(),
            sha1: Some(hex(&claimed_bytes, ChecksumAlgo::Sha1)),
            fingerprint: 0,
            size: Some(claimed_bytes.len() as u64),
        };
        petalfall
            .claim_blocked_files(&downloads_dir, &[blocked])
            .await
            .unwrap();

        let pack = PackFile {
            url: String::new(),
            file_name: "pack.zip".into(),
            sha1: Some("11".repeat(20)),
            sha512: None,
            size: 1,
            send_cdn_credential: false,
        };
        let want = curseforge_desired(
            "700001",
            pack,
            vec![
                curseforge_file(
                    9,
                    1001,
                    "direct.jar",
                    &direct_bytes,
                    Some(hex(&direct_bytes, ChecksumAlgo::Sha1)),
                    Some(format!("{}/files/1/1/direct.jar", cdn.uri())),
                ),
                curseforge_file(
                    10,
                    1002,
                    "claimed.jar",
                    &claimed_bytes,
                    Some(hex(&claimed_bytes, ChecksumAlgo::Sha1)),
                    None,
                ),
                curseforge_file(
                    11,
                    1234567,
                    "derived.jar",
                    &derived_bytes,
                    Some(hex(&derived_bytes, ChecksumAlgo::Sha1)),
                    None,
                ),
            ],
        );
        let inst_dir = version_dir(tmp.path());
        let staging = StagingDir::for_target(&inst_dir, &want);
        let plan = plan(&want, |_| Action::Add);

        // 连续跑两次：第一次执行规划/下载/复制，第二次全部命中暂存复用，不再发任何请求。
        for _ in 0..2 {
            let set = petalfall
                .stage_files(&staging, &staging.pack_path(), &plan, &want, None)
                .await
                .unwrap();
            assert_eq!(set.files.len(), 3);

            for (relative, bytes) in [
                ("mods/direct.jar", direct_bytes.as_slice()),
                ("mods/claimed.jar", claimed_bytes.as_slice()),
                ("mods/derived.jar", derived_bytes.as_slice()),
            ] {
                let staged = staged_of(&set, relative);
                assert!(
                    staged.blob.starts_with(&staging.root),
                    "{relative} 必须落在暂存区内"
                );
                assert_eq!(std::fs::read(&staged.blob).unwrap(), bytes);
                assert_eq!(staged.mark, mark_bytes(bytes));
                assert_eq!(staged.written, checksum_bytes(bytes, ChecksumAlgo::Sha1));
                assert_eq!(staged.sha1, Some(hex(bytes, ChecksumAlgo::Sha1)));
                assert!(
                    !inst_dir.join(relative).exists(),
                    "暂存阶段不得直接写入实例目录：{relative}"
                );
            }
        }
    }

    #[tokio::test]
    async fn stage_files_rejects_fingerprint_only_claimed_curseforge_file() {
        use petalfall_modplatform::curseforge_fingerprint;

        let api = MockServer::start().await;
        let cdn = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"PK\x03\x04 fp only mod".to_vec();

        Mock::given(method("GET"))
            .and(path("/v1/mods/20/files/2001/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&api)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "id": 20,
                    "name": "fp-mod",
                    "slug": "fp-mod",
                    "summary": "test mod",
                    "classId": 6,
                    "links": { "websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/fp-mod" }
                }]
            })))
            .expect(1)
            .mount(&api)
            .await;

        let petalfall = facade(tmp.path(), PetalfallConfig::default())
            .with_curseforge_base(api.uri())
            .with_curseforge_cdn_base(cdn.uri())
            .with_curseforge_key("cf-stage-key");

        let downloads_dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(downloads_dir.join("fp-only.jar"), &bytes).unwrap();
        let fp_blocked = BlockedFile {
            project_id: 20,
            file_id: 2001,
            file_name: "fp-only.jar".into(),
            web_url: "https://www.curseforge.com/minecraft/mc-mods/fp-mod/files/2001".into(),
            destination: "mods/fp-only.jar".into(),
            sha1: None,
            fingerprint: u64::from(curseforge_fingerprint(&bytes)),
            size: Some(bytes.len() as u64),
        };
        assert_eq!(
            petalfall
                .claim_blocked_files(&downloads_dir, &[fp_blocked])
                .await
                .unwrap()
                .claimed
                .len(),
            1
        );

        let pack = PackFile {
            url: String::new(),
            file_name: "pack.zip".into(),
            sha1: Some("22".repeat(20)),
            sha512: None,
            size: 1,
            send_cdn_credential: false,
        };
        let want = curseforge_desired(
            "700002",
            pack,
            vec![curseforge_file(20, 2001, "fp-only.jar", &bytes, None, None)],
        );
        let inst_dir = version_dir(tmp.path());
        let staging = StagingDir::for_target(&inst_dir, &want);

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
        match err {
            CoreError::FileDistributionBlocked { files } => {
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].file_id, 2001);
                assert_eq!(files[0].fingerprint, 0);
                assert_eq!(files[0].sha1, None);
            }
            other => panic!("缺少 SHA-1 的受限文件应报受限错误，实际：{other:?}"),
        }
        assert!(!staging.blob_path(&PathKey::of("mods/fp-only.jar")).exists());
        assert!(!inst_dir.join("mods/fp-only.jar").exists());
    }
}
