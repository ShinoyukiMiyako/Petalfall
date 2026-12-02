//! 宿主与内置 JS 运行时模块之间的二进制接口。
//!
//! 这是内部接口：两侧随同一份源码一起编译、一起发布，可以随时改，不对外承诺。设成 `pub`
//! 只为让门槛测试与调试工具读这些常量。插件作者面对的契约是 `contract/petalfall.d.ts`。
//!
//! 导入（模块名 [`IMPORT_MODULE`]）：
//!
//! | 名 | 签名 | 语义 |
//! | --- | --- | --- |
//! | `host_call` | `(call_id: i32, req_ptr: i32, req_len: i32) -> i32` | 把一次宿主调用排进队列，`req` 是 UTF-8 JSON `{"method","args"}`。返回 [`HOST_CALL_QUEUED`]，或在队列已满、请求超长时返回 [`HOST_CALL_REJECTED`]，JS 侧立即以 `rate_limited` 或 `invalid_argument` 拒绝 |
//! | `interrupt` | `() -> i32` | QuickJS 的中断回调调用它；返回 [`INTERRUPT_NOW`] 要求立刻中断（沙箱内时间超预算或已取消） |
//! | `now_ms` | `() -> f64` | 墙钟毫秒，`Date.now()` 与 `performance.now()` 用 |
//! | `log` | `(level: i32, ptr: i32, len: i32)` | console 输出；level 见 `LOG_*` |
//!
//! 导出：
//!
//! | 名 | 签名 | 语义 |
//! | --- | --- | --- |
//! | `memory` | 线性内存 | 声明的最大值 64 MiB |
//! | `_initialize` | `()` | reactor 模型的初始化，实例化后先调一次 |
//! | `pf_alloc` | `(len: i32) -> i32` | 宿主写入前申请；0 表示内存不足 |
//! | `pf_free` | `(ptr: i32)` | |
//! | `pf_boot` | `(cfg_ptr: i32, cfg_len: i32) -> i32` | `cfg` 为 `{"pluginId","apiLevel","capabilities":[...],"experimental":bool,"randomSeed":u32,"jsHeapLimit":bytes}`：建 JSRuntime 与 JSContext、设堆上限与中断回调、求值 prelude、关掉 eval |
//! | `pf_load` | `(src_ptr: i32, src_len: i32) -> i32` | 把 main.js 作为 ES 模块求值，取导出的 `activate` 以 `ctx` 调用，等它返回的 Promise 落定；不许 `import` 别的模块 |
//! | `pf_dispatch` | `(req_ptr: i32, req_len: i32) -> i32` | `req` 为 `{"kind":"render"\|"event"\|"command","target":"<id>","instanceId":string\|null,"event":{"action","payload"}\|null}` |
//! | `pf_resolve` | `(call_id: i32, ok: i32, json_ptr: i32, json_len: i32) -> i32` | 落定一次宿主调用的 Promise（`ok` 为 [`RESOLVE_OK`] 时是结果 JSON，为 [`RESOLVE_ERR`] 时是 `HostError` 的 JSON），然后跑完待执行的微任务 |
//! | `pf_output_ptr`、`pf_output_len` | `() -> i32` | 最近一次落定的输出 |
//!
//! `pf_boot`、`pf_load`、`pf_dispatch`、`pf_resolve` 返回 `STATUS_*` 之一。每个实例同一时刻只有一个
//! 顶层调用，`pf_resolve` 的状态说的就是它。
//!
//! 调用循环：
//!
//! ```text
//! status = pf_dispatch(req)                       // 在阻塞线程池里跑
//! loop:
//!   SETTLED_OK / SETTLED_ERR / PROTOCOL → 结束
//!   INTERRUPTED → 按原因判 Timeout 或 Cancelled，实例作废
//!   OUT_OF_MEMORY 或 trap → OutOfMemory / Trap，实例作废
//!   PENDING → 取出本步排进队列的宿主调用；逐个 from_wire → Grants::check → 限频 →
//!             settings 由运行时直接答，其余并发交给 HostServices::call →
//!             对每个结果调 pf_resolve，取最后一次的状态继续 loop
//! ```

pub const IMPORT_MODULE: &str = "petalfall";
pub const IMPORTS: &[&str] = &["host_call", "interrupt", "log", "now_ms"];
pub const EXPORTS: &[&str] = &[
    "memory",
    "_initialize",
    "pf_alloc",
    "pf_free",
    "pf_boot",
    "pf_load",
    "pf_dispatch",
    "pf_resolve",
    "pf_output_ptr",
    "pf_output_len",
];

/// 输出：处理函数返回值的 JSON（渲染与事件是界面树或 `null`，命令与激活是 `null`）。
pub const STATUS_SETTLED_OK: i32 = 0;
/// 输出：无。队列里有宿主调用，当前顶层调用的 Promise 未落定。
pub const STATUS_PENDING: i32 = 1;
/// 输出：`{"message","stack"}`。
pub const STATUS_SETTLED_ERR: i32 = 2;
/// 输出：无。
pub const STATUS_INTERRUPTED: i32 = 3;
/// 输出：无。
pub const STATUS_OUT_OF_MEMORY: i32 = 4;
/// 输出：`{"reason","kind"?,"id"?}`；`reason` 为 [`PROTOCOL_HANDLER_MISSING`] 时带 `kind`、`id`。
pub const STATUS_PROTOCOL: i32 = 5;

/// `STATUS_PROTOCOL` 输出里表示「插件没登记这个处理函数」的 `reason`。
pub const PROTOCOL_HANDLER_MISSING: &str = "handler_missing";

/// `host_call` 的返回值：已排队。
pub const HOST_CALL_QUEUED: i32 = 0;
/// `host_call` 的返回值：队列已满或请求超长，没有排队。
pub const HOST_CALL_REJECTED: i32 = 1;

/// `interrupt` 的返回值：继续执行。
pub const INTERRUPT_CONTINUE: i32 = 0;
/// `interrupt` 的返回值：立刻中断。
pub const INTERRUPT_NOW: i32 = 1;

/// `pf_resolve` 的 `ok` 参数。
pub const RESOLVE_ERR: i32 = 0;
pub const RESOLVE_OK: i32 = 1;

/// `log` 导入的 `level` 参数。
pub const LOG_DEBUG: i32 = 0;
pub const LOG_INFO: i32 = 1;
pub const LOG_WARN: i32 = 2;
pub const LOG_ERROR: i32 = 3;
