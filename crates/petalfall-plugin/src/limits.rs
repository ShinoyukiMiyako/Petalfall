//! 插件的全部限额。运行时、宿主与清单、界面的校验都从这里取值，不各写一份。

use std::time::Duration;

/// 每个插件实例的线性内存上限（WASM 侧硬上限，超了这次调用终止）。
pub const MEMORY_LIMIT_BYTES: u64 = 64 << 20;
/// 交给 QuickJS 的堆上限：比线性内存上限低一截，先在 JS 里抛内存不足。
pub const JS_HEAP_LIMIT_BYTES: u64 = 56 << 20;

// 沙箱内执行时间的预算，不含等宿主 I/O 的时间；超了这次调用失败、实例作废。
// 按墙钟算的话，事件处理里等一次 8 秒超时的联网请求必然超出 2 秒的渲染预算；
// 联网本身另有单次上限与限频，链式等待由下面的墙钟上限兜住。
/// 面板渲染与面板事件。
pub const RENDER_BUDGET: Duration = Duration::from_secs(2);
pub const COMMAND_BUDGET: Duration = Duration::from_secs(10);
pub const ACTIVATE_BUDGET: Duration = Duration::from_secs(2);
/// 一次调用从发起到落定的墙钟上限，含等宿主 I/O。
pub const CALL_WALL_LIMIT: Duration = Duration::from_secs(60);

pub const FETCH_PER_MINUTE: u32 = 60;
pub const FETCH_MAX_RESPONSE_BYTES: u64 = 16 << 20;
pub const FETCH_MAX_TIMEOUT: Duration = Duration::from_secs(30);
pub const FETCH_DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
pub const FETCH_MAX_BODY_BYTES: usize = 1 << 20;

pub const STORAGE_GLOBAL_BYTES: u64 = 1 << 20;
pub const STORAGE_INSTANCE_BYTES: u64 = 256 << 10;
pub const STORAGE_KEY_MAX_BYTES: usize = 128;

pub const VIEW_MAX_BYTES: usize = 512 << 10;
pub const VIEW_MAX_NODES: usize = 2000;
pub const VIEW_MAX_DEPTH: usize = 12;
pub const VIEW_MAX_STRING_BYTES: usize = 4 << 10;
pub const EVENT_PAYLOAD_MAX_BYTES: usize = 4 << 10;

pub const NOTIFY_PER_MINUTE: u32 = 3;
pub const NOTIFY_MAX_CHARS: usize = 200;

pub const MANIFEST_MAX_BYTES: usize = 64 << 10;
pub const MAIN_JS_MAX_BYTES: usize = 2 << 20;

/// 一次调用里同时在等的宿主调用上限；超了的 JS 侧立即以 rate_limited 拒绝。
pub const MAX_PENDING_HOST_CALLS: usize = 64;
/// 单次宿主调用请求 JSON 的上限（storage.set 的值、fetch 的请求体都在里面）。
pub const HOST_CALL_MAX_BYTES: usize = (1 << 20) + (16 << 10);

/// 插件管理用：5 分钟内 3 次算崩溃即停用。
pub const CRASH_LIMIT: u32 = 3;
pub const CRASH_WINDOW: Duration = Duration::from_secs(5 * 60);
/// 插件管理用：10 分钟无调用释放实例。
pub const IDLE_RELEASE: Duration = Duration::from_secs(10 * 60);
