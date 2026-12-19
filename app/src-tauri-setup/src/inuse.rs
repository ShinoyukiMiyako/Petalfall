//! 覆盖安装前，主程序是不是正被别的进程开着。
//!
//! NSIS 覆盖文件时以写权限打开、只让别人读。只要有一个不让别人写的读者还开着主程序，它就打不开，
//! 静默模式下直接以 2 退出：目标目录原样不动，留下的只有一个退出码。启动器刚退出的那一会儿最容易碰上。
//! 所以启动载荷之前先照同样的方式试开一次，被占着就等它放开，等不到时说得出是谁占着。

use std::fs::OpenOptions;
use std::io::{self, ErrorKind};
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::ptr::null;

use petalfall_release::ui_language::UiLanguage;
use windows_sys::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_SHARING_VIOLATION, ERROR_SUCCESS, WIN32_ERROR,
};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
    RmStartSession,
};

/// 照 NSIS 覆盖文件的方式打开一次：写权限、只让别人读。不截断，开了就关。文件不在时没有什么可占的。
pub fn open_for_overwrite(path: &Path) -> io::Result<()> {
    match OpenOptions::new()
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
    {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// 只有共享冲突算被占用。只读属性 NSIS 自己会去掉，没有权限时它的退出码另有一条路查原因，都不在这里拦。
pub fn is_in_use(err: &io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
}

/// 开着某个文件的进程。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    /// 重启管理器给的应用名。
    pub name: String,
}

impl Holder {
    pub fn text(&self, lang: UiLanguage) -> String {
        let Self { pid, name } = self;
        match lang {
            UiLanguage::ZhCn => format!("{name}（进程 {pid}）"),
            UiLanguage::EnUs => format!("{name} (process {pid})"),
            UiLanguage::ZhTw => format!("{name}（處理程序 {pid}）"),
        }
    }
}

struct Session(u32);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: 句柄来自成功的 RmStartSession，只在这里结束一次
        unsafe { RmEndSession(self.0) };
    }
}

fn check(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// 问重启管理器谁开着这个文件。
pub fn holders(path: &Path) -> io::Result<Vec<Holder>> {
    let mut handle = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: 两个出参都指向活着的本地变量，key 的长度是接口要求的 CCH_RM_SESSION_KEY + 1
    check(unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) })?;
    let session = Session(handle);

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(once(0)).collect();
    let files = [wide.as_ptr()];
    // SAFETY: files 里是一个以 0 结尾、活到调用返回的宽字符串；应用与服务两组的数量都是 0
    check(unsafe { RmRegisterResources(session.0, 1, files.as_ptr(), 0, null(), 0, null()) })?;

    let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
    loop {
        let mut needed = 0;
        let mut filled = infos.capacity() as u32;
        let mut reboot_reasons = 0;
        // SAFETY: infos 的容量不小于 filled，重启管理器至多写 filled 项，并把实际写的项数写回 filled
        let status = unsafe {
            RmGetList(
                session.0,
                &mut needed,
                &mut filled,
                infos.as_mut_ptr(),
                &mut reboot_reasons,
            )
        };
        if status == ERROR_MORE_DATA {
            // 两次调用之间占用者可能又多了，照它新报的数再要一次
            infos.reserve(needed as usize);
            continue;
        }
        check(status)?;
        // SAFETY: 调用成功时前 filled 项已由重启管理器写好
        unsafe { infos.set_len(filled as usize) };
        break;
    }

    Ok(infos
        .iter()
        .map(|info| {
            let name = &info.strAppName;
            let end = name
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(name.len());
            Holder {
                pid: info.Process.dwProcessId,
                name: String::from_utf16_lossy(&name[..end]),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::process::{Command, Stdio};

    use super::*;

    fn installed_exe() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Petalfall.exe");
        fs::write(&path, b"old exe").unwrap();
        (dir, path)
    }

    #[test]
    fn a_reader_that_denies_writers_puts_the_file_in_use_until_it_lets_go() {
        let (_dir, path) = installed_exe();
        let reader = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        let err = open_for_overwrite(&path).unwrap_err();

        assert!(is_in_use(&err), "{err}");
        drop(reader);
        open_for_overwrite(&path).unwrap();
    }

    #[test]
    fn a_reader_that_lets_others_write_is_not_in_the_way() {
        // std 默认的打开方式读、写、删都让，NSIS 在这种读者旁边照样覆盖得了
        let (_dir, path) = installed_exe();
        let _reader = File::open(&path).unwrap();

        open_for_overwrite(&path).unwrap();
    }

    #[test]
    fn the_probe_leaves_the_contents_and_the_timestamp_alone() {
        let (_dir, path) = installed_exe();
        let before = fs::metadata(&path).unwrap().modified().unwrap();

        open_for_overwrite(&path).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"old exe");
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_file_that_is_not_there_is_not_in_use() {
        let dir = tempfile::tempdir().unwrap();

        open_for_overwrite(&dir.path().join("Petalfall.exe")).unwrap();
        open_for_overwrite(&dir.path().join("没有的目录").join("Petalfall.exe")).unwrap();
    }

    #[test]
    fn a_read_only_file_is_refused_without_counting_as_in_use() {
        let (_dir, path) = installed_exe();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();

        let err = open_for_overwrite(&path).unwrap_err();

        assert!(!is_in_use(&err), "{err}");
        // 临时目录收尾时要删得掉
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
    }

    #[test]
    fn the_restart_manager_names_the_process_holding_the_file() {
        // 子进程把这个文件当标准输出拿着，标准输入的管道开着时一直等输入
        let (_dir, path) = installed_exe();
        let cmd = Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        let mut child = Command::new(cmd)
            .args(["/d", "/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(OpenOptions::new().append(true).open(&path).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let found = holders(&path);

        drop(child.stdin.take());
        child.wait().unwrap();
        let found = found.unwrap();
        let holder = found
            .iter()
            .find(|holder| holder.pid == child.id())
            .unwrap_or_else(|| panic!("没有列出子进程 {}：{found:?}", child.id()));
        assert!(!holder.name.is_empty());
    }

    #[test]
    fn a_file_nobody_has_open_has_no_holders() {
        let (_dir, path) = installed_exe();

        assert_eq!(holders(&path).unwrap(), []);
    }
}
