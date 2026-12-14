//! 整合包导入与首次订阅没成时，把已经下好的文件留给下一次。
//!
//! 两条路都把文件下进新建的实例目录，失败或取消后这个目录整个删掉，里面几百上千个下好的 Mod 跟着一起没了。删之前
//! 先把它们挪进重试位，按各自的校验值起名；下一次导入里声明了同一个校验值的文件先从这里挪回落点，不看是不是同一个
//! 整合包：整合包换了版本，没变的 Mod 照样用得上。挪回来的只是候选，照常交给下载一步，按清单声明的大小与校验值
//! 重新核对，对不上的照常重下。
//!
//! 位置、有效期与清理同整合包本体的重试位：每一次没成的导入在缓存的 `modpacks/` 下留一个目录
//! `files-<8 位十六进制>-retry`，最后一次动它之后七天没人来取就清掉（见 [`Petalfall::sweep_pack_caches`]）。取消之后命令
//! 要在一秒内返回，几 GB 的文件只有同卷改名来得及：缓存与游戏目录不在一个卷上时，改放游戏目录元数据区的
//! `.petalfall/modpacks/`。玩家切到别的游戏目录之后，原目录里的这一处照样按七天清，目录移出设置里的列表后不再管。

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use petalfall_download::DownloadTask;
use petalfall_instance::PETALFALL_META_DIR;

use crate::blocked::PACK_CACHE_DIR;
use crate::error::Result;
use crate::facade::Petalfall;
use crate::modpack::InstanceDirCreated;
use crate::move_copy::same_volume;

const SLOT_PREFIX: &str = "files-";
const SLOT_SUFFIX: &str = "-retry";

/// 一个没成时值得留下的远程文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptFile {
    /// 在重试位里的文件名：校验算法加校验值。
    name: String,
    /// 下载落点，取回时也挪到这里。
    dest: PathBuf,
    /// 下完之后还要从落点改名到别处的文件，改名之后的位置。
    moved_to: Option<PathBuf>,
}

impl KeptFile {
    /// 按任务声明的校验值留；没声明的取回时没法核对，不留。
    pub(crate) fn of_task(task: &DownloadTask) -> Option<Self> {
        match (&task.sha256, &task.sha1) {
            (Some(sha256), _) => Self::sha256(sha256, task.dest.clone()),
            (None, Some(sha1)) => Self::sha1(sha1, task.dest.clone()),
            (None, None) => None,
        }
    }

    pub(crate) fn sha1(hex: &str, dest: PathBuf) -> Option<Self> {
        Self::new("sha1", 40, hex, dest)
    }

    pub(crate) fn sha256(hex: &str, dest: PathBuf) -> Option<Self> {
        Self::new("sha256", 64, hex, dest)
    }

    /// 校验值来自整合包清单，要拿来当文件名：不是这种算法该有的十六进制串就不留。
    fn new(algorithm: &str, digits: usize, hex: &str, dest: PathBuf) -> Option<Self> {
        let hex = hex.trim();
        (hex.len() == digits && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Self {
            name: format!("{algorithm}-{}", hex.to_ascii_lowercase()),
            dest,
            moved_to: None,
        })
    }

    pub(crate) fn moved_to(mut self, path: PathBuf) -> Self {
        self.moved_to = Some(path);
        self
    }
}

/// 一次导入登记下的文件，与没成时给它们留的重试位。
#[derive(Debug)]
pub(crate) struct KeptBatch {
    slot: PathBuf,
    files: Vec<KeptFile>,
    /// 取回与留存一次只跑一个。取消宽限期满时导入的 future 被丢弃，阻塞线程上正在挪的那一批不会停，来清理的调用方
    /// 再留存一次就得等它挪完：两边同时挪同一批文件会互相抢，删目录也可能赶在挪完之前。
    busy: Mutex<()>,
}

impl KeptBatch {
    fn new(root: &Path, files: Vec<KeptFile>) -> Self {
        let suffix = fastrand::u32(..);
        Self {
            slot: root.join(format!("{SLOT_PREFIX}{suffix:08x}{SLOT_SUFFIX}")),
            files,
            busy: Mutex::new(()),
        }
    }

    fn hold(&self) -> MutexGuard<'_, ()> {
        self.busy
            .lock()
            .expect("留存整合包文件的锁只在挪文件时持有，挪的过程不会 panic")
    }

    /// 把 `root` 下各个重试位里有的文件挪到下载落点，返回挪回来的字节数。取不到只是要重新下载，留日志即可。
    fn take(&self, root: &Path) -> u64 {
        if self.files.is_empty() {
            return 0;
        }
        let _busy = self.hold();
        let mut kept = match list_slots(root) {
            Ok(kept) => kept,
            Err(err) => {
                tracing::warn!(dir = %root.display(), error = %err, "读不了整合包文件的重试位，重新下载");
                return 0;
            }
        };
        let mut emptied = HashSet::new();
        let (mut files, mut bytes) = (0usize, 0u64);
        for file in &self.files {
            let Some((from, len)) = kept.remove(&file.name) else {
                continue;
            };
            match rename_into(&from, &file.dest) {
                Ok(()) => {
                    files += 1;
                    bytes += len;
                    emptied.extend(from.parent().map(Path::to_path_buf));
                }
                // 同时在跑的另一路导入抢先取走了。
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    tracing::warn!(from = %from.display(), to = %file.dest.display(), error = %err, "没能取回上次下好的整合包文件，重新下载");
                }
            }
        }
        for slot in emptied {
            // 还剩着别的文件就删不掉，留给它们。
            if let Err(err) = std::fs::remove_dir(&slot)
                && !matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
                )
            {
                tracing::warn!(dir = %slot.display(), error = %err, "整合包文件的重试位没能删除");
            }
        }
        if files > 0 {
            tracing::info!(files, bytes, "取回了上次没成时下好的整合包文件");
        }
        bytes
    }

    /// 把已经在落点上的文件挪进重试位。引擎校验通过才把文件放到落点，在落点上的就是下好的。挪不进去只是下一次
    /// 要重新下载，不影响这次的结局，留日志即可。
    fn keep(&self) {
        let _busy = self.hold();
        let (mut files, mut failed) = (0usize, 0usize);
        let mut last_error = None;
        for file in &self.files {
            let Some(from) = std::iter::once(&file.dest)
                .chain(&file.moved_to)
                .find(|path| path.is_file())
            else {
                continue;
            };
            match rename_into(from, &self.slot.join(&file.name)) {
                Ok(()) => files += 1,
                Err(err) => {
                    failed += 1;
                    last_error = Some(err);
                }
            }
        }
        if let Some(error) = last_error {
            tracing::warn!(slot = %self.slot.display(), failed, %error, "有下好的整合包文件没能留进重试位，下一次导入要重新下载");
        }
        if files > 0 {
            tracing::info!(slot = %self.slot.display(), files, "下好的整合包文件已留进重试位");
        }
    }
}

/// `root` 下各个重试位里的文件：名字对到路径与大小。
fn list_slots(root: &Path) -> std::io::Result<HashMap<String, (PathBuf, u64)>> {
    let mut found = HashMap::new();
    let slots = match std::fs::read_dir(root) {
        Ok(slots) => slots,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(found),
        Err(err) => return Err(err),
    };
    for slot in slots {
        let slot = slot?;
        let name = slot.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with(SLOT_PREFIX) && name.ends_with(SLOT_SUFFIX)) {
            continue;
        }
        let entries = match std::fs::read_dir(slot.path()) {
            Ok(entries) => entries,
            // 另一路导入刚取空并删掉了它。
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            found.insert(
                entry.file_name().to_string_lossy().into_owned(),
                (entry.path(), entry.metadata()?.len()),
            );
        }
    }
    Ok(found)
}

fn rename_into(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(from, to)
}

/// 游戏目录 `game_dir` 元数据区里的那个根，只在缓存与游戏目录不同卷时用。
pub(crate) fn game_dir_retry_root(game_dir: &Path) -> PathBuf {
    game_dir.join(PETALFALL_META_DIR).join(PACK_CACHE_DIR)
}

impl Petalfall {
    fn kept_files_root(&self) -> PathBuf {
        let cache = self.cache_root().join(PACK_CACHE_DIR);
        match same_volume(&cache, self.game_dir()) {
            Ok(true) => cache,
            Ok(false) => game_dir_retry_root(self.game_dir()),
            Err(err) => {
                tracing::warn!(cache = %cache.display(), error = %err, "判断不了缓存与游戏目录是否同卷，整合包文件的重试位放在缓存里");
                cache
            }
        }
    }

    /// 在 `created` 上登记这次要下载的文件，并先取回重试位里有的。之后这次导入没成，[`Petalfall::keep_downloads`]
    /// 按登记的留。返回取回的字节数。
    pub(crate) async fn reuse_kept_files(
        &self,
        created: &InstanceDirCreated,
        files: Vec<KeptFile>,
    ) -> Result<u64> {
        let root = self.kept_files_root();
        let batch = created.track_downloads(KeptBatch::new(&root, files));
        Ok(tokio::task::spawn_blocking(move || batch.take(&root)).await?)
    }

    /// 删掉没成的实例目录之前，把登记过、已经下好的文件留进重试位。没登记过（还没走到下载）时什么都不做；导入自己的
    /// 失败路径与调用方的清理各调一次，先挪走的后一次看不到，不会重复。
    pub(crate) async fn keep_downloads(&self, created: &InstanceDirCreated) {
        let Some(batch) = created.downloads() else {
            return;
        };
        if let Err(err) = tokio::task::spawn_blocking(move || batch.keep()).await {
            tracing::error!(error = %err, "留存下好的整合包文件时意外中断");
        }
    }
}
