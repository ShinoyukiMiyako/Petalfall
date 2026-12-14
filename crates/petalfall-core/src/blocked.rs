//! CurseForge 上作者不允许启动器直接下载的文件（受限文件）：用户到网页手动下载后，从下载文件夹认领。
//!
//! 认领到的副本放在缓存目录下的暂存位 `<缓存根>/modpacks/claims/curseforge-<文件 id>/<文件名>`，按平台给的
//! sha1 或 fileFingerprint 校验过才算数。暂存位按文件 id 分、不按整合包分，导入后也不删：同一个文件在别的
//! 整合包里、或这个整合包再导入一次时都能直接用，不用让用户再下载一遍。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use petalfall_modplatform::curseforge::file_page_url;
use petalfall_modplatform::{
    CurseForgeClient, CurseForgeFile, CurseForgeMod, Platform, fingerprint_file,
};
use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::resources::is_safe_platform_file_name;

/// 缓存根下放整合包相关内容的目录：下载来的包与认领暂存位都在它下面。
pub(crate) const PACK_CACHE_DIR: &str = "modpacks";
/// 整合包缓存目录下的认领暂存位。
pub(crate) const CLAIMS_DIR: &str = "claims";

/// 一个受限文件：要到 CurseForge 网页手动下载，认领时按这里的哈希校验。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockedFile {
    pub project_id: u32,
    pub file_id: u32,
    pub file_name: String,
    /// 文件在 CurseForge 网站上的页面，用户从这里下载。
    pub web_url: String,
    /// 装进实例后的落点，相对实例目录、正斜杠分隔，如 `mods/foo.jar`。不装进实例目录的只写文件名：另存到玩家选的
    /// 文件夹的文件，以及整合包本体。
    pub destination: String,
    pub sha1: Option<String>,
    /// 平台的 fileFingerprint；0 表示平台没给。
    pub fingerprint: u64,
    pub size: Option<u64>,
}

impl BlockedFile {
    pub(crate) fn new(project: &CurseForgeMod, file: &CurseForgeFile, destination: String) -> Self {
        Self {
            project_id: project.id,
            file_id: file.id,
            file_name: file.file_name.clone(),
            web_url: file_page_url(project, file.id),
            destination,
            sha1: file.sha1().map(str::to_owned),
            fingerprint: file.file_fingerprint,
            size: file.file_length,
        }
    }
}

/// 一次认领的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimReport {
    pub claimed: Vec<ClaimedFile>,
    /// 没找到的文件 id，按入参顺序。
    pub missing: Vec<u32>,
}

/// 认领到的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedFile {
    pub file_id: u32,
    /// 认领自哪个文件；暂存位里本来就有校验通过的副本时是暂存路径。
    pub source: PathBuf,
}

/// 一个从暂存位复制到落点的受限文件。暂存副本留着：同一个文件再装时还能用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaimedCopy {
    pub(crate) staged: PathBuf,
    pub(crate) dest: PathBuf,
}

/// 单个 Mod 或资源受限：多问一次工程拿到网页链接，拼成只有这一项的受限错误。问工程失败就报那次失败，
/// 不拿一个没有网页链接的半成品糊弄过去。
pub(crate) async fn single_blocked(
    client: &CurseForgeClient,
    mod_id: u32,
    build: impl FnOnce(&CurseForgeMod) -> BlockedFile,
) -> CoreError {
    match client.get_mod(mod_id).await {
        Ok(project) => CoreError::FileDistributionBlocked {
            files: vec![build(&project)],
        },
        Err(err) => err.into(),
    }
}

/// 拿一个文件和受限文件的哈希比。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    Match,
    Mismatch,
    /// 平台既没给 sha1 也没给 fingerprint，无从确认是不是同一个文件。
    Unverifiable,
}

/// 都是分块读着算：整合包本体可能几百 MB，校验只该占一个读缓冲。指纹的初值要剔除空白后的总长度，
/// 所以只有 fingerprint 时要读两趟。
async fn verify_path(path: &Path, file: &BlockedFile) -> Result<Check> {
    if let Some(expected) = &file.sha1 {
        let actual = petalfall_base::fs::sha1_hex(path).await?;
        return Ok(if actual.eq_ignore_ascii_case(expected) {
            Check::Match
        } else {
            Check::Mismatch
        });
    }
    if file.fingerprint == 0 {
        return Ok(Check::Unverifiable);
    }
    let fingerprint = fingerprint_file(path).await.map_err(|err| match err {
        // 与 sha1 那一支报同一种错：读不了文件要作为 io 错误回到界面，不算平台错误。
        petalfall_modplatform::Error::Base(base) => CoreError::Base(base),
        other => CoreError::ModPlatform(other),
    })?;
    Ok(if u64::from(fingerprint) == file.fingerprint {
        Check::Match
    } else {
        Check::Mismatch
    })
}

/// 文件的大小与修改时间：没变就算还是校验过的那一份。
type FileStamp = (u64, SystemTime);

/// 校验通过的暂存副本。摘要在面板每次打开、切版本时都要问一遍，几百 MB 的本体重算一次要整份读完。
/// 暂存位是这个程序私有的目录，大小与修改时间都没变就当没动过；副本只有几份，不必清理。
static VERIFIED_SLOTS: LazyLock<Mutex<HashMap<PathBuf, FileStamp>>> = LazyLock::new(Mutex::default);

fn verified_stamp(slot: &Path) -> Option<FileStamp> {
    let verified = VERIFIED_SLOTS.lock().expect("暂存副本校验表的锁已中毒");
    verified.get(slot).copied()
}

fn remember_verified(slot: &Path, stamp: FileStamp) {
    VERIFIED_SLOTS
        .lock()
        .expect("暂存副本校验表的锁已中毒")
        .insert(slot.to_path_buf(), stamp);
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

/// 平台给了 sha1 或 fingerprint，认领时才有东西可比。
fn is_verifiable(file: &BlockedFile) -> bool {
    file.sha1.is_some() || file.fingerprint != 0
}

fn ensure_safe_name(file: &BlockedFile) -> Result<()> {
    if is_safe_platform_file_name(&file.file_name) {
        Ok(())
    } else {
        Err(CoreError::UnsafeFileName {
            platform: Platform::CurseForge.display_name(),
            file_name: file.file_name.clone(),
        })
    }
}

/// 下载文件夹顶层的一个普通文件。
struct Candidate {
    path: PathBuf,
    name: String,
    len: u64,
}

/// 认领时文件夹不可用的说法：用户选的文件夹与系统的下载文件夹各说各的，界面原样显示 reason。
struct FolderWording {
    missing: &'static str,
    not_a_folder: &'static str,
    /// 后面接「：」与原始错误。
    unreadable: &'static str,
}

const PICKED_FOLDER: FolderWording = FolderWording {
    missing: "所选文件夹不存在",
    not_a_folder: "所选位置不是文件夹",
    unreadable: "无法读取所选文件夹",
};

const DOWNLOADS_FOLDER: FolderWording = FolderWording {
    missing: "未找到系统的下载文件夹",
    not_a_folder: "系统的下载文件夹位置无效",
    unreadable: "无法读取系统的下载文件夹",
};

impl FolderWording {
    fn invalid(&self, folder: &Path, reason: String) -> CoreError {
        CoreError::ClaimFolderInvalid {
            path: folder.to_path_buf(),
            reason,
        }
    }

    fn unreadable(&self, folder: &Path, err: std::io::Error) -> CoreError {
        self.invalid(folder, format!("{}：{err}", self.unreadable))
    }

    async fn ensure_folder(&self, folder: &Path) -> Result<()> {
        match tokio::fs::metadata(folder).await {
            Ok(meta) if meta.is_dir() => Ok(()),
            Ok(_) => Err(self.invalid(folder, self.not_a_folder.to_owned())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(self.invalid(folder, self.missing.to_owned()))
            }
            Err(err) => Err(self.unreadable(folder, err)),
        }
    }
}

/// 下载文件夹里的文件名是不是清单上的这个文件名：不分大小写相同，或在最后一个点之前（没有点时在末尾）多了浏览器
/// 给重名下载加的编号，Chromium 系写成 ` (N)`，Firefox 写成 `(N)`，N 为 1 到 4 位十进制数。
fn is_listed_name(candidate: &str, listed: &str) -> bool {
    let candidate = candidate.to_lowercase();
    let listed = listed.to_lowercase();
    if candidate == listed {
        return true;
    }
    let (stem, extension) = listed.split_at(listed.rfind('.').unwrap_or(listed.len()));
    let Some(inserted) = candidate
        .strip_prefix(stem)
        .and_then(|rest| rest.strip_suffix(extension))
    else {
        return false;
    };
    let number = inserted
        .strip_prefix(" (")
        .or_else(|| inserted.strip_prefix('('))
        .and_then(|rest| rest.strip_suffix(')'));
    matches!(number, Some(digits) if (1..=4).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()))
}

impl Petalfall {
    /// 下载缓存的根：配置了缓存目录就用它，否则是数据目录下的 cache/。
    pub(crate) fn cache_root(&self) -> PathBuf {
        self.config()
            .cache_directory
            .clone()
            .unwrap_or_else(|| self.data_dir().join("cache"))
    }

    /// 手动下载的受限文件认领后放在这里。
    pub fn blocked_claims_dir(&self) -> PathBuf {
        self.cache_root().join(PACK_CACHE_DIR).join(CLAIMS_DIR)
    }

    fn claim_slot(&self, file: &BlockedFile) -> PathBuf {
        self.blocked_claims_dir()
            .join(format!("curseforge-{}", file.file_id))
            .join(&file.file_name)
    }

    /// 暂存位里有校验通过的副本时返回它的路径。校验不过的副本不删：下一次认领会用新找到的文件盖掉它。
    pub(crate) async fn claimed_copy(&self, file: &BlockedFile) -> Result<Option<PathBuf>> {
        ensure_safe_name(file)?;
        let slot = self.claim_slot(file);
        let stamp = match tokio::fs::metadata(&slot).await {
            Ok(meta) if meta.is_file() => meta.modified().ok().map(|at| (meta.len(), at)),
            Ok(_) => return Ok(None),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(&slot, source)),
        };
        if stamp.is_some() && verified_stamp(&slot) == stamp {
            return Ok(Some(slot));
        }
        match verify_path(&slot, file).await? {
            Check::Match => {
                if let Some(stamp) = stamp {
                    remember_verified(&slot, stamp);
                }
                Ok(Some(slot))
            }
            Check::Mismatch | Check::Unverifiable => {
                tracing::warn!(slot = %slot.display(), file_id = file.file_id, "暂存位里的副本与平台给的哈希对不上，不算认领");
                Ok(None)
            }
        }
    }

    /// 单个文件受限时看它认领过没有：认领过就交回文件与暂存副本，单装的 Mod、资源与整合包本体重试时不用再报
    /// 受限；没认领过、或者这根本不是受限错误，原样报。
    pub(crate) async fn claimed_instead_of(
        &self,
        err: CoreError,
    ) -> Result<(BlockedFile, PathBuf)> {
        match err {
            CoreError::FileDistributionBlocked { mut files } => {
                if files.len() == 1
                    && let Some(staged) = self.claimed_copy(&files[0]).await?
                {
                    return Ok((files.remove(0), staged));
                }
                Err(CoreError::FileDistributionBlocked { files })
            }
            other => Err(other),
        }
    }

    /// 从用户选的文件夹里认领手动下载好的受限文件，复制进暂存位。
    ///
    /// 只看文件夹顶层的普通文件：文件名（不分大小写）相同，或平台给了大小且大小正好相同的才算候选，
    /// 浏览器把重名下载改成「foo (1).jar」也认得出来；候选按 sha1、没有 sha1 时按 fingerprint 校验。
    /// 用户文件夹里的原文件不动；不联网，不占实例。
    pub async fn claim_blocked_files(
        &self,
        folder: &Path,
        files: &[BlockedFile],
    ) -> Result<ClaimReport> {
        PICKED_FOLDER.ensure_folder(folder).await?;
        for file in files {
            ensure_safe_name(file)?;
        }

        let entries = list_top_level_files(folder, |_| true)
            .await
            .map_err(|err| PICKED_FOLDER.unreadable(folder, err))?;
        let mut claimed = Vec::new();
        let mut missing = Vec::new();
        for file in files {
            if let Some(slot) = self.claimed_copy(file).await? {
                claimed.push(ClaimedFile {
                    file_id: file.file_id,
                    source: slot,
                });
                continue;
            }
            if file.sha1.is_none() && file.fingerprint == 0 {
                tracing::warn!(file_id = file.file_id, name = %file.file_name, "平台没给受限文件的哈希，无从确认，算没找到");
                missing.push(file.file_id);
                continue;
            }
            let wanted = file.file_name.to_lowercase();
            let mut candidates: Vec<&Candidate> = entries
                .iter()
                .filter(|c| c.name.to_lowercase() == wanted || file.size == Some(c.len))
                .collect();
            // 同名的先验：它最可能就是要找的那个，命中了就不用再读改过名的大文件。
            candidates.sort_by_key(|c| c.name.to_lowercase() != wanted);
            let mut found = None;
            for candidate in candidates {
                if verify_path(&candidate.path, file).await? == Check::Match {
                    found = Some(candidate.path.clone());
                    break;
                }
            }
            match found {
                Some(source) => {
                    self.store_claim(&source, file).await?;
                    claimed.push(ClaimedFile {
                        file_id: file.file_id,
                        source,
                    });
                }
                None => missing.push(file.file_id),
            }
        }
        Ok(ClaimReport { claimed, missing })
    }

    /// 从系统的下载文件夹里认领清单上的受限文件，供「自动识别下载文件夹中的 CurseForge 文件」定期调用。
    ///
    /// 只看顶层的普通文件，且文件名须与清单一致：不分大小写相同，或是浏览器给重名下载加了编号的样子。
    /// 只凭大小相同不算候选，不读名字对不上的文件。平台给了大小时大小不符的不读；
    /// 候选按 sha1、没有 sha1 时按 fingerprint 校验。命中的复制进暂存位，下载文件夹里的原文件不动；
    /// 暂存位里已有校验通过的副本时直接算认领，来源给暂存路径。不联网，不占实例。
    /// 下载文件夹不存在、不是文件夹或读不了报 [`CoreError::ClaimFolderInvalid`]。
    pub async fn claim_listed_from_downloads(
        &self,
        downloads: &Path,
        files: &[BlockedFile],
    ) -> Result<ClaimReport> {
        DOWNLOADS_FOLDER.ensure_folder(downloads).await?;
        for file in files {
            ensure_safe_name(file)?;
        }

        // 暂存位里已有的先算掉：剩下的才去下载文件夹里找，都有了就不读那个文件夹。
        let mut staged = Vec::with_capacity(files.len());
        for file in files {
            staged.push(self.claimed_copy(file).await?);
        }
        let wanted: Vec<&str> = files
            .iter()
            .zip(&staged)
            .filter(|(file, slot)| slot.is_none() && is_verifiable(file))
            .map(|(file, _)| file.file_name.as_str())
            .collect();
        let entries = if wanted.is_empty() {
            Vec::new()
        } else {
            list_top_level_files(downloads, |name| {
                wanted.iter().any(|listed| is_listed_name(name, listed))
            })
            .await
            .map_err(|err| DOWNLOADS_FOLDER.unreadable(downloads, err))?
        };

        let mut claimed = Vec::new();
        let mut missing = Vec::new();
        for (file, slot) in files.iter().zip(staged) {
            if let Some(slot) = slot {
                claimed.push(ClaimedFile {
                    file_id: file.file_id,
                    source: slot,
                });
                continue;
            }
            if !is_verifiable(file) {
                missing.push(file.file_id);
                continue;
            }
            let wanted = file.file_name.to_lowercase();
            let mut candidates: Vec<&Candidate> = entries
                .iter()
                .filter(|c| {
                    is_listed_name(&c.name, &file.file_name)
                        && file.size.is_none_or(|size| size == c.len)
                })
                .collect();
            // 原名的先验：浏览器加了编号的多半是重复下载的另一份。
            candidates.sort_by_key(|c| c.name.to_lowercase() != wanted);
            let mut found = None;
            for candidate in candidates {
                if verify_path(&candidate.path, file).await? == Check::Match {
                    found = Some(candidate.path.clone());
                    break;
                }
            }
            match found {
                Some(source) => {
                    self.store_claim(&source, file).await?;
                    tracing::info!(
                        file_id = file.file_id,
                        source = %source.display(),
                        "从下载文件夹识别到手动下载的文件"
                    );
                    claimed.push(ClaimedFile {
                        file_id: file.file_id,
                        source,
                    });
                }
                None => missing.push(file.file_id),
            }
        }
        Ok(ClaimReport { claimed, missing })
    }

    async fn store_claim(&self, source: &Path, file: &BlockedFile) -> Result<()> {
        copy_whole(source, &self.claim_slot(file)).await
    }
}

/// 认领到的受限文件从暂存位复制到落点。
pub(crate) async fn place_claimed(claimed: &[ClaimedCopy]) -> Result<()> {
    for copy in claimed {
        copy_whole(&copy.staged, &copy.dest).await?;
    }
    Ok(())
}

/// 先复制成同目录下的 `.part`，再改名成正式文件名：复制到一半失败或进程退出时，落点不会留下一个看起来完整的
/// 半截文件。父目录不在时建上。
async fn copy_whole(source: &Path, dest: &Path) -> Result<()> {
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|err| io_error(dir, err))?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let copied = async {
        tokio::fs::copy(source, &part)
            .await
            .map_err(|err| io_error(&part, err))?;
        tokio::fs::rename(&part, dest)
            .await
            .map_err(|err| io_error(dest, err))
    }
    .await;
    if copied.is_err()
        && let Err(cleanup) = tokio::fs::remove_file(&part).await
        && cleanup.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(part = %part.display(), error = %cleanup, "受限文件复制失败后临时文件未能删除");
    }
    copied
}

/// 文件夹顶层名字过得了 `keep` 的普通文件。先看名字再取元数据：下载文件夹里可能有几千个文件。
async fn list_top_level_files(
    folder: &Path,
    keep: impl Fn(&str) -> bool,
) -> std::io::Result<Vec<Candidate>> {
    let mut entries = tokio::fs::read_dir(folder).await?;
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !keep(&name) || !entry.file_type().await?.is_file() {
            continue;
        }
        files.push(Candidate {
            path: entry.path(),
            name,
            len: entry.metadata().await?.len(),
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use petalfall_modplatform::curseforge_fingerprint;
    use sha1::{Digest, Sha1};

    fn sha1_hex(bytes: &[u8]) -> String {
        Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn blocked(file_id: u32, name: &str, bytes: &[u8]) -> BlockedFile {
        BlockedFile {
            project_id: 900_000 + file_id,
            file_id,
            file_name: name.to_owned(),
            web_url: format!("https://www.curseforge.com/minecraft/mc-mods/x/files/{file_id}"),
            destination: format!("mods/{name}"),
            sha1: Some(sha1_hex(bytes)),
            fingerprint: 0,
            size: Some(bytes.len() as u64),
        }
    }

    fn petalfall(root: &Path) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("mc"),
        )
    }

    /// sha1 命中、fingerprint 命中、被浏览器改了名靠大小加哈希命中、大小相同但哈希不符算没找到；命中的复制进
    /// 暂存位、内容相同，下载文件夹里的原文件原样留着；missing 按入参顺序。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn claims_match_by_hash_name_or_size_and_copy_into_the_slot() {
        let tmp = tempfile::tempdir().unwrap();
        let downloads = tmp.path().join("Downloads");
        std::fs::create_dir_all(downloads.join("sub")).unwrap();
        let a = b"jar-a-contents".to_vec();
        let b = b"jar-b fingerprint only".to_vec();
        let c = b"jar-c renamed by browser".to_vec();
        let d = b"jar-d expected".to_vec();
        std::fs::write(downloads.join("Blocked-A.JAR"), &a).unwrap();
        std::fs::write(downloads.join("blocked-b.jar"), &b).unwrap();
        std::fs::write(downloads.join("blocked-c (1).jar"), &c).unwrap();
        // 与 d 一样长、内容不同：只凭大小不能认领。
        let mut wrong = d.clone();
        wrong[0] ^= 0xff;
        std::fs::write(downloads.join("blocked-d (2).jar"), &wrong).unwrap();
        // 子目录里的同名文件不看。
        let e = b"jar-e in a sub folder".to_vec();
        std::fs::write(downloads.join("sub").join("blocked-e.jar"), &e).unwrap();

        let mut fp = blocked(2, "blocked-b.jar", &b);
        fp.sha1 = None;
        fp.fingerprint = u64::from(curseforge_fingerprint(&b));
        let files = vec![
            blocked(1, "blocked-a.jar", &a),
            fp,
            blocked(3, "blocked-c.jar", &c),
            blocked(4, "blocked-d.jar", &d),
            blocked(5, "blocked-e.jar", &e),
        ];
        let petalfall = petalfall(tmp.path());

        let report = petalfall
            .claim_blocked_files(&downloads, &files)
            .await
            .unwrap();
        assert_eq!(
            report
                .claimed
                .iter()
                .map(|c| (c.file_id, c.source.clone()))
                .collect::<Vec<_>>(),
            vec![
                (1, downloads.join("Blocked-A.JAR")),
                (2, downloads.join("blocked-b.jar")),
                (3, downloads.join("blocked-c (1).jar")),
            ]
        );
        assert_eq!(report.missing, vec![4, 5]);
        let claims = tmp
            .path()
            .join("data")
            .join("cache")
            .join("modpacks")
            .join("claims");
        assert_eq!(
            std::fs::read(claims.join("curseforge-1").join("blocked-a.jar")).unwrap(),
            a
        );
        assert_eq!(
            std::fs::read(claims.join("curseforge-2").join("blocked-b.jar")).unwrap(),
            b
        );
        assert_eq!(
            std::fs::read(claims.join("curseforge-3").join("blocked-c.jar")).unwrap(),
            c
        );
        assert!(!claims.join("curseforge-4").exists());
        assert!(
            !claims
                .join("curseforge-3")
                .join("blocked-c.jar.part")
                .exists()
        );
        assert_eq!(
            std::fs::read(downloads.join("blocked-c (1).jar")).unwrap(),
            c,
            "原文件不动"
        );

        // 再认领一次：暂存位里已有的直接算，来源给暂存路径；没找到的仍按顺序列出。
        std::fs::remove_file(downloads.join("Blocked-A.JAR")).unwrap();
        let again = petalfall
            .claim_blocked_files(&downloads, &files[..1])
            .await
            .unwrap();
        assert_eq!(
            again.claimed,
            vec![ClaimedFile {
                file_id: 1,
                source: claims.join("curseforge-1").join("blocked-a.jar"),
            }]
        );
        assert!(again.missing.is_empty());
    }

    /// 平台没给任何哈希的文件无从确认，同名也算没找到；文件夹不存在或不是文件夹报 ClaimFolderInvalid；
    /// 带路径成分的文件名直接拒收。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unverifiable_files_and_bad_folders_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path());
        let folder = tmp.path().join("dl");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("nohash.jar"), b"x").unwrap();
        let mut unknown = blocked(7, "nohash.jar", b"x");
        unknown.sha1 = None;
        let report = petalfall
            .claim_blocked_files(&folder, std::slice::from_ref(&unknown))
            .await
            .unwrap();
        assert!(report.claimed.is_empty());
        assert_eq!(report.missing, vec![7]);

        let gone = tmp.path().join("不存在");
        let err = petalfall
            .claim_blocked_files(&gone, std::slice::from_ref(&unknown))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::ClaimFolderInvalid { path, reason } if path == &gone && reason == "所选文件夹不存在"),
            "{err:?}"
        );
        let err = petalfall
            .claim_blocked_files(&folder.join("nohash.jar"), std::slice::from_ref(&unknown))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::ClaimFolderInvalid { reason, .. } if reason == "所选位置不是文件夹"),
            "{err:?}"
        );

        let evil = blocked(8, "../evil.jar", b"x");
        let err = petalfall
            .claim_blocked_files(&folder, &[evil])
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::UnsafeFileName { .. }), "{err:?}");

        let alias = blocked(9, "EVILMO~1.JAR", b"x");
        let err = petalfall
            .claim_blocked_files(&folder, &[alias])
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::UnsafeFileName { file_name, .. } if file_name == "EVILMO~1.JAR"),
            "{err:?}"
        );
    }

    /// 只认原名（不分大小写）与浏览器加的 1 到 4 位编号；下载中的临时文件、别的扩展名、名字多了前缀都不算。
    #[test]
    fn listed_names_allow_only_case_and_browser_numbering() {
        for candidate in [
            "Foo.JAR",
            "foo (1).jar",
            "foo(2).jar",
            "foo (1234).jar",
            "FOO (7).Jar",
        ] {
            assert!(is_listed_name(candidate, "foo.jar"), "{candidate}");
        }
        for candidate in [
            "foo (12345).jar",
            "foo (a).jar",
            "foo ().jar",
            "foo (1) (2).jar",
            "foo  (1).jar",
            "foo.jar.crdownload",
            "foo.jar.part",
            "xfoo.jar",
            "foo (1).zip",
            "foo.jar (1)",
        ] {
            assert!(!is_listed_name(candidate, "foo.jar"), "{candidate}");
        }
        assert!(is_listed_name("foo (1)", "foo"));
        assert!(is_listed_name("foo(12)", "foo"));
        assert!(!is_listed_name("foo (1).jar", "foo"));
        // 多个点时编号插在最后一个点之前。
        assert!(is_listed_name("mod-1.21.1 (3).jar", "mod-1.21.1.jar"));
        assert!(!is_listed_name("mod-1 (3).21.1.jar", "mod-1.21.1.jar"));
    }

    /// 自动识别只认清单上的名字：原名不分大小写、浏览器编号都认，按 sha1 或 fingerprint 校验后复制进暂存位，
    /// 下载文件夹里的原文件不动。改过名的文件哪怕大小与哈希都对也不认；同名但大小不符的占位文件不算，
    /// 换成正确内容后再查即被认领；子文件夹不看；平台没给哈希的同名也算没找到；原名那份内容不对时接着看
    /// 带编号的。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_claim_only_listed_names_and_keep_the_originals() {
        let tmp = tempfile::tempdir().unwrap();
        let downloads = tmp.path().join("Downloads");
        std::fs::create_dir_all(downloads.join("sub")).unwrap();
        let a = b"jar-a-contents".to_vec();
        let b = b"jar-b fingerprint only".to_vec();
        let c = b"jar-c renamed by hand".to_vec();
        let d = b"jar-d still downloading".to_vec();
        let e = b"jar-e in a sub folder".to_vec();
        let f = b"jar-f second copy".to_vec();
        std::fs::write(downloads.join("Blocked-A.JAR"), &a).unwrap();
        std::fs::write(downloads.join("blocked-b (1).jar"), &b).unwrap();
        std::fs::write(downloads.join("renamed-c.jar"), &c).unwrap();
        std::fs::write(downloads.join("blocked-d.jar"), b"").unwrap();
        std::fs::write(downloads.join("sub").join("blocked-e.jar"), &e).unwrap();
        let mut stale = f.clone();
        stale[0] ^= 0xff;
        std::fs::write(downloads.join("blocked-f.jar"), &stale).unwrap();
        std::fs::write(downloads.join("blocked-f(2).jar"), &f).unwrap();
        std::fs::write(downloads.join("nohash.jar"), b"x").unwrap();

        let mut fp = blocked(2, "blocked-b.jar", &b);
        fp.sha1 = None;
        fp.fingerprint = u64::from(curseforge_fingerprint(&b));
        let mut unknown = blocked(7, "nohash.jar", b"x");
        unknown.sha1 = None;
        let files = vec![
            blocked(1, "blocked-a.jar", &a),
            fp,
            blocked(3, "blocked-c.jar", &c),
            blocked(4, "blocked-d.jar", &d),
            blocked(5, "blocked-e.jar", &e),
            blocked(6, "blocked-f.jar", &f),
            unknown,
        ];
        let petalfall = petalfall(tmp.path());

        let report = petalfall
            .claim_listed_from_downloads(&downloads, &files)
            .await
            .unwrap();
        assert_eq!(
            report
                .claimed
                .iter()
                .map(|c| (c.file_id, c.source.clone()))
                .collect::<Vec<_>>(),
            vec![
                (1, downloads.join("Blocked-A.JAR")),
                (2, downloads.join("blocked-b (1).jar")),
                (6, downloads.join("blocked-f(2).jar")),
            ]
        );
        assert_eq!(report.missing, vec![3, 4, 5, 7]);
        let claims = petalfall.blocked_claims_dir();
        assert_eq!(
            std::fs::read(claims.join("curseforge-1").join("blocked-a.jar")).unwrap(),
            a
        );
        assert_eq!(
            std::fs::read(claims.join("curseforge-2").join("blocked-b.jar")).unwrap(),
            b
        );
        assert_eq!(
            std::fs::read(claims.join("curseforge-6").join("blocked-f.jar")).unwrap(),
            f
        );
        for absent in [3, 4, 5, 7] {
            assert!(
                !claims.join(format!("curseforge-{absent}")).exists(),
                "{absent}"
            );
        }
        for (name, bytes) in [
            ("Blocked-A.JAR", &a),
            ("blocked-b (1).jar", &b),
            ("renamed-c.jar", &c),
            ("blocked-f.jar", &stale),
            ("blocked-f(2).jar", &f),
        ] {
            assert_eq!(
                &std::fs::read(downloads.join(name)).unwrap(),
                bytes,
                "{name} 原文件不动"
            );
        }

        // 下载完成后占位文件变成正确内容：下一拍认得出来。
        std::fs::write(downloads.join("blocked-d.jar"), &d).unwrap();
        let report = petalfall
            .claim_listed_from_downloads(&downloads, &files[3..4])
            .await
            .unwrap();
        assert_eq!(
            report.claimed,
            vec![ClaimedFile {
                file_id: 4,
                source: downloads.join("blocked-d.jar"),
            }]
        );
        assert!(report.missing.is_empty());
        assert_eq!(
            std::fs::read(claims.join("curseforge-4").join("blocked-d.jar")).unwrap(),
            d
        );
    }

    /// 暂存位里已有校验通过的副本时，下载文件夹里没有文件也算认领，来源给暂存路径。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_claim_counts_a_verified_slot_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let downloads = tmp.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let petalfall = petalfall(tmp.path());
        let file = blocked(11, "staged.jar", b"staged");
        let slot = petalfall.claim_slot(&file);
        std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
        std::fs::write(&slot, b"staged").unwrap();

        let report = petalfall
            .claim_listed_from_downloads(&downloads, std::slice::from_ref(&file))
            .await
            .unwrap();
        assert_eq!(
            report.claimed,
            vec![ClaimedFile {
                file_id: 11,
                source: slot,
            }]
        );
        assert!(report.missing.is_empty());
    }

    /// 系统的下载文件夹不存在或不是文件夹报 ClaimFolderInvalid，用下载文件夹自己的说法；带路径成分的文件名直接拒收。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_claim_refuses_a_bad_folder_or_file_name() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path());
        let file = blocked(12, "x.jar", b"x");

        let gone = tmp.path().join("不存在");
        let err = petalfall
            .claim_listed_from_downloads(&gone, std::slice::from_ref(&file))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::ClaimFolderInvalid { path, reason } if path == &gone && reason == "未找到系统的下载文件夹"),
            "{err:?}"
        );

        let not_a_folder = tmp.path().join("x.jar");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let err = petalfall
            .claim_listed_from_downloads(&not_a_folder, std::slice::from_ref(&file))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::ClaimFolderInvalid { reason, .. } if reason == "系统的下载文件夹位置无效"),
            "{err:?}"
        );

        let evil = blocked(13, "../evil.jar", b"x");
        let err = petalfall
            .claim_listed_from_downloads(tmp.path(), &[evil])
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::UnsafeFileName { .. }), "{err:?}");
    }

    /// 暂存位里的副本被改过、对不上哈希时不算认领。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tampered_slot_copy_is_not_a_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path());
        let file = blocked(9, "x.jar", b"good");
        let slot = petalfall.claim_slot(&file);
        std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
        std::fs::write(&slot, b"evil").unwrap();
        assert_eq!(petalfall.claimed_copy(&file).await.unwrap(), None);
        std::fs::write(&slot, b"good").unwrap();
        assert_eq!(petalfall.claimed_copy(&file).await.unwrap(), Some(slot));
    }

    /// 面板每次打开都要问暂存副本：校验过、文件没动就不再整份读一遍。这里改内容时保住大小与修改时间，
    /// 还算认领就说明没有重算；修改时间一变就重算，换过的文件不能沿用上次的结论。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_verified_slot_copy_is_not_hashed_again_until_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path());
        let file = blocked(10, "x.jar", b"good");
        let slot = petalfall.claim_slot(&file);
        std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
        std::fs::write(&slot, b"good").unwrap();
        assert_eq!(
            petalfall.claimed_copy(&file).await.unwrap(),
            Some(slot.clone())
        );

        let verified_at = std::fs::metadata(&slot).unwrap().modified().unwrap();
        let rewrite = |content: &[u8], modified: std::time::SystemTime| {
            std::fs::write(&slot, content).unwrap();
            let handle = std::fs::File::options().write(true).open(&slot).unwrap();
            handle.set_modified(modified).unwrap();
        };
        rewrite(b"evil", verified_at);
        assert_eq!(
            petalfall.claimed_copy(&file).await.unwrap(),
            Some(slot.clone())
        );

        rewrite(b"evil", verified_at + std::time::Duration::from_secs(2));
        assert_eq!(petalfall.claimed_copy(&file).await.unwrap(), None);
    }

    /// 流式哈希按 64 KiB 分块读：这些大小让最后一块分别是不满、正好满、多出一字节，0 字节则是第一次读就到
    /// 文件尾。
    const READ_BOUNDARY_SIZES: [usize; 10] = [
        0, 1, 65_535, 65_536, 65_537, 131_071, 131_072, 131_073, 196_608, 200_000,
    ];

    /// 期望值是对内存里的整份字节算的，被校验的文件从磁盘读，两边必须一致；平台给大写哈希照样认。改掉最后
    /// 一个字节必须算不符：最后那段不满的块也得喂进去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sha1_check_agrees_with_the_whole_file_digest_at_read_boundaries() {
        let tmp = tempfile::tempdir().unwrap();
        let seed = fastrand::u64(..);
        let mut rng = fastrand::Rng::with_seed(seed);
        for (id, len) in READ_BOUNDARY_SIZES.into_iter().enumerate() {
            let mut bytes = vec![0u8; len];
            rng.fill(&mut bytes);
            let path = tmp.path().join(format!("{len}.jar"));
            std::fs::write(&path, &bytes).unwrap();
            let mut file = blocked(id as u32, "x.jar", &bytes);

            assert_eq!(
                verify_path(&path, &file).await.unwrap(),
                Check::Match,
                "len={len} seed={seed}"
            );

            file.sha1 = file.sha1.map(|hex| hex.to_uppercase());
            assert_eq!(
                verify_path(&path, &file).await.unwrap(),
                Check::Match,
                "大写哈希 len={len} seed={seed}"
            );

            match bytes.last_mut() {
                Some(last) => *last ^= 0xff,
                None => bytes.push(0),
            }
            std::fs::write(&path, &bytes).unwrap();
            assert_eq!(
                verify_path(&path, &file).await.unwrap(),
                Check::Mismatch,
                "len={len} seed={seed}"
            );
        }
    }

    /// 只有 fingerprint 时同样跨分块边界：两趟流式算出的指纹与对内存里整份字节算的一致，改掉最后一个非空白
    /// 字节必须算不符。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fingerprint_check_agrees_with_the_whole_file_digest_at_read_boundaries() {
        let tmp = tempfile::tempdir().unwrap();
        let seed = fastrand::u64(..);
        let mut rng = fastrand::Rng::with_seed(seed);
        for (id, len) in READ_BOUNDARY_SIZES.into_iter().enumerate() {
            let mut bytes = vec![0u8; len];
            rng.fill(&mut bytes);
            // 单字节 0x00 的指纹恰好是 0，而 0 表示平台没给指纹，按无从确认处理：换一份内容。
            while curseforge_fingerprint(&bytes) == 0 {
                rng.fill(&mut bytes);
            }
            let path = tmp.path().join(format!("fp-{len}.jar"));
            std::fs::write(&path, &bytes).unwrap();
            let mut file = blocked(id as u32, "x.jar", &bytes);
            file.sha1 = None;
            file.fingerprint = u64::from(curseforge_fingerprint(&bytes));

            assert_eq!(
                verify_path(&path, &file).await.unwrap(),
                Check::Match,
                "len={len} seed={seed}"
            );

            match bytes.iter_mut().rfind(|b| !matches!(**b, 9 | 10 | 13 | 32)) {
                Some(last) => *last = if *last == b'a' { b'b' } else { b'a' },
                None => bytes.push(b'x'),
            }
            std::fs::write(&path, &bytes).unwrap();
            assert_eq!(
                verify_path(&path, &file).await.unwrap(),
                Check::Mismatch,
                "len={len} seed={seed}"
            );
        }
    }

    /// 0 字节文件的 sha1 是公开的固定值，不依赖测试里的算法。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn empty_file_matches_the_known_empty_sha1() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("empty.jar");
        std::fs::write(&path, b"").unwrap();
        let mut file = blocked(1, "empty.jar", b"");
        file.sha1 = Some("da39a3ee5e6b4b0d3255bfef95601890afd80709".to_owned());
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Match);
    }

    /// 两个哈希都给时以 sha1 为准；只有 fingerprint 时走指纹，空白字节不算内容，别的字节变了才算不符；都没给
    /// 无从确认。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_prefers_sha1_then_fingerprint_then_gives_up() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("x.jar");
        let bytes = b"jar contents\n";
        std::fs::write(&path, bytes).unwrap();
        let fingerprint = u64::from(curseforge_fingerprint(bytes));

        let mut file = blocked(1, "x.jar", bytes);
        file.fingerprint = fingerprint + 1;
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Match);

        file.sha1 = Some(sha1_hex(b"another file"));
        file.fingerprint = fingerprint;
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Mismatch);

        file.sha1 = None;
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Match);

        std::fs::write(&path, b"jar \t contents\r\n").unwrap();
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Match);

        std::fs::write(&path, b"jar contents!\n").unwrap();
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Mismatch);

        std::fs::write(&path, b"").unwrap();
        file.fingerprint = u64::from(curseforge_fingerprint(b""));
        assert_eq!(verify_path(&path, &file).await.unwrap(), Check::Match);

        file.fingerprint = 0;
        assert_eq!(
            verify_path(&path, &file).await.unwrap(),
            Check::Unverifiable
        );
    }

    /// 文件读不了要报错并带上路径，不能当成哈希不符，让用户以为只是没找到。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreadable_file_is_an_io_error_with_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("gone.jar");
        let mut file = blocked(1, "gone.jar", b"x");
        let err = verify_path(&gone, &file).await.unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if path == &gone),
            "{err:?}"
        );

        file.sha1 = None;
        file.fingerprint = 1;
        let err = verify_path(&gone, &file).await.unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if path == &gone),
            "{err:?}"
        );
    }

    /// 缓存目录配置了就放在它下面。
    #[test]
    fn claims_dir_follows_the_cache_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let mut petalfall = petalfall(tmp.path());
        assert_eq!(
            petalfall.blocked_claims_dir(),
            tmp.path()
                .join("data")
                .join("cache")
                .join("modpacks")
                .join("claims")
        );
        petalfall.set_cache_directory(Some(tmp.path().join("别处")));
        assert_eq!(
            petalfall.blocked_claims_dir(),
            tmp.path().join("别处").join("modpacks").join("claims")
        );
    }
}
