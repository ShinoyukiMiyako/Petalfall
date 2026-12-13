//! 在标题栏上很快点一下之后，窗口还要能拖动。
//!
//! 拖动区的按下要经网页、IPC 才到窗口层，触控板轻点或界面正忙时，拖动请求到的时候鼠标已经松开，系统不进移动
//! 循环，也就没有 `WM_EXITSIZEMOVE`。窗口层（tao 0.38）发起拖动时记下「正在拖」，只在收到这条消息时清掉，
//! 标志还在就不再理会后面的拖动请求：标题栏从此拖不动，直到拖一次窗口边缘。
//!
//! 移动循环在 `WM_NCLBUTTONDOWN` 的默认处理里跑完才返回，所以返回之后补一条 `WM_EXITSIZEMOVE` 总是对的：
//! 没进循环时清掉标志，正常拖完时标志已经清过，多收一条什么也不做。

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{WM_EXITSIZEMOVE, WM_NCLBUTTONDOWN};

const SUBCLASS_ID: usize = 1;

/// 给主窗口装上。要在创建窗口的线程上调，setup 就在那个线程上跑。
pub fn install(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    if !subclass(window.hwnd()?) {
        tracing::error!("没能接管标题栏的拖动收尾，快速点一下标题栏之后窗口可能拖不动");
    }
    Ok(())
}

fn subclass(hwnd: HWND) -> bool {
    // SAFETY: 过程是静态函数，不带数据，窗口活多久都有效；句柄无效或不在所属线程上时返回 FALSE
    unsafe { SetWindowSubclass(hwnd, Some(end_drag), SUBCLASS_ID, 0) }.as_bool()
}

unsafe extern "system" fn end_drag(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: 参数原样来自系统对这个窗口的调用；窗口在移动循环里被销毁时，后一次调用返回 0
    unsafe {
        let result = DefSubclassProc(hwnd, message, wparam, lparam);
        if message == WM_NCLBUTTONDOWN {
            DefSubclassProc(hwnd, WM_EXITSIZEMOVE, WPARAM(0), LPARAM(0));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, HTCAPTION, HWND_MESSAGE, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_NCLBUTTONUP,
    };

    use super::*;

    thread_local!(static SEEN: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) });

    /// 顶替窗口层：记下收到的消息。按下不交给系统，等于鼠标已经松开、没进移动循环。
    unsafe extern "system" fn record(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        SEEN.with_borrow_mut(|seen| seen.push(message));
        if message == WM_NCLBUTTONDOWN {
            return LRESULT(0);
        }
        // SAFETY: 参数原样来自系统对这个窗口的调用
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    /// 没进移动循环的那次拖动也要让窗口层收到收尾；别的消息不带出收尾。
    #[test]
    fn a_drag_that_never_started_is_still_ended() {
        // SAFETY: 只收消息的窗口，建、用、销毁都在这个线程上
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap();
            assert!(SetWindowSubclass(hwnd, Some(record), SUBCLASS_ID + 1, 0).as_bool());
            assert!(subclass(hwnd));

            let caption = Some(WPARAM(HTCAPTION as usize));
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, caption, None);
            SendMessageW(hwnd, WM_NCLBUTTONUP, caption, None);
            assert_eq!(
                SEEN.take(),
                [WM_NCLBUTTONDOWN, WM_EXITSIZEMOVE, WM_NCLBUTTONUP]
            );
            DestroyWindow(hwnd).unwrap();
        }
    }
}
