//! wasmi 上的沙箱：编译一次的模块、每个插件一个 Store 与实例、4 个宿主导入，以及按步执行导出函数。
//!
//! 一步是一次从宿主进入模块、再返回宿主的同步执行（激活、派发、落定一批宿主调用），总在阻塞线程池里跑。
//! 沙箱内用时只在步内累计；步与步之间等宿主 I/O 的时间不计。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;
use wasmi::errors::{LimiterError, MemoryError};
use wasmi::{
    AsContext, Caller, Config, Engine, ExternType, FuncType, Linker, Memory, Module,
    ResourceLimiter, Store, StoreLimits, StoreLimitsBuilder, TrapCode, TypedFunc, ValType,
};

use super::{CallError, ModuleError};
use crate::abi;
use crate::host::LogLevel;

/// release 构建下沙箱执行每毫秒消耗的燃料。
///
/// 测法：`cargo test --release -p petalfall-plugin --lib -- --ignored --nocapture fuel_per_ms`，
/// 让一个 `for(;;){}` 的渲染跑满 2 秒预算，用消耗的燃料除以沙箱内用时；取几次里最大的值往上取整。
/// 机器越快这个值越大，所以在快的机器上测：慢机器上燃料只会比时间预算更晚耗尽，兜底仍成立。
const FUEL_PER_MS: u64 = 1_000_000;
/// 燃料给到预算的 4 倍：正常情况下总是中断回调先按时间打断，燃料只兜不经中断回调的长循环。
const FUEL_MARGIN: u64 = 4;

/// 一步的燃料：按这次调用的预算给满。
pub(super) fn fuel_for(budget: Duration) -> u64 {
    let budget_ms = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX);
    budget_ms
        .saturating_mul(FUEL_PER_MS)
        .saturating_mul(FUEL_MARGIN)
}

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
                if len as u32 as usize > crate::limits::HOST_CALL_MAX_BYTES
                    || state.outstanding >= crate::limits::MAX_PENDING_HOST_CALLS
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
                let bytes = read_guest(&caller, memory, ptr, len)?;
                (caller.data().log)(level, &String::from_utf8_lossy(&bytes));
                Ok(())
            },
        )
        .expect("导入名各不相同");
    linker
}

/// 中断回调要求打断的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trip {
    Cancelled,
    Budget,
    WallLimit,
}

/// 一次调用的计时：沙箱内用时按步累计，中断回调读它判断要不要打断。
struct Clock {
    budget: Duration,
    used: Duration,
    step_started: Instant,
    wall_deadline: Instant,
    cancel: CancellationToken,
    tripped: Option<Trip>,
}

impl Clock {
    fn new(budget: Duration, wall_deadline: Instant, cancel: CancellationToken) -> Self {
        Self {
            budget,
            used: Duration::ZERO,
            step_started: Instant::now(),
            wall_deadline,
            cancel,
            tripped: None,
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
        if self.used + now.saturating_duration_since(self.step_started) > self.budget {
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
        self.growth_denied = true;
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
    clock: Clock,
    log: LogSink,
    _live: LiveGuard,
}

/// 建实例需要的参数。
pub(super) struct SandboxConfig {
    pub memory_limit: usize,
    pub log: LogSink,
    pub live: Arc<AtomicUsize>,
}

/// 一次调用的约束：沙箱内用时预算、墙钟截止时刻、取消令牌。
pub(super) struct CallLimits {
    pub budget: Duration,
    pub wall_deadline: Instant,
    pub cancel: CancellationToken,
}

/// 一步执行的结果。`output` 只在状态带输出（落定成功、落定失败、协议错误）时读出，其余为空。
pub(super) struct StepOutcome {
    pub status: i32,
    pub output: Vec<u8>,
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
    match err.as_trap_code() {
        Some(TrapCode::OutOfFuel) => CallError::Timeout {
            limit_ms: millis(state.clock.budget),
        },
        Some(TrapCode::GrowthOperationLimited | TrapCode::OutOfSystemMemory) => {
            CallError::OutOfMemory
        }
        _ if state.limiter.growth_denied => CallError::OutOfMemory,
        _ => CallError::Trap {
            reason: err.to_string(),
        },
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

/// 状态码里带输出的几种。
fn has_output(status: i32) -> bool {
    matches!(
        status,
        abi::STATUS_SETTLED_OK | abi::STATUS_SETTLED_ERR | abi::STATUS_PROTOCOL
    )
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
            clock: Clock::new(limits.budget, limits.wall_deadline, limits.cancel),
            log: config.log,
            _live: LiveGuard::new(config.live),
        };
        let mut store = Store::new(&compiled.engine, state);
        store.limiter(|state| &mut state.limiter);
        store
            .set_fuel(fuel_for(limits.budget))
            .expect("引擎开了燃料计量");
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
        sandbox.step(|sb| sb.exports.initialize.call(&mut sb.store, ()))?;
        Ok(sandbox)
    }

    /// 开始一次新的顶层调用：重置计时、队列与在等的计数。上一次调用没落定的宿主调用就此作废。
    pub(super) fn begin_call(&mut self, limits: CallLimits) {
        let state = self.store.data_mut();
        state.clock = Clock::new(limits.budget, limits.wall_deadline, limits.cancel);
        state.queue.clear();
        state.outstanding = 0;
        state.limiter.growth_denied = false;
    }

    /// 执行一步：装满燃料、计时、把 wasmi 的错误归成调用错误。
    fn step<R>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<R, wasmi::Error>,
    ) -> Result<R, CallError> {
        let budget = self.store.data().clock.budget;
        self.store
            .set_fuel(fuel_for(budget))
            .expect("引擎开了燃料计量");
        let started = Instant::now();
        self.store.data_mut().clock.step_started = started;
        let result = run(self);
        self.store.data_mut().clock.used += started.elapsed();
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
        let ptr = self.exports.alloc.call(&mut self.store, len + 1)?;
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
        self.exports.free.call(&mut self.store, ptr)?;
        Ok(status)
    }

    fn read_output(&mut self, status: i32) -> Result<StepOutcome, wasmi::Error> {
        let output = if has_output(status) {
            let ptr = self.exports.output_ptr.call(&mut self.store, ())?;
            let len = self.exports.output_len.call(&mut self.store, ())?;
            read_guest(&self.store, self.memory, ptr, len)?
        } else {
            Vec::new()
        };
        Ok(StepOutcome { status, output })
    }

    /// `pf_boot` 建 JS 运行时；成功后在同一步里 `pf_load` 求值 main.js 并调 `activate`。
    pub(super) fn boot_and_load(
        &mut self,
        boot_config: &[u8],
        main_js: &[u8],
    ) -> Result<StepOutcome, CallError> {
        self.step(|sb| {
            let status = sb.with_input(boot_config, |sb, ptr, len| {
                sb.exports.boot.call(&mut sb.store, (ptr, len))
            })?;
            if status != abi::STATUS_SETTLED_OK {
                return sb.read_output(status);
            }
            let status = sb.with_input(main_js, |sb, ptr, len| {
                sb.exports.load.call(&mut sb.store, (ptr, len))
            })?;
            sb.read_output(status)
        })
    }

    pub(super) fn dispatch(&mut self, request: &[u8]) -> Result<StepOutcome, CallError> {
        self.step(|sb| {
            let status = sb.with_input(request, |sb, ptr, len| {
                sb.exports.dispatch.call(&mut sb.store, (ptr, len))
            })?;
            sb.read_output(status)
        })
    }

    /// 依次落定一批宿主调用。某次落定后顶层调用不再等待（落定、出错或被打断），剩下的不再交回 JS。
    pub(super) fn resolve(&mut self, answers: Vec<Answer>) -> Result<StepOutcome, CallError> {
        self.step(|sb| {
            let mut status = abi::STATUS_PENDING;
            for answer in answers {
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
                    sb.exports
                        .resolve
                        .call(&mut sb.store, (answer.call_id, ok, ptr, len))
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

    /// 这次调用到目前为止的沙箱内用时与剩余燃料，标定燃料用。
    #[cfg(test)]
    pub(super) fn fuel_and_time(&self) -> (u64, Duration) {
        let fuel = self.store.get_fuel().expect("引擎开了燃料计量");
        (fuel, self.store.data().clock.used)
    }
}
