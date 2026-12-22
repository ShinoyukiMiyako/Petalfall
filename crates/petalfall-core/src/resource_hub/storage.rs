//! 用系统文件编号辨认硬链接。链接数还能区分库外仍有引用的副本。
use std::collections::HashMap;
use std::fs::{self, File};
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use super::{invalid, io_error};
use crate::error::Result;
use crate::move_copy::{CopyControl, copy_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileId(pub u64, pub u64);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Identity {
    pub id: FileId,
    pub links: u64,
    pub len: u64,
    pub modified: SystemTime,
}

/// 算过的包摘要，按文件编号各留最近一份，长度与修改时间都没变就沿用。列表与写操作共用，几 GB 的包不必每次重读。
/// 沿用的摘要只决定归组，替换副本之前照旧逐块比对内容，外部程序改了内容又保留修改时间也不会丢文件。
#[derive(Default)]
pub(crate) struct PackDigests(pub(super) Mutex<HashMap<FileId, (u64, SystemTime, String)>>);

impl PackDigests {
    /// `file` 要在调用之前取：算到一半被改写时，下次看到的修改时间对不上，会重算。
    pub(super) async fn get(&self, path: &Path, file: Identity) -> Result<String> {
        if let Some((len, modified, digest)) =
            self.0.lock().expect("包摘要表的锁已中毒").get(&file.id)
            && (*len, *modified) == (file.len, file.modified)
        {
            return Ok(digest.clone());
        }
        let digest = petalfall_base::fs::sha1_hex(path).await?;
        self.0
            .lock()
            .expect("包摘要表的锁已中毒")
            .insert(file.id, (file.len, file.modified, digest.clone()));
        Ok(digest)
    }
}

#[cfg(windows)]
pub(crate) fn identity(file: &File) -> std::io::Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // 文件在同步调用期间保持打开，输出缓冲区独占可写。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let meta = file.metadata()?;
    Ok(Identity {
        id: FileId(
            info.dwVolumeSerialNumber.into(),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ),
        links: info.nNumberOfLinks.into(),
        len: meta.len(),
        modified: meta.modified()?,
    })
}

#[cfg(unix)]
pub(crate) fn identity(file: &File) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok(Identity {
        id: FileId(meta.dev(), meta.ino()),
        links: meta.nlink(),
        len: meta.len(),
        modified: meta.modified()?,
    })
}

pub(super) fn identify(path: &Path) -> Result<Identity> {
    if !fs::symlink_metadata(path)
        .map_err(|e| io_error(path, e))?
        .is_file()
    {
        return Err(invalid(format!("需要普通文件：{}", path.display())));
    }
    File::open(path)
        .and_then(|f| identity(&f))
        .map_err(|e| io_error(path, e))
}

/// 目录所在卷的编号，与 [`FileId`] 的第一项同源；卷不支持硬链接时为 `None`。
#[cfg(windows)]
fn volume(dir: &Path) -> std::io::Result<Option<u64>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, GetVolumeInformationByHandleW,
    };
    // winnt.h 里的值。windows-sys 把它放在 SystemServices 下，为一个常量不值得多开一个特性。
    const FILE_SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;

    // 目录只能带 FILE_FLAG_BACKUP_SEMANTICS 打开。
    let dir = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    let (mut serial, mut flags) = (0, 0);
    // 目录在同步调用期间保持打开，两个输出变量独占可写，不要的几项按约定传空指针与零长度。
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            dir.as_raw_handle(),
            null_mut(),
            0,
            &mut serial,
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((flags & FILE_SUPPORTS_HARD_LINKS != 0).then_some(serial.into()))
}

#[cfg(unix)]
fn volume(dir: &Path) -> std::io::Result<Option<u64>> {
    use std::os::unix::fs::MetadataExt;
    Ok(Some(fs::metadata(dir)?.dev()))
}

/// 在 `path` 处建硬链接时，来源必须在哪个卷上；exFAT、FAT32 这类没有硬链接的盘为 `None`。
/// 共享池可能还没建，从最近一级已有的目录问起。
pub(super) fn link_volume(path: &Path) -> Result<Option<u64>> {
    #[cfg(test)]
    if let Some(volume) = testing::volume(path) {
        return Ok(volume);
    }
    for dir in path.ancestors() {
        match volume(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            found => return found.map_err(|e| io_error(dir, e)),
        }
    }
    Ok(None)
}

fn hard_link(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if testing::volume(to).is_some() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    fs::hard_link(from, to)
}

/// 新文件只许无覆盖落盘。跨卷或这个盘没有硬链接时，沿用移动实例的同目录暂存、回读校验与原子改名。
pub(super) fn place(from: &Path, to: &Path, copy: bool) -> Result<()> {
    let source = identify(from)?.id;
    let parent = to.parent().expect("资源文件必有父目录");
    fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
    if !copy {
        let Err(e) = hard_link(from, to) else {
            return Ok(());
        };
        // 各文件系统拒绝硬链接时给的错误码不一样，按卷的能力判断；本来建得成的盘上才是真出错。
        if link_volume(parent)? == Some(source.0) {
            return Err(io_error(to, e));
        }
    }
    copy_file(from, to, &CopyControl::new(None, &|_, _| {}))
}

/// 先建临时链接，改名失败时原件仍在。跨卷已有同内容副本无需再复制。
pub(super) fn replace(pool: &Path, target: &Path, expected: FileId) -> Result<bool> {
    let source = identify(pool)?.id;
    let current = identify(target)?.id;
    if source == current || source.0 != current.0 {
        return Ok(false);
    }
    if current != expected {
        return Err(invalid(format!("文件已经变化：{}", target.display())));
    }
    // 目录扫描到落盘之间，外部程序可能就地改过文件。原子替换前逐块核实原件。
    let mut a = File::open(pool).map_err(|e| io_error(pool, e))?;
    let mut b = File::open(target).map_err(|e| io_error(target, e))?;
    if !equal(&mut a, &mut b).map_err(|e| io_error(target, e))? {
        return Err(invalid(format!("包内容已经变化：{}", target.display())));
    }
    drop((a, b));
    let temp = target.with_file_name(format!(".{:016x}.tmp", fastrand::u64(..)));
    hard_link(pool, &temp).map_err(|e| io_error(&temp, e))?;
    if let Err(e) = fs::rename(&temp, target) {
        if let Err(error) = fs::remove_file(&temp) {
            tracing::warn!(path = %temp.display(), %error, "清理临时硬链接失败");
        }
        return Err(io_error(target, e));
    }
    Ok(true)
}

fn equal(a: &mut File, b: &mut File) -> std::io::Result<bool> {
    use std::io::Read;
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let mut left = vec![0; 65536];
    let mut right = vec![0; 65536];
    loop {
        let n = a.read(&mut left)?;
        if n == 0 {
            return Ok(b.read(&mut right)? == 0);
        }
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
    }
}

/// 跑测试的机器上不一定有 exFAT 盘或第二块盘，按目录假定它在哪个卷上。
#[cfg(test)]
pub(super) mod testing {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static VOLUMES: Mutex<BTreeMap<PathBuf, Option<u64>>> = Mutex::new(BTreeMap::new());

    /// 其后在 `dir` 之内一律建不成硬链接；`volume` 是 [`super::link_volume`] 在那里给出的结论。
    pub fn pretend(dir: &Path, volume: Option<u64>) {
        VOLUMES.lock().unwrap().insert(dir.to_owned(), volume);
    }

    pub(super) fn volume(path: &Path) -> Option<Option<u64>> {
        let volumes = VOLUMES.lock().unwrap();
        path.ancestors().find_map(|dir| volumes.get(dir).copied())
    }
}
