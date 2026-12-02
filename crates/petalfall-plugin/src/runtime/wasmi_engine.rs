//! wasmi 上的沙箱：编译一次的模块、每个插件一个 Store 与实例、4 个宿主导入，以及按步执行导出函数。
//!
//! 一步是一次从宿主进入模块、再返回宿主的同步执行（激活、派发、落定一批宿主调用），总在阻塞线程池里跑。
//! 沙箱内用时只在步内累计；步与步之间等宿主 I/O 的时间不计。
//!
//! 打断执行有两条路。主路是 `interrupt` 导入：QuickJS 每执行一定数量的字节码就调一次中断回调。
//! 但它按字节码条数计、不按时间计，循环体里是一次很重的内置函数（大对象的 JSON 序列化、垃圾回收）时，
//! 两次回调之间可以隔很久（大对象 JSON 往返的死循环实测十分钟都没等到一次回调）。
//! 兜底的是燃料：执行按片给燃料（[`FUEL_SLICE`]），一片用完回到宿主，查一次预算、墙钟与取消，
//! 没到限就续一片。
//!
//! 不用「一步给够整份预算的燃料」：wasmi 按块计费，进块时一次扣掉整块的指令数，QuickJS 的解释器循环
//! 每派发一条字节码都要穿过几百个嵌套块。release 构建实测，JS 死循环每毫秒耗燃料约 6 亿，
//! 大对象 JSON 往返（几乎全在 C 代码里）每毫秒约 460 万，差一百多倍：按解释器标定的总量，
//! C 代码要多跑几分钟才耗尽；按 C 代码标定，正常的 JS 十几毫秒就被误杀。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;
use wasmi::errors::{LimiterError, MemoryError};
use wasmi::{
    AsContext, Caller, Config, CustomFuelCosts, Engine, ExternType, FuncType, Linker, Memory,
    Module, ResourceLimiter, Store, StoreLimits, StoreLimitsBuilder, TrapCode, TypedFunc,
    TypedResumableCall, ValType, WasmParams, WasmResults,
};

use super::{CallError, ModuleError};
use crate::abi;
use crate::host::LogLevel;
use crate::limits;

/// 一片执行的燃料。片越小，不经中断回调的 C 代码超限后停得越快；片越大，回宿主查时钟的开销越小。
///
/// 测法：`cargo test --release -p petalfall-plugin --lib -- --ignored --nocapture fuel_slices`，
/// 分别让 JS 死循环与大对象 JSON 往返的死循环跑满渲染预算，打印每片的平均耗时。
/// 一千万一片时实测解释器每片 17 微秒、JSON 往返每片 2.2 毫秒；取五千万，C 代码超限后最多多跑十毫秒上下，
/// 解释器每片八十多微秒，续片的开销摊薄到可以忽略。
pub(super) const FUEL_SLICE: u64 = 50_000_000;

/// 编译好的模块与接好 4 个宿主导入的链接器。所有插件实例共享。
pub(super) struct CompiledModule {
    engine: Engine,
    module: Module,
    linker: Linker<SandboxState>,
}

fn sig(params: &[ValType], results: &[ValType]) -> FuncType {
    FuncType::new(params.iter().copied(), results.iter().copied())
}

const I32: ValType = ValType::I32;

fn import_signature(name: &str) -> Option<FuncType> {
    Some(match name {
        "host_call" => sig(&[I32, I32, I32], &[I32]),
        "interrupt" => sig(&[], &[I32]),
        "log" => sig(&[I32, I32, I32], &[]),
        "now_ms" => sig(&[], &[ValType::F64]),
        _ => return None,
    })
}

/// `memory` 之外的导出的签名；`memory` 单独核对种类。
fn export_signature(name: &str) -> Option<FuncType> {
    Some(match name {
        "_initialize" => sig(&[], &[]),
        "pf_alloc" => sig(&[I32], &[I32]),
        "pf_free" => sig(&[I32], &[]),
        "pf_boot" | "pf_load" | "pf_dispatch" => sig(&[I32, I32], &[I32]),
        "pf_resolve" => sig(&[I32, I32, I32, I32], &[I32]),
        "pf_output_ptr" | "pf_output_len" => sig(&[], &[I32]),
        _ => return None,
    })
}

impl CompiledModule {
    pub(super) fn compile(wasm: &[u8]) -> Result<Self, ModuleError> {
        let mut config = Config::default();
        // 中断回调按时间打断 JS；燃料兜住不经中断回调的 C 代码长循环（wasmi 没有跨线程打断执行的接口）。
        config.consume_fuel(true);
        // 惰性翻译只发生一次且耗时已计入沙箱时钟；把翻译/校验的燃料成本置零，避免在剩余燃料较低时触发 wasmi 不可恢复的燃料报错。
        config.fuel_cost(CustomFuelCosts {
            bytes_copied_per_fuel: 64,
            fuel_per_bytes_translated: 0,
            fuel_per_bytes_validated: 0,
        });
        // 编译模式用默认的惰性翻译：加载时只校验，函数第一次被调用时才翻译，首次激活不用等整个引擎翻译完。
        let engine = Engine::new(&config);
        let module = Module::new(&engine, wasm).map_err(|err| ModuleError::Invalid {
            reason: err.to_string(),
        })?;
        check_imports(&module)?;
        check_exports(&module)?;
        let linker = host_linker(&engine);
        Ok(Self {
            engine,
            module,
            linker,
        })
    }

    pub(super) fn imports(&self) -> Vec<(String, String)> {
        self.module
            .imports()
            .map(|import| (import.module().to_owned(), import.name().to_owned()))
            .collect()
    }

    pub(super) fn exports(&self) -> Vec<String> {
        self.module
            .exports()
            .map(|export| export.name().to_owned())
            .collect()
    }
}

fn check_imports(module: &Module) -> Result<(), ModuleError> {
    let found: Vec<(String, String)> = module
        .imports()
        .map(|import| (import.module().to_owned(), import.name().to_owned()))
        .collect();
    let mut names: Vec<&str> = found
        .iter()
        .filter(|(module, _)| module == abi::IMPORT_MODULE)
        .map(|(_, name)| name.as_str())
        .collect();
    names.sort_unstable();
    let mut expected = abi::IMPORTS.to_vec();
    expected.sort_unstable();
    if found.len() != abi::IMPORTS.len() || names != expected {
        return Err(ModuleError::ImportMismatch { found });
    }
    for import in module.imports() {
        let expected = import_signature(import.name());
        let matches =
            matches!((import.ty(), &expected), (ExternType::Func(ty), Some(want)) if ty == want);
        if !matches {
            return Err(ModuleError::Invalid {
                reason: format!("导入 {} 的签名与宿主接口不符", import.name()),
            });
        }
    }
    Ok(())
}

fn check_exports(module: &Module) -> Result<(), ModuleError> {
    for &name in abi::EXPORTS {
        let Some(export) = module.exports().find(|export| export.name() == name) else {
            return Err(ModuleError::MissingExport {
                name: name.to_owned(),
            });
        };
        let matches = match (export.ty(), export_signature(name)) {
            (ExternType::Memory(_), None) => name == "memory",
            (ExternType::Func(ty), Some(want)) => *ty == want,
            _ => false,
        };
        if !matches {
            return Err(ModuleError::Invalid {
                reason: format!("导出 {name} 的类型与宿主接口不符"),
            });
        }
    }
    Ok(())
}

/// 宿主导入里的错误一律作 trap：它们只会因为运行时模块本身的缺陷出现，实例不再可信。
fn trap(message: String) -> wasmi::Error {
    wasmi::Error::new(message)
}

/// 线性内存里 `[ptr, ptr + len)` 的副本。指针与长度按 WASM 的无符号 32 位解释。
fn read_guest(
    ctx: impl AsContext,
    memory: Memory,
    ptr: i32,
    len: i32,
) -> Result<Vec<u8>, wasmi::Error> {
    let (start, len) = (ptr as u32 as usize, len as u32 as usize);
    let data = memory.data(&ctx);
    start
        .checked_add(len)
        .and_then(|end| data.get(start..end))
        .map(<[u8]>::to_vec)
        .ok_or_else(|| trap(format!("运行时模块给出的内存范围越界：{start} + {len}")))
}

/// 读取线性内存里 `[ptr, ptr + len)`：先核对完整范围不越界，但最多拷出 `max_bytes` 字节。
fn read_guest_capped(
    ctx: impl AsContext,
    memory: Memory,
    ptr: i32,
    len: i32,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), wasmi::Error> {
    let (start, len) = (ptr as u32 as usize, len as u32 as usize);
    let data = memory.data(&ctx);
    start
        .checked_add(len)
        .filter(|&end| end <= data.len())
        .ok_or_else(|| trap(format!("运行时模块给出的内存范围越界：{start} + {len}")))?;
    let copy_len = len.min(max_bytes);
    Ok((data[start..start + copy_len].to_vec(), len > max_bytes))
}

/// 裁掉按字节硬截断后末尾残留的不完整 UTF-8 字节序列。
fn trim_incomplete_utf8_tail(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    let scan = end.saturating_sub(3);
    for idx in (scan..end).rev() {
        if (bytes[idx] & 0b1100_0000) != 0b1000_0000 {
            let expected = match bytes[idx] {
                0x00..=0x7F => 1,
                0xC2..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF4 => 4,
                _ => 1,
            };
            if idx + expected > end {
                end = idx;
            }
            break;
        }
    }
    &bytes[..end]
}

fn guest_memory(caller: &Caller<'_, SandboxState>) -> Result<Memory, wasmi::Error> {
    caller
        .data()
        .memory
        .ok_or_else(|| trap("实例的线性内存尚未就绪".to_owned()))
}

fn host_linker(engine: &Engine) -> Linker<SandboxState> {
    let mut linker = Linker::new(engine);
    linker
        .func_wrap(
            abi::IMPORT_MODULE,
            "host_call",
            |mut caller: Caller<'_, SandboxState>,
             call_id: i32,
             ptr: i32,
             len: i32|
             -> Result<i32, wasmi::Error> {
                let state = caller.data();
                let total_pending = state
                    .outstanding
                    .saturating_add(state.detached.load(Ordering::SeqCst));
                if len as u32 as usize > crate::limits::HOST_CALL_MAX_BYTES
                    || total_pending >= crate::limits::MAX_PENDING_HOST_CALLS
                {
                    return Ok(abi::HOST_CALL_REJECTED);
                }
                let memory = guest_memory(&caller)?;
                let request = read_guest(&caller, memory, ptr, len)?;
                let state = caller.data_mut();
                state.outstanding += 1;
                state.queue.push(Queued { call_id, request });
                Ok(abi::HOST_CALL_QUEUED)
            },
        )
        .expect("导入名各不相同");
    linker
        .func_wrap(
            abi::IMPORT_MODULE,
            "interrupt",
            |mut caller: Caller<'_, SandboxState>| -> i32 {
                let clock = &mut caller.data_mut().clock;
                match clock.check() {
                    Some(trip) => {
                        clock.tripped.get_or_insert(trip);
                        abi::INTERRUPT_NOW
                    }
                    None => abi::INTERRUPT_CONTINUE,
                }
            },
        )
        .expect("导入名各不相同");
    linker
        .func_wrap(abi::IMPORT_MODULE, "now_ms", || -> f64 {
            match SystemTime::now().duration_since(UNIX_EPOCH) {
                Ok(since) => since.as_secs_f64() * 1000.0,
                Err(before) => -(before.duration().as_secs_f64() * 1000.0),
            }
        })
        .expect("导入名各不相同");
    linker
        .func_wrap(
            abi::IMPORT_MODULE,
            "log",
            |caller: Caller<'_, SandboxState>,
             level: i32,
             ptr: i32,
             len: i32|
             -> Result<(), wasmi::Error> {
                let level = match level {
                    abi::LOG_DEBUG => LogLevel::Debug,
                    abi::LOG_INFO => LogLevel::Info,
                    abi::LOG_WARN => LogLevel::Warn,
                    abi::LOG_ERROR => LogLevel::Error,
                    other => return Err(trap(format!("console 输出的级别 {other} 无法识别"))),
                };
                let memory = guest_memory(&caller)?;
                let (bytes, truncated) = read_guest_capped(
                    &caller,
                    memory,
                    ptr,
                    len,
                    crate::api::LOG_LINE_MAX_BYTES,
                )?;
                let slice = if truncated {
                    trim_incomplete_utf8_tail(&bytes)
                } else {
                    &bytes
                };
                let text = String::from_utf8_lossy(slice);
                let line = crate::api::truncate_utf8_marked(
                    &text,
                    crate::api::LOG_LINE_MAX_BYTES,
                    truncated,
                );
                (caller.data().log)(level, &line);
                Ok(())
            },
        )
        .expect("导入名各不相同");
    linker
}

/// 宿主要求打断执行的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trip {
    Cancelled,
    Budget,
    WallLimit,
}

impl Trip {
    pub(super) fn error(self, budget: Duration) -> CallError {
        match self {
            Self::Cancelled => CallError::Cancelled,
            Self::Budget => CallError::Timeout {
                limit_ms: millis(budget),
            },
            Self::WallLimit => CallError::Timeout {
                limit_ms: millis(limits::CALL_WALL_LIMIT),
            },
        }
    }
}

/// 一次调用的计时：沙箱内用时按步累计，中断回调与燃料片之间的检查都读它判断要不要打断。
struct Clock {
    budget: Duration,
    used: Duration,
    /// 当前是否正处于步内执行；步间等待宿主 I/O 时为 None，不计入沙箱时间预算。
    step_started: Option<Instant>,
    wall_deadline: Instant,
    cancel: CancellationToken,
    tripped: Option<Trip>,
    /// 这次调用里续过的燃料片数，标定 [`FUEL_SLICE`] 时用。
    slices: u64,
}

impl Clock {
    fn new(budget: Duration, wall_deadline: Instant, cancel: CancellationToken) -> Self {
        Self {
            budget,
            used: Duration::ZERO,
            step_started: None,
            wall_deadline,
            cancel,
            tripped: None,
            slices: 0,
        }
    }

    fn check(&self) -> Option<Trip> {
        if self.cancel.is_cancelled() {
            return Some(Trip::Cancelled);
        }
        let now = Instant::now();
        if now >= self.wall_deadline {
            return Some(Trip::WallLimit);
        }
        let current_step = self
            .step_started
            .map_or(Duration::ZERO, |started| now.saturating_duration_since(started));
        if self.used + current_step > self.budget {
            return Some(Trip::Budget);
        }
        None
    }
}

/// 在 `StoreLimits` 之外记下「线性内存要长却没长成」，trap 时据此判成内存超限而不是笼统的中止。
struct Limiter {
    limits: StoreLimits,
    growth_denied: bool,
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        let allowed = self.limits.memory_growing(current, desired, maximum)?;
        if !allowed {
            self.growth_denied = true;
        }
        Ok(allowed)
    }

    fn memory_grow_failed(&mut self, error: &MemoryError) -> Result<(), LimiterError> {
        // 燃料不够时 wasmi 也走这里，但那只是这一片用完了：续片后同一条指令会重试并长成。
        if !matches!(error, MemoryError::OutOfFuel { .. }) {
            self.growth_denied = true;
        }
        self.limits.memory_grow_failed(error)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        self.limits.table_growing(current, desired, maximum)
    }

    fn instances(&self) -> usize {
        self.limits.instances()
    }

    fn tables(&self) -> usize {
        self.limits.tables()
    }

    fn memories(&self) -> usize {
        self.limits.memories()
    }
}

/// 沙箱实例计数：随 Store 的宿主状态一起建、一起释放，作废的实例只要 Store 还没放掉就还算在内。
struct LiveGuard(Arc<AtomicUsize>);

impl LiveGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) type LogSink = Box<dyn Fn(LogLevel, &str) + Send + Sync>;

/// JS 排进队列、还没交给宿主的一次宿主调用。
pub(super) struct Queued {
    pub call_id: i32,
    pub request: Vec<u8>,
}

/// Store 里的宿主状态。
pub(super) struct SandboxState {
    limiter: Limiter,
    memory: Option<Memory>,
    queue: Vec<Queued>,
    /// 这次顶层调用里已排队、还没落定的宿主调用数，`host_call` 据此执行同时在等的上限。
    outstanding: usize,
    /// 本插件已转入后台继续跑的未等待宿主调用数，与 `outstanding` 合并计入单插件 64 并发上限。
    detached: Arc<AtomicUsize>,
    clock: Clock,
    fuel_slice: u64,
    log: LogSink,
    _live: LiveGuard,
}

/// 建实例需要的参数。
pub(super) struct SandboxConfig {
    pub memory_limit: usize,
    /// 一片执行的燃料，平时是 [`FUEL_SLICE`]。
    pub fuel_slice: u64,
    pub log: LogSink,
    pub live: Arc<AtomicUsize>,
    pub detached: Arc<AtomicUsize>,
}

/// 一次调用的约束：沙箱内用时预算、墙钟截止时刻、取消令牌。
pub(super) struct CallLimits {
    pub budget: Duration,
    pub wall_deadline: Instant,
    pub cancel: CancellationToken,
}

/// 一步执行的结果。`output` 只在状态带输出（落定成功、落定失败、协议错误）时按上限读出，其余为空。
pub(super) struct StepOutcome {
    pub status: i32,
    pub output: Vec<u8>,
    pub output_truncated: bool,
}

struct Exports {
    initialize: TypedFunc<(), ()>,
    alloc: TypedFunc<i32, i32>,
    free: TypedFunc<i32, ()>,
    boot: TypedFunc<(i32, i32), i32>,
    load: TypedFunc<(i32, i32), i32>,
    dispatch: TypedFunc<(i32, i32), i32>,
    resolve: TypedFunc<(i32, i32, i32, i32), i32>,
    output_ptr: TypedFunc<(), i32>,
    output_len: TypedFunc<(), i32>,
}

/// 一个插件的沙箱：Store、实例的线性内存与导出函数。在步与步之间整体移交所有权。
pub(super) struct Sandbox {
    store: Store<SandboxState>,
    memory: Memory,
    exports: Exports,
}

/// 一次宿主调用的落定：`ok` 为真时 `json` 是结果，否则是 `HostError` 的 JSON。
pub(super) struct Answer {
    pub call_id: i32,
    pub ok: bool,
    pub json: Vec<u8>,
}

fn classify(state: &SandboxState, err: &wasmi::Error) -> CallError {
    // 宿主已要求打断（燃料片之间的检查停下了执行，或中断回调要求打断后模块自己 trap 了），按打断的原因报。
    if let Some(trip) = state.clock.tripped {
        return trip.error(state.clock.budget);
    }
    match err.as_trap_code() {
        Some(TrapCode::GrowthOperationLimited | TrapCode::OutOfSystemMemory) => {
            CallError::OutOfMemory
        }
        _ if state.limiter.growth_denied => CallError::OutOfMemory,
        _ => CallError::Trap {
            reason: err.to_string(),
        },
    }
}

fn refill_fuel(
    store: &mut Store<SandboxState>,
    slice: u64,
    required: u64,
) -> Result<(), wasmi::Error> {
    let clock = &mut store.data_mut().clock;
    clock.slices += 1;
    if let Some(trip) = clock.check() {
        clock.tripped.get_or_insert(trip);
        return Err(trap("宿主打断了沙箱执行".to_owned()));
    }
    store
        .set_fuel(slice.max(required))
        .expect("引擎开了燃料计量");
    Ok(())
}

/// 按片执行一次导出函数：沿用同一顶层调用剩余的燃料，用完回到宿主查一次时钟与取消，没到限再续一片。
/// 单次计费超过一片（大块内存操作等）时，那一片按它要的量给。
fn call_sliced<Params: WasmParams, Results: WasmResults>(
    store: &mut Store<SandboxState>,
    func: &TypedFunc<Params, Results>,
    params: Params,
) -> Result<Results, wasmi::Error> {
    let slice = store.data().fuel_slice;
    if store.get_fuel().expect("引擎开了燃料计量") == 0 {
        refill_fuel(store, slice, slice)?;
    }
    let mut call = func.call_resumable(&mut *store, params)?;
    loop {
        match call {
            TypedResumableCall::Finished(results) => return Ok(results),
            TypedResumableCall::OutOfFuel(paused) => {
                refill_fuel(store, slice, paused.required_fuel())?;
                call = paused.resume(&mut *store)?;
            }
            // 可恢复调用把宿主导入返回的错误交回来；这些错误都意味着模块有缺陷，不续跑。
            TypedResumableCall::HostTrap(paused) => {
                return Err(trap(paused.host_error().to_string()));
            }
        }
    }
}

pub(super) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn protocol(reason: impl Into<String>) -> CallError {
    CallError::Protocol {
        reason: reason.into(),
    }
}

/// 脚本异常 JSON 最多从沙箱读出的字节数，防止单次 throw 灌入数十 MiB 内存。
const SCRIPT_OUTPUT_MAX_BYTES: usize = 16 << 10;
/// 协议错误 JSON 最多从沙箱读出的字节数。
const PROTOCOL_OUTPUT_MAX_BYTES: usize = 4 << 10;

/// 状态码里带输出的几种及其读出上限。
fn output_cap(status: i32) -> Option<usize> {
    match status {
        // 正常输出保留 VIEW_MAX_BYTES + 1 字节，供上层 validate_view 判 TooLarge 而不读入超大载荷。
        abi::STATUS_SETTLED_OK => Some(limits::VIEW_MAX_BYTES + 1),
        abi::STATUS_SETTLED_ERR => Some(SCRIPT_OUTPUT_MAX_BYTES),
        abi::STATUS_PROTOCOL => Some(PROTOCOL_OUTPUT_MAX_BYTES),
        _ => None,
    }
}

impl Sandbox {
    /// 建 Store 与实例，并在同一步里调 `_initialize`。用时计进这次调用（激活）的预算。
    pub(super) fn instantiate(
        compiled: &CompiledModule,
        config: SandboxConfig,
        limits: CallLimits,
    ) -> Result<Self, CallError> {
        let state = SandboxState {
            limiter: Limiter {
                limits: StoreLimitsBuilder::new()
                    .memory_size(config.memory_limit)
                    .memories(1)
                    .tables(1)
                    .instances(1)
                    .build(),
                growth_denied: false,
            },
            memory: None,
            queue: Vec::new(),
            outstanding: 0,
            detached: config.detached,
            clock: Clock::new(limits.budget, limits.wall_deadline, limits.cancel),
            fuel_slice: config.fuel_slice,
            log: config.log,
            _live: LiveGuard::new(config.live),
        };
        let mut store = Store::new(&compiled.engine, state);
        store.limiter(|state| &mut state.limiter);
        // 实例化前先给一片燃料：初始化数据段之类的动作若要计费，不至于因燃料为零而失败。
        store.set_fuel(config.fuel_slice).expect("引擎开了燃料计量");
        let started = Instant::now();
        let instance = compiled
            .linker
            .instantiate_and_start(&mut store, &compiled.module)
            .map_err(|err| classify(store.data(), &err))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| protocol("运行时模块没有导出线性内存"))?;
        let typed = |name: &str| protocol(format!("运行时模块的导出 {name} 不可用"));
        let exports = Exports {
            initialize: instance
                .get_typed_func(&store, "_initialize")
                .map_err(|_| typed("_initialize"))?,
            alloc: instance
                .get_typed_func(&store, "pf_alloc")
                .map_err(|_| typed("pf_alloc"))?,
            free: instance
                .get_typed_func(&store, "pf_free")
                .map_err(|_| typed("pf_free"))?,
            boot: instance
                .get_typed_func(&store, "pf_boot")
                .map_err(|_| typed("pf_boot"))?,
            load: instance
                .get_typed_func(&store, "pf_load")
                .map_err(|_| typed("pf_load"))?,
            dispatch: instance
                .get_typed_func(&store, "pf_dispatch")
                .map_err(|_| typed("pf_dispatch"))?,
            resolve: instance
                .get_typed_func(&store, "pf_resolve")
                .map_err(|_| typed("pf_resolve"))?,
            output_ptr: instance
                .get_typed_func(&store, "pf_output_ptr")
                .map_err(|_| typed("pf_output_ptr"))?,
            output_len: instance
                .get_typed_func(&store, "pf_output_len")
                .map_err(|_| typed("pf_output_len"))?,
        };
        store.data_mut().memory = Some(memory);
        store.data_mut().clock.used = started.elapsed();
        let mut sandbox = Self {
            store,
            memory,
            exports,
        };
        sandbox.step(|sb| call_sliced(&mut sb.store, &sb.exports.initialize, ()))?;
        Ok(sandbox)
    }

    /// 开始一次新的顶层调用：重置计时、燃料片、队列与在等的计数。上一次调用没落定的宿主调用就此作废。
    pub(super) fn begin_call(&mut self, limits: CallLimits) {
        let fuel_slice = {
            let state = self.store.data_mut();
            state.clock = Clock::new(limits.budget, limits.wall_deadline, limits.cancel);
            state.queue.clear();
            state.outstanding = 0;
            state.limiter.growth_denied = false;
            state.fuel_slice
        };
        self.store.set_fuel(fuel_slice).expect("引擎开了燃料计量");
    }

    /// 把宿主侧替这次调用同步执行的解析与校验耗时计入本次沙箱时间预算。
    pub(super) fn charge_host_work(&mut self, elapsed: Duration) {
        self.store.data_mut().clock.used += elapsed;
    }

    /// 步间检查取消、墙钟与沙箱时间预算。
    pub(super) fn check_clock(&mut self) -> Option<Trip> {
        let clock = &mut self.store.data_mut().clock;
        let trip = clock.check()?;
        clock.tripped.get_or_insert(trip);
        Some(trip)
    }

    /// 执行一步：入口先查取消、墙钟与预算，步内计时，并把 wasmi 的错误归成调用错误。
    fn step<R>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<R, wasmi::Error>,
    ) -> Result<R, CallError> {
        let started = Instant::now();
        {
            let clock = &mut self.store.data_mut().clock;
            if let Some(trip) = clock.check() {
                clock.tripped.get_or_insert(trip);
                return Err(trip.error(clock.budget));
            }
            clock.step_started = Some(started);
        }
        let result = run(self);
        let clock = &mut self.store.data_mut().clock;
        if let Some(started) = clock.step_started.take() {
            clock.used += started.elapsed();
        }
        result.map_err(|err| classify(self.store.data(), &err))
    }

    /// 申请缓冲、写入 `input`（末尾另补一个 0 字节，供要求以 0 结尾的 C 接口直接使用）、调用、释放缓冲。
    /// 申请失败时按内存不足的状态返回，与 JS 堆不足走同一条路。
    fn with_input(
        &mut self,
        input: &[u8],
        call: impl FnOnce(&mut Self, i32, i32) -> Result<i32, wasmi::Error>,
    ) -> Result<i32, wasmi::Error> {
        let len = i32::try_from(input.len())
            .ok()
            .filter(|len| *len < i32::MAX)
            .ok_or_else(|| trap(format!("写入沙箱的数据过大：{} 字节", input.len())))?;
        let ptr = call_sliced(&mut self.store, &self.exports.alloc, len + 1)?;
        if ptr == 0 {
            return Ok(abi::STATUS_OUT_OF_MEMORY);
        }
        let start = ptr as u32 as usize;
        self.memory
            .write(&mut self.store, start, input)
            .and_then(|()| {
                self.memory
                    .write(&mut self.store, start + input.len(), &[0])
            })
            .map_err(|err| trap(format!("运行时模块申请的缓冲越界：{err}")))?;
        let status = call(self, ptr, len)?;
        call_sliced(&mut self.store, &self.exports.free, ptr)?;
        Ok(status)
    }

    fn read_output(&mut self, status: i32) -> Result<StepOutcome, wasmi::Error> {
        let (output, output_truncated) = if let Some(cap) = output_cap(status) {
            let ptr = call_sliced(&mut self.store, &self.exports.output_ptr, ())?;
            let len = call_sliced(&mut self.store, &self.exports.output_len, ())?;
            read_guest_capped(&self.store, self.memory, ptr, len, cap)?
        } else {
            (Vec::new(), false)
        };
        Ok(StepOutcome {
            status,
            output,
            output_truncated,
        })
    }

    /// `pf_boot` 建 JS 运行时；成功后在同一步里 `pf_load` 求值 main.js 并调 `activate`。
    pub(super) fn boot_and_load(
        &mut self,
        boot_config: &[u8],
        main_js: &[u8],
    ) -> Result<StepOutcome, CallError> {
        self.step(|sb| {
            let status = sb.with_input(boot_config, |sb, ptr, len| {
                call_sliced(&mut sb.store, &sb.exports.boot, (ptr, len))
            })?;
            if status != abi::STATUS_SETTLED_OK {
                return sb.read_output(status);
            }
            let status = sb.with_input(main_js, |sb, ptr, len| {
                call_sliced(&mut sb.store, &sb.exports.load, (ptr, len))
            })?;
            sb.read_output(status)
        })
    }

    pub(super) fn dispatch(&mut self, request: &[u8]) -> Result<StepOutcome, CallError> {
        self.step(|sb| {
            let status = sb.with_input(request, |sb, ptr, len| {
                call_sliced(&mut sb.store, &sb.exports.dispatch, (ptr, len))
            })?;
            sb.read_output(status)
        })
    }

    /// 依次落定一批宿主调用。某次落定后顶层调用不再等待（落定、出错或被打断），剩下的不再交回 JS。
    pub(super) fn resolve(&mut self, answers: Vec<Answer>) -> Result<StepOutcome, CallError> {
        self.step(|sb| {
            let mut status = abi::STATUS_PENDING;
            for answer in answers {
                {
                    let clock = &mut sb.store.data_mut().clock;
                    if let Some(trip) = clock.check() {
                        clock.tripped.get_or_insert(trip);
                        return Err(trap("宿主打断了沙箱执行".to_owned()));
                    }
                }
                let state = sb.store.data_mut();
                state.outstanding = state
                    .outstanding
                    .checked_sub(1)
                    .expect("落定的宿主调用都排过队");
                let ok = if answer.ok {
                    abi::RESOLVE_OK
                } else {
                    abi::RESOLVE_ERR
                };
                status = sb.with_input(&answer.json, |sb, ptr, len| {
                    call_sliced(
                        &mut sb.store,
                        &sb.exports.resolve,
                        (answer.call_id, ok, ptr, len),
                    )
                })?;
                if status != abi::STATUS_PENDING {
                    break;
                }
            }
            sb.read_output(status)
        })
    }

    /// 取走这一步里排进队列的宿主调用。
    pub(super) fn take_queue(&mut self) -> Vec<Queued> {
        std::mem::take(&mut self.store.data_mut().queue)
    }

    pub(super) fn trip(&self) -> Option<Trip> {
        self.store.data().clock.tripped
    }

    pub(super) fn budget(&self) -> Duration {
        self.store.data().clock.budget
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    /// 这次调用到目前为止续过的燃料片数与沙箱内用时，标定 [`FUEL_SLICE`] 用。
    #[cfg(test)]
    pub(super) fn slices_and_time(&self) -> (u64, Duration) {
        let clock = &self.store.data().clock;
        (clock.slices, clock.used)
    }
}
