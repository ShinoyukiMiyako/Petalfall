//! 界面缩放：把外观里的 ui_scale 落到 WebView 的页面缩放与主窗口的最小客户区上。
//!
//! 缩放由后端设到 WebView 上，不交给前端：启动摆窗口时就要用放大后的最小尺寸，那时前端还没加载；在 setup 里、
//! 前端加载之前设好，首帧就是最终缩放。WebView2 的缩放比例跨导航保留，渲染进程重载后仍在。
//!
//! 最小客户区按同一倍率放大：页面放大后，配置里的最小尺寸排不下按最小宽度设计的版面。放大后当前屏的工作区装不下
//! 新的最小尺寸时拒绝写入（[`check_fits`]），100% 恒可选。
//!
//! tao 设最小尺寸时会按当前尺寸把窗口重设一次，顺带把最大化的窗口还原成常态。所以窗口最大化或最小化着时只设
//! 缩放，最小尺寸等窗口回到常态时再补设。

use std::sync::{Mutex, MutexGuard, Once, PoisonError};

use petalfall_core::UiScale;
use serde_json::json;
use tauri::{LogicalSize, WebviewWindow, WindowEvent};

use crate::commands::error::code;
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::window_state::{self, Frame, Screen};

/// 按倍率放大的最小客户区（逻辑像素）。
pub fn scaled_min_size(base: (f64, f64), scale: UiScale) -> (f64, f64) {
    let factor = scale.factor();
    (base.0 * factor, base.1 * factor)
}

/// 放大后的最小客户区能否整个放进这块屏的工作区（物理像素按屏的缩放换算）。100% 恒为 true。
pub fn fits(base: (f64, f64), scale: UiScale, screen: &Screen) -> bool {
    // 比配置的最小尺寸还小的屏由摆位的「最小尺寸优先」规则处理，不能因此连默认档都选不回去
    if scale == UiScale::P100 {
        return true;
    }
    let (width, height) = scaled_min_size(base, scale);
    // 与摆位（window_state::place）一样按四舍五入后的物理像素比
    (width * screen.scale).round() <= f64::from(screen.work.width)
        && (height * screen.scale).round() <= f64::from(screen.work.height)
}

/// 写入前的检查：取窗口当前所在的屏，取不到用主屏，都取不到报 internal；放不下报 invalid_argument。
pub fn check_fits(window: &WebviewWindow, scale: UiScale) -> Result<(), CommandError> {
    // 100% 不必查屏：查屏失败也不该挡住退回默认档
    if scale == UiScale::P100 {
        return Ok(());
    }
    let monitor = match window.current_monitor().map_err(check_error)? {
        Some(monitor) => monitor,
        None => window
            .primary_monitor()
            .map_err(check_error)?
            .ok_or_else(|| {
                CommandError::new(
                    code::INTERNAL,
                    "无法检查界面缩放：未找到窗口所在的显示器与主显示器",
                )
            })?,
    };
    let screen = Screen::from(&monitor);
    let base = window_state::base_min_size(window);
    if fits(base, scale, &screen) {
        return Ok(());
    }
    tracing::info!(
        percent = scale.percent(),
        ?base,
        ?screen,
        "当前屏的工作区放不下放大后的最小窗口，拒绝这档界面缩放"
    );
    Err(too_large(scale))
}

/// 放大后的最小窗口放不进当前屏。detail：`reason` 为 `scale_too_large`，`percent` 是被拒的那档。
pub(crate) fn too_large(scale: UiScale) -> CommandError {
    let percent = scale.percent();
    CommandError::invalid_argument(format!(
        "当前显示器的可用区域不足，无法按 {percent}% 显示界面。请选择较小的缩放比例。"
    ))
    .with_detail(json!({ "field": "ui_scale", "reason": "scale_too_large", "percent": percent }))
}

fn check_error(err: tauri::Error) -> CommandError {
    CommandError::new(code::INTERNAL, format!("无法检查界面缩放：{err}"))
}

/// 只在 UI 线程上调用：set_zoom(factor)、set_min_size(放大后的最小尺寸)，非最大化时把客户区夹回当前屏工作区。
pub fn apply(window: &WebviewWindow, scale: UiScale) -> tauri::Result<()> {
    window.set_zoom(scale.factor())?;
    let min = scaled_min_size(window_state::base_min_size(window), scale);
    match window_state::capture(window)? {
        Frame::Normal { .. } => {
            // 常态下当场设上，之前没补设的那档作废
            *deferred_min() = None;
            enforce_min_size(window, min)?;
            tracing::info!(percent = scale.percent(), ?min, "界面缩放已设到主窗口");
        }
        Frame::Maximized | Frame::Minimized => {
            *deferred_min() = Some(min);
            watch_for_normal(window);
            tracing::info!(
                percent = scale.percent(),
                ?min,
                "界面缩放已设到主窗口，窗口不在常态，最小尺寸等回到常态时补设"
            );
        }
    }
    Ok(())
}

/// 命令层用：持模块内的串行锁，读门面此刻的 ui_scale（读完即放读锁），在 UI 线程上 apply 并等结果。
///
/// 连续切换时每次写入落盘后各调一次；串行锁加「读当前值再下发」保证最后设到窗口上的是最后落盘的那档。
/// 不持门面锁等 UI 线程：UI 线程上的退出流程会拿门面锁，持锁等它会互锁。
pub async fn apply_latest(facade: &Facade, window: &WebviewWindow) -> Result<(), CommandError> {
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _serial = SERIAL.lock().await;
    let scale = facade.read().await.appearance().ui_scale;
    let (done, applied) = tokio::sync::oneshot::channel();
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            if let Err(Err(err)) = done.send(apply(&target, scale)) {
                tracing::warn!(error = %err, "设置界面缩放失败，调用方已不再等结果");
            }
        })
        .map_err(apply_error)?;
    // 回调没跑就被丢掉，只会是事件循环已经退出
    applied
        .await
        .map_err(|_| {
            CommandError::new(
                code::INTERNAL,
                "界面缩放已保存，将在下次启动时生效；应用到当前窗口失败：事件循环已退出",
            )
        })?
        .map_err(apply_error)
}

/// 设到窗口上只在窗口已销毁或事件循环已退出时失败；档位此时已经落盘，下次启动照样生效。
fn apply_error(err: tauri::Error) -> CommandError {
    CommandError::new(
        code::INTERNAL,
        format!("界面缩放已保存，将在下次启动时生效；应用到当前窗口失败：{err}"),
    )
}

/// 设最小客户区，再把客户区夹回所在屏的工作区：窗口比新最小尺寸小时 tao 当场让系统撑大它，撑大是往右下长的，
/// 可能撑出工作区。
fn enforce_min_size(window: &WebviewWindow, min: (f64, f64)) -> tauri::Result<()> {
    window.set_min_size(Some(LogicalSize::new(min.0, min.1)))?;
    window_state::keep_inside_work_area(window, min)
}

/// 窗口最大化或最小化着时还没设上的最小客户区（逻辑像素），窗口回到常态时补设。
static DEFERRED_MIN: Mutex<Option<(f64, f64)>> = Mutex::new(None);

fn deferred_min() -> MutexGuard<'static, Option<(f64, f64)>> {
    // 锁里只有赋值与取值，不会在持锁时 panic；真中毒了里面的值也还是完整的
    DEFERRED_MIN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 装一次窗口事件监听：窗口回到常态时补设还没设上的最小客户区。窗口事件在 UI 线程上分发。
fn watch_for_normal(window: &WebviewWindow) {
    static WATCHING: Once = Once::new();
    WATCHING.call_once(|| {
        let target = window.clone();
        window.on_window_event(move |event| {
            if !matches!(event, WindowEvent::Resized(_)) || deferred_min().is_none() {
                return;
            }
            match window_state::capture(&target) {
                Ok(Frame::Normal { .. }) => {}
                Ok(Frame::Maximized | Frame::Minimized) => return,
                Err(err) => {
                    tracing::error!(
                        error = %err,
                        "读取主窗口状态失败，界面缩放的最小尺寸等窗口下次变化时再补设"
                    );
                    return;
                }
            }
            let Some(min) = deferred_min().take() else {
                return;
            };
            match enforce_min_size(&target, min) {
                Ok(()) => tracing::info!(?min, "窗口回到常态，补设了界面缩放的最小尺寸"),
                Err(err) => tracing::error!(
                    error = %err,
                    ?min,
                    "窗口回到常态后补设界面缩放的最小尺寸失败"
                ),
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_state::Rect;

    const BASE: (f64, f64) = (960.0, 640.0);

    fn screen(width: u32, height: u32, scale: f64) -> Screen {
        Screen {
            work: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            scale,
        }
    }

    #[test]
    fn min_size_grows_with_the_scale() {
        assert_eq!(scaled_min_size(BASE, UiScale::P100), (960.0, 640.0));
        assert_eq!(scaled_min_size(BASE, UiScale::P125), (1200.0, 800.0));
        assert_eq!(scaled_min_size(BASE, UiScale::P150), (1440.0, 960.0));
        // 1.1 在二进制里不是精确值，乘出来差一点点
        let (width, height) = scaled_min_size(BASE, UiScale::P110);
        assert_eq!((width.round(), height.round()), (1056.0, 704.0));
    }

    /// 1366x768、任务栏 40：工作区 1366x728、缩放 1.0。110% 要 1056x704，放得下；125% 要 1200x800，高度不够。
    #[test]
    fn small_laptop_takes_110_but_not_125() {
        let small = screen(1366, 728, 1.0);
        assert!(fits(BASE, UiScale::P100, &small));
        assert!(fits(BASE, UiScale::P110, &small));
        assert!(!fits(BASE, UiScale::P125, &small));
        assert!(!fits(BASE, UiScale::P150, &small));
    }

    /// 1920x1080 加 125% 系统缩放、任务栏 40：工作区 1920x1040 物理像素。125% 要 1500x1000 物理像素，放得下；
    /// 150% 要 1800x1200，高度不够。
    #[test]
    fn full_hd_at_125_percent_system_scale_takes_125_but_not_150() {
        let laptop = screen(1920, 1040, 1.25);
        assert!(fits(BASE, UiScale::P110, &laptop));
        assert!(fits(BASE, UiScale::P125, &laptop));
        assert!(!fits(BASE, UiScale::P150, &laptop));
    }

    /// 比配置的最小尺寸还小的屏：100% 照样可选，放大的档位都不行。
    #[test]
    fn default_scale_is_always_allowed() {
        let tiny = screen(800, 560, 1.0);
        assert!(fits(BASE, UiScale::P100, &tiny));
        assert!(!fits(BASE, UiScale::P110, &tiny));
    }

    /// 正好等于放大后的最小尺寸算放得下，少一个物理像素就不行。
    #[test]
    fn exact_fit_counts_as_fitting() {
        assert!(fits(BASE, UiScale::P125, &screen(1200, 800, 1.0)));
        assert!(!fits(BASE, UiScale::P125, &screen(1200, 799, 1.0)));
        assert!(!fits(BASE, UiScale::P125, &screen(1199, 800, 1.0)));
    }
}
