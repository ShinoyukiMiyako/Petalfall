//! 往系统剪贴板放一张图片：`CF_DIB` 给多数程序，另放一份「PNG」格式给认它的程序（浏览器、聊天软件），像素不经转换。
//! 位图由 petalfall-core 的 `clipboard_image` 备好，这里只做系统调用。

use std::time::Duration;

use petalfall_core::ClipboardImage;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_DIB;

/// 别的程序（剪贴板历史、远程桌面）正开着剪贴板时打不开，隔一会儿再试；这么多次之后仍打不开才报错。
const OPEN_ATTEMPTS: u32 = 10;
const OPEN_RETRY: Duration = Duration::from_millis(30);

/// 换掉剪贴板里原有的内容。`owner` 是主窗口：文档要求设数据前打开剪贴板时给出所属窗口。
/// 会等别的程序放开剪贴板，在阻塞线程上调用。
pub fn put_image(owner: HWND, image: &ClipboardImage) -> Result<(), String> {
    let _open = Opened::open(owner)?;
    // SAFETY: 剪贴板已由本线程打开，Opened 落下时关闭。
    unsafe { EmptyClipboard() }.map_err(|err| format!("清空剪贴板失败：{err}"))?;
    put(CF_DIB.0.into(), &image.dib)?;
    if let Some(png) = &image.png {
        // SAFETY: 参数是静态的以 NUL 结尾的宽字符串。
        let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
        if format == 0 {
            return Err(format!(
                "登记 PNG 剪贴板格式失败：{}",
                windows::core::Error::from_thread()
            ));
        }
        put(format, png)?;
    }
    Ok(())
}

/// 打开着的剪贴板，落下时关闭。
struct Opened;

impl Opened {
    fn open(owner: HWND) -> Result<Self, String> {
        let mut attempt = 1;
        loop {
            // SAFETY: owner 是本进程主窗口的句柄，只用来标记剪贴板的所属。
            match unsafe { OpenClipboard(Some(owner)) } {
                Ok(()) => return Ok(Opened),
                Err(err) if attempt >= OPEN_ATTEMPTS => {
                    return Err(format!("剪贴板正被其他程序占用，无法打开：{err}"));
                }
                Err(_) => {
                    attempt += 1;
                    std::thread::sleep(OPEN_RETRY);
                }
            }
        }
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: 只在本线程成功打开之后才有 Opened。
        if let Err(err) = unsafe { CloseClipboard() } {
            tracing::warn!(error = %err, "关闭剪贴板失败");
        }
    }
}

/// 把一段字节拷进可移动的全局内存交给剪贴板；交出去之后内存归系统，失败时自己释放。
fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
    // SAFETY: 分配、加锁、拷贝、解锁都对着这次分配的块；拷贝长度就是分配的长度。
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
        .map_err(|err| format!("为剪贴板分配 {} 字节失败：{err}", bytes.len()))?;
    let filled = unsafe { fill(memory, bytes) };
    let handed = filled.and_then(|()| {
        // SAFETY: 剪贴板已由本线程打开并清空；成功后内存归系统，不再由本进程释放。
        unsafe { SetClipboardData(format, Some(HANDLE(memory.0))) }
            .map(|_| ())
            .map_err(|err| format!("写入剪贴板失败：{err}"))
    });
    if handed.is_err() {
        // SAFETY: 没交出去的块仍归本进程。
        if let Err(err) = unsafe { GlobalFree(Some(memory)) } {
            tracing::warn!(error = %err, "释放剪贴板内存失败");
        }
    }
    handed
}

/// 加锁、拷贝、解锁。
///
/// # Safety
/// `memory` 是 [`GlobalAlloc`] 以 `bytes.len()` 分配的可移动块。
unsafe fn fill(memory: HGLOBAL, bytes: &[u8]) -> Result<(), String> {
    let target = unsafe { GlobalLock(memory) };
    if target.is_null() {
        return Err(format!(
            "锁定剪贴板内存失败：{}",
            windows::core::Error::from_thread()
        ));
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len()) };
    // 解锁后计数归零时也返回「失败」，错误码却是成功：只有错误码不是成功时才是真的失败
    match unsafe { GlobalUnlock(memory) } {
        Err(err) if err.code().is_err() => Err(format!("解锁剪贴板内存失败：{err}")),
        _ => Ok(()),
    }
}
