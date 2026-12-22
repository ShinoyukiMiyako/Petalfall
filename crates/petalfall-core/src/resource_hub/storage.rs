//! 用系统文件编号辨认硬链接。链接数还能区分库外仍有引用的副本。
use std::fs::{self, File};
use std::path::Path;

use super::{invalid, io_error};
use crate::error::Result;
use crate::move_copy::{CopyControl, copy_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileId(pub u64, pub u64);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Identity {
    pub id: FileId,
    pub links: u64,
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
    Ok(Identity {
        id: FileId(
            info.dwVolumeSerialNumber.into(),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ),
        links: info.nNumberOfLinks.into(),
    })
}

#[cfg(unix)]
pub(crate) fn identity(file: &File) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok(Identity {
        id: FileId(meta.dev(), meta.ino()),
        links: meta.nlink(),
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

/// 新文件只许无覆盖落盘。跨卷时沿用移动实例的同目录暂存、回读校验与原子改名。
pub(super) fn place(from: &Path, to: &Path, copy: bool) -> Result<()> {
    identify(from)?;
    let parent = to.parent().expect("资源文件必有父目录");
    fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
    if !copy {
        match fs::hard_link(from, to) {
            Ok(()) => return Ok(()),
            Err(e)
                if e.kind() == std::io::ErrorKind::CrossesDevices
                    || cfg!(windows) && e.raw_os_error() == Some(17) => {}
            Err(e) => return Err(io_error(to, e)),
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
    fs::hard_link(pool, &temp).map_err(|e| io_error(&temp, e))?;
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
