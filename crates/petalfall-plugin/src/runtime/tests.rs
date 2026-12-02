//! 运行时内部的单元测试。
//!
//! 引擎与调用循环的大部分路径用手工汇编的小模块走：它们照内部二进制接口导出同样的函数，但每个导出只做
//! 一件固定的事（排一次宿主调用、空转等中断、无中断地死循环、撑爆内存后 trap），不依赖内置的 JS 运行时。
//! 要改内部限额才能走到的真实运行时路径（线性内存先于 JS 堆撑满）与燃料片的标定也在这里。

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::dispatch::{self, Call, Plugin, RateLimits, Refused, Target};
use super::wasmi_engine::{CallLimits, Sandbox, SandboxConfig};
use super::*;
use crate::host::{HostCall, HostFuture, LogLevel, NotifyLevel};
use crate::{Grants, HostServices, abi, parse_manifest};

/// 只够拼出测试用模块的最小 WASM 二进制编码。
mod wasm {
    pub const I32: u8 = 0x7f;
    pub const F64: u8 = 0x7c;

    fn leb(out: &mut Vec<u8>, mut n: usize) {
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    /// 有符号 LEB128，`i32.const` 的立即数用。
    pub fn sleb(out: &mut Vec<u8>, mut n: i64) {
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            let done = (n == 0 && byte & 0x40 == 0) || (n == -1 && byte & 0x40 != 0);
            if done {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn name(out: &mut Vec<u8>, s: &str) {
        leb(out, s.len());
        out.extend_from_slice(s.as_bytes());
    }

    fn section(out: &mut Vec<u8>, id: u8, items: usize, body: Vec<u8>) {
        let mut content = Vec::new();
        leb(&mut content, items);
        content.extend(body);
        out.push(id);
        leb(out, content.len());
        out.extend(content);
    }

    pub type Sig = (&'static [u8], &'static [u8]);

    pub struct Func {
        pub export: &'static str,
        pub sig: Sig,
        /// 不含局部变量声明与结尾的 `end`。
        pub body: Vec<u8>,
    }

    pub struct ModuleSpec {
        pub imports: Vec<(&'static str, &'static str, Sig)>,
        pub funcs: Vec<Func>,
        /// 导出名为 `memory` 的一块内存：最少与最多页数。
        pub memory: Option<(u32, u32)>,
        /// 可变的 i32 全局变量个数，初值 0。
        pub globals: usize,
        pub data: Vec<(i32, Vec<u8>)>,
    }

    fn functype(types: &mut Vec<u8>, (params, results): Sig) {
        types.push(0x60);
        leb(types, params.len());
        types.extend_from_slice(params);
        leb(types, results.len());
        types.extend_from_slice(results);
    }

    pub fn encode(spec: &ModuleSpec) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        let sigs: Vec<Sig> = spec
            .imports
            .iter()
            .map(|(_, _, sig)| *sig)
            .chain(spec.funcs.iter().map(|func| func.sig))
            .collect();
        let mut types = Vec::new();
        for sig in &sigs {
            functype(&mut types, *sig);
        }
        section(&mut out, 1, sigs.len(), types);

        let mut imports = Vec::new();
        for (index, (module, field, _)) in spec.imports.iter().enumerate() {
            name(&mut imports, module);
            name(&mut imports, field);
            imports.push(0x00);
            leb(&mut imports, index);
        }
        section(&mut out, 2, spec.imports.len(), imports);

        let mut funcs = Vec::new();
        for index in 0..spec.funcs.len() {
            leb(&mut funcs, spec.imports.len() + index);
        }
        section(&mut out, 3, spec.funcs.len(), funcs);

        if let Some((min, max)) = spec.memory {
            let mut memory = vec![0x01];
            leb(&mut memory, min as usize);
            leb(&mut memory, max as usize);
            section(&mut out, 5, 1, memory);
        }

        let mut globals = Vec::new();
        for _ in 0..spec.globals {
            globals.extend_from_slice(&[I32, 0x01, 0x41, 0x00, 0x0b]);
        }
        section(&mut out, 6, spec.globals, globals);

        let mut exports = Vec::new();
        let mut export_count = spec.funcs.len();
        for (index, func) in spec.funcs.iter().enumerate() {
            name(&mut exports, func.export);
            exports.push(0x00);
            leb(&mut exports, spec.imports.len() + index);
        }
        if spec.memory.is_some() {
            name(&mut exports, "memory");
            exports.extend_from_slice(&[0x02, 0x00]);
            export_count += 1;
        }
        section(&mut out, 7, export_count, exports);

        let mut code = Vec::new();
        for func in &spec.funcs {
            let mut body = vec![0x00];
            body.extend_from_slice(&func.body);
            body.push(0x0b);
            leb(&mut code, body.len());
            code.extend(body);
        }
        section(&mut out, 10, spec.funcs.len(), code);

        let mut data = Vec::new();
        for (offset, bytes) in &spec.data {
            data.push(0x00);
            data.push(0x41);
            sleb(&mut data, i64::from(*offset));
            data.push(0x0b);
            leb(&mut data, bytes.len());
            data.extend_from_slice(bytes);
        }
        section(&mut out, 11, spec.data.len(), data);
        out
    }
}

use wasm::{F64, Func, I32, ModuleSpec};

fn abi_imports() -> Vec<(&'static str, &'static str, wasm::Sig)> {
    vec![
        ("petalfall", "host_call", (&[I32, I32, I32], &[I32])),
        ("petalfall", "interrupt", (&[], &[I32])),
        ("petalfall", "log", (&[I32, I32, I32], &[])),
        ("petalfall", "now_ms", (&[], &[F64])),
    ]
}

const HOST_CALL: u8 = 0;
const INTERRUPT: u8 = 1;
const LOG: u8 = 2;

/// 宿主写入缓冲的固定地址：桩模块的 pf_alloc 总给它，pf_free 什么也不做。
const INPUT_AT: i32 = 8192;
/// 桩模块数据段的起点。
const DATA_AT: i32 = 1024;

fn i32_const(n: i32) -> Vec<u8> {
    let mut out = vec![0x41];
    wasm::sleb(&mut out, i64::from(n));
    out
}

/// 桩模块：除 pf_dispatch 外的导出都照固定行为写好。全局变量 0、1 是输出的指针与长度；
/// pf_resolve 把落定给它的 JSON 原样当输出，好让测试看到宿主交回了什么。
fn stub_module(dispatch: Vec<u8>, data: &[u8]) -> Vec<u8> {
    let set_output = |status: i32| {
        // local 2、3 是 pf_resolve 的 json_ptr、json_len。
        let mut body = vec![0x20, 0x02, 0x24, 0x00, 0x20, 0x03, 0x24, 0x01];
        body.extend(i32_const(status));
        body
    };
    let funcs = vec![
        Func {
            export: "_initialize",
            sig: (&[], &[]),
            body: vec![],
        },
        Func {
            export: "pf_alloc",
            sig: (&[I32], &[I32]),
            body: i32_const(INPUT_AT),
        },
        Func {
            export: "pf_free",
            sig: (&[I32], &[]),
            body: vec![],
        },
        Func {
            export: "pf_boot",
            sig: (&[I32, I32], &[I32]),
            body: i32_const(abi::STATUS_SETTLED_OK),
        },
        Func {
            export: "pf_load",
            sig: (&[I32, I32], &[I32]),
            body: i32_const(abi::STATUS_SETTLED_OK),
        },
        Func {
            export: "pf_dispatch",
            sig: (&[I32, I32], &[I32]),
            body: dispatch,
        },
        Func {
            export: "pf_resolve",
            sig: (&[I32, I32, I32, I32], &[I32]),
            body: set_output(abi::STATUS_SETTLED_OK),
        },
        Func {
            export: "pf_output_ptr",
            sig: (&[], &[I32]),
            body: vec![0x23, 0x00],
        },
        Func {
            export: "pf_output_len",
            sig: (&[], &[I32]),
            body: vec![0x23, 0x01],
        },
    ];
    wasm::encode(&ModuleSpec {
        imports: abi_imports(),
        funcs,
        memory: Some((1, 1024)),
        globals: 2,
        data: vec![(DATA_AT, data.to_vec())],
    })
}

/// pf_dispatch：把数据段里的请求排成调用 7，返回 PENDING。
fn queue_one_call(request_len: usize) -> Vec<u8> {
    let mut body = i32_const(7);
    body.extend(i32_const(DATA_AT));
    body.extend(i32_const(i32::try_from(request_len).expect("请求很短")));
    body.extend([0x10, HOST_CALL, 0x1a]);
    body.extend(i32_const(abi::STATUS_PENDING));
    body
}

/// pf_dispatch：反复调 interrupt，直到宿主要求中断，返回 INTERRUPTED。
fn spin_until_interrupted() -> Vec<u8> {
    let mut body = vec![0x03, 0x40, 0x10, INTERRUPT, 0x45, 0x0d, 0x00, 0x0b];
    body.extend(i32_const(abi::STATUS_INTERRUPTED));
    body
}

/// pf_dispatch：从不调 interrupt 的死循环，只能靠燃料停下。
fn spin_forever() -> Vec<u8> {
    let mut body = vec![0x03, 0x40, 0x0c, 0x00, 0x0b];
    body.extend(i32_const(abi::STATUS_SETTLED_OK));
    body
}

/// pf_dispatch：要 100 页内存，不管成没成都 trap。
fn grow_then_trap() -> Vec<u8> {
    let mut body = i32_const(100);
    body.extend([0x40, 0x00, 0x1a, 0x00]);
    body
}

/// pf_dispatch：把数据段当输出，返回给定状态。
fn settle_with(status: i32, output_len: usize) -> Vec<u8> {
    let mut body = i32_const(DATA_AT);
    body.extend([0x24, 0x00]);
    body.extend(i32_const(i32::try_from(output_len).expect("输出很短")));
    body.extend([0x24, 0x01]);
    body.extend(i32_const(status));
    body
}

/// pf_dispatch：把数据段当一行 warn 级别的 console 输出，然后落定。
fn log_line(len: usize) -> Vec<u8> {
    let mut body = i32_const(abi::LOG_WARN);
    body.extend(i32_const(DATA_AT));
    body.extend(i32_const(i32::try_from(len).expect("很短")));
    body.extend([0x10, LOG]);
    body.extend(i32_const(abi::STATUS_SETTLED_OK));
    body
}

/// 宿主回答之前等多久。
#[derive(Default, Clone, Copy)]
enum HostWait {
    #[default]
    Immediate,
    Sleep(Duration),
    Forever,
}

/// 记下收到了什么的宿主；每次调用回答 `{"method": 方法名}`。
#[derive(Default)]
struct RecordingHost {
    wait: HostWait,
    calls: std::sync::Mutex<Vec<String>>,
    logs: std::sync::Mutex<Vec<(LogLevel, String)>>,
}

impl HostServices for RecordingHost {
    fn call<'a>(&'a self, _caller: &'a CallerInfo, call: HostCall) -> HostFuture<'a, Value> {
        let method = call.method();
        self.calls
            .lock()
            .expect("测试宿主的锁")
            .push(method.to_owned());
        let wait = self.wait;
        Box::pin(async move {
            match wait {
                HostWait::Immediate => {}
                HostWait::Sleep(delay) => tokio::time::sleep(delay).await,
                HostWait::Forever => std::future::pending::<()>().await,
            }
            Ok(json!({ "method": method }))
        })
    }

    fn log(&self, _plugin: &PluginId, level: LogLevel, line: &str) {
        self.logs
            .lock()
            .expect("测试宿主的锁")
            .push((level, line.to_owned()));
    }
}

fn plugin_id() -> PluginId {
    PluginId::parse("org.example.stub").expect("合规的插件 id")
}

struct Stub {
    sandbox: Sandbox,
    plugin: Plugin<RecordingHost>,
    live: Arc<AtomicUsize>,
}

const STUB_FUEL_SLICE: u64 = 100_000;

fn stub(module: &[u8], memory_limit: usize) -> Stub {
    stub_with_host(module, memory_limit, RecordingHost::default())
}

fn stub_with_host(module: &[u8], memory_limit: usize, host: RecordingHost) -> Stub {
    let compiled = RuntimeModule::load(module).expect("桩模块应能加载");
    let host = Arc::new(host);
    let live = Arc::new(AtomicUsize::new(0));
    let detached = Arc::new(AtomicUsize::new(0));
    let log_host = Arc::clone(&host);
    let id = plugin_id();
    let config = SandboxConfig {
        memory_limit,
        // 桩模块的死循环每圈只耗一两点燃料，不优化的测试构建里一整片要跑好几秒；片取小，停得快。
        fuel_slice: STUB_FUEL_SLICE,
        log: Box::new(move |level, line| log_host.log(&id, level, line)),
        live: Arc::clone(&live),
        detached: Arc::clone(&detached),
    };
    let limits = CallLimits {
        budget: limits::ACTIVATE_BUDGET,
        wall_deadline: std::time::Instant::now() + limits::CALL_WALL_LIMIT,
        cancel: CancellationToken::new(),
    };
    let sandbox =
        Sandbox::instantiate(&compiled.compiled, config, limits).expect("桩模块应能实例化");
    let plugin = Plugin {
        host,
        id: plugin_id(),
        grants: Grants::default(),
        settings: Map::new(),
        open_url_hosts: Vec::new(),
        rates: Arc::new(RateLimits::default()),
        lifecycle: CancellationToken::new(),
        detached,
    };
    Stub {
        sandbox,
        plugin,
        live,
    }
}

const FULL_MEMORY: usize = 64 << 20;

/// 一次命令派发之后要看的东西。
struct Ran {
    sandbox: Option<Sandbox>,
    result: Result<Vec<u8>, CallError>,
    plugin: Plugin<RecordingHost>,
    live: Arc<AtomicUsize>,
}

impl Ran {
    fn live(&self) -> usize {
        self.live.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn host_calls(&self) -> Vec<String> {
        self.plugin.host.calls.lock().expect("测试宿主的锁").clone()
    }

    fn output_json(&self) -> Value {
        let output = self.result.as_ref().expect("调用应落定");
        serde_json::from_slice(output).expect("输出是 JSON")
    }
}

/// 跑一次命令派发，预算由调用方给。
async fn run_command(stub: Stub, budget: Duration, cancel: CancellationToken) -> Ran {
    let Stub {
        mut sandbox,
        plugin,
        live,
    } = stub;
    let caller = CallerInfo {
        plugin: plugin.id.clone(),
        instance_id: None,
    };
    let call = Call::new(caller, Target::Command, "run", cancel);
    let mut limits = call.limits();
    limits.budget = budget;
    sandbox.begin_call(limits);
    let request = call.request(None);
    let (sandbox, first) = dispatch::step(sandbox, move |sandbox| sandbox.dispatch(&request))
        .await
        .expect("阻塞线程池可用");
    let (sandbox, result) = dispatch::drive(&plugin, &call, sandbox, first).await;
    Ran {
        sandbox,
        result,
        plugin,
        live,
    }
}

const STORAGE_KEYS: &[u8] = br#"{"method":"storage.keys","args":{"instance":null}}"#;

#[test]
fn load_rejects_bytes_that_are_not_a_module() {
    assert!(matches!(
        RuntimeModule::load(b"not wasm"),
        Err(ModuleError::Invalid { .. })
    ));
}

#[test]
fn load_rejects_any_import_beyond_the_host_interface() {
    let mut imports = abi_imports();
    imports.push(("wasi_snapshot_preview1", "fd_write", (&[I32; 4], &[I32])));
    let module = wasm::encode(&ModuleSpec {
        imports,
        funcs: vec![],
        memory: None,
        globals: 0,
        data: vec![],
    });
    match RuntimeModule::load(&module) {
        Err(ModuleError::ImportMismatch { found }) => assert_eq!(
            found,
            [
                ("petalfall", "host_call"),
                ("petalfall", "interrupt"),
                ("petalfall", "log"),
                ("petalfall", "now_ms"),
                ("wasi_snapshot_preview1", "fd_write"),
            ]
            .map(|(m, n)| (m.to_owned(), n.to_owned()))
        ),
        Err(other) => panic!("应判导入不符，实际是 {other}"),
        Ok(_) => panic!("应判导入不符，实际加载成功"),
    }

    let mut missing = abi_imports();
    missing.pop();
    let module = wasm::encode(&ModuleSpec {
        imports: missing,
        funcs: vec![],
        memory: None,
        globals: 0,
        data: vec![],
    });
    assert!(matches!(
        RuntimeModule::load(&module),
        Err(ModuleError::ImportMismatch { .. })
    ));
}

#[test]
fn load_rejects_a_host_import_with_the_wrong_signature() {
    let mut imports = abi_imports();
    imports[3] = ("petalfall", "now_ms", (&[], &[I32]));
    let module = wasm::encode(&ModuleSpec {
        imports,
        funcs: vec![],
        memory: None,
        globals: 0,
        data: vec![],
    });
    assert!(matches!(
        RuntimeModule::load(&module),
        Err(ModuleError::Invalid { reason }) if reason.contains("now_ms")
    ));
}

#[test]
fn load_names_the_first_missing_export() {
    let module = wasm::encode(&ModuleSpec {
        imports: abi_imports(),
        funcs: vec![],
        memory: None,
        globals: 0,
        data: vec![],
    });
    assert!(matches!(
        RuntimeModule::load(&module),
        Err(ModuleError::MissingExport { name }) if name == "memory"
    ));
}

#[test]
fn load_accepts_the_full_interface_and_lists_it_in_module_order() {
    let module = RuntimeModule::load(&stub_module(spin_forever(), b"")).expect("完整接口");
    assert_eq!(
        module.imports(),
        abi::IMPORTS
            .iter()
            .map(|name| ("petalfall".to_owned(), (*name).to_owned()))
            .collect::<Vec<_>>()
    );
    let mut exports = module.exports();
    exports.sort();
    let mut expected: Vec<String> = abi::EXPORTS.iter().map(|name| (*name).to_owned()).collect();
    expected.sort();
    assert_eq!(exports, expected);
}

#[tokio::test]
async fn rejected_requests_are_answered_without_the_host() {
    let request = br#"{"method":"files.write","args":{}}"#;
    let stub = stub(
        &stub_module(queue_one_call(request.len()), request),
        FULL_MEMORY,
    );
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    // 桩模块把落定给它的 JSON 原样当输出。
    assert_eq!(
        ran.output_json(),
        json!({"code": "invalid_argument", "reason": "无法识别的方法 files.write"})
    );
    assert!(ran.sandbox.is_some(), "落定的调用不作废实例");
    assert!(ran.host_calls().is_empty());
}

#[tokio::test(start_paused = true)]
async fn host_calls_are_awaited_and_resolved_back() {
    let host = RecordingHost {
        wait: HostWait::Sleep(Duration::from_millis(800)),
        ..RecordingHost::default()
    };
    let module = stub_module(queue_one_call(STORAGE_KEYS.len()), STORAGE_KEYS);
    let stub = stub_with_host(&module, FULL_MEMORY, host);
    let started = tokio::time::Instant::now();
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert_eq!(ran.output_json(), json!({"method": "storage.keys"}));
    assert_eq!(ran.host_calls(), ["storage.keys"]);
    // 等宿主的 800 毫秒不计进沙箱内的预算，调用照常落定。
    assert!(started.elapsed() >= Duration::from_millis(800));
    assert!(ran.sandbox.is_some());
}

#[tokio::test]
async fn calls_still_queued_when_the_call_settles_are_carried_out() {
    // 排一次调用，但不等它就落定：像 JS 里不 await 的 storage.set。
    let mut dispatch = queue_one_call(STORAGE_KEYS.len());
    dispatch.truncate(dispatch.len() - i32_const(abi::STATUS_PENDING).len());
    dispatch.extend(i32_const(abi::STATUS_SETTLED_OK));
    let stub = stub(&stub_module(dispatch, STORAGE_KEYS), FULL_MEMORY);
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert!(ran.result.is_ok());
    for _ in 0..100 {
        if !ran.host_calls().is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(ran.host_calls(), ["storage.keys"]);
}

#[tokio::test]
async fn cancelling_while_the_host_works_drops_the_call() {
    let host = RecordingHost {
        wait: HostWait::Forever,
        ..RecordingHost::default()
    };
    let module = stub_module(queue_one_call(STORAGE_KEYS.len()), STORAGE_KEYS);
    let stub = stub_with_host(&module, FULL_MEMORY, host);
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        trigger.cancel();
    });
    let ran = run_command(stub, limits::COMMAND_BUDGET, cancel).await;
    assert_eq!(ran.result, Err(CallError::Cancelled));
    assert!(ran.sandbox.is_none());
    assert_eq!(ran.live(), 0);
}

#[tokio::test(start_paused = true)]
async fn waiting_on_the_host_past_the_wall_limit_times_out() {
    let host = RecordingHost {
        wait: HostWait::Forever,
        ..RecordingHost::default()
    };
    let module = stub_module(queue_one_call(STORAGE_KEYS.len()), STORAGE_KEYS);
    let stub = stub_with_host(&module, FULL_MEMORY, host);
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert_eq!(
        ran.result,
        Err(CallError::Timeout {
            limit_ms: limits::CALL_WALL_LIMIT.as_millis() as u64
        })
    );
    assert!(ran.sandbox.is_none());
}

#[tokio::test]
async fn waiting_with_nothing_to_wait_for_is_a_protocol_error() {
    let stub = stub(
        &stub_module(i32_const(abi::STATUS_PENDING), b""),
        FULL_MEMORY,
    );
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert!(
        matches!(&ran.result, Err(CallError::Protocol { .. })),
        "实际：{:?}",
        ran.result
    );
    assert!(ran.sandbox.is_none());
}

#[tokio::test]
async fn console_lines_reach_the_host_log() {
    let line = "公告拉取失败".as_bytes();
    let stub = stub(&stub_module(log_line(line.len()), line), FULL_MEMORY);
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert!(ran.result.is_ok());
    let logs = ran.plugin.host.logs.lock().expect("测试宿主的锁").clone();
    assert_eq!(logs, [(LogLevel::Warn, "公告拉取失败".to_owned())]);
}

#[tokio::test]
async fn sandbox_time_over_budget_interrupts_and_poisons() {
    let stub = stub(&stub_module(spin_until_interrupted(), b""), FULL_MEMORY);
    assert_eq!(stub.live.load(std::sync::atomic::Ordering::SeqCst), 1);
    let ran = run_command(stub, Duration::from_millis(50), CancellationToken::new()).await;
    assert_eq!(ran.result, Err(CallError::Timeout { limit_ms: 50 }));
    assert!(ran.sandbox.is_none());
    assert_eq!(ran.live(), 0, "作废的实例立即释放");
}

#[tokio::test]
async fn cancelling_interrupts_the_running_step() {
    let stub = stub(&stub_module(spin_until_interrupted(), b""), FULL_MEMORY);
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        trigger.cancel();
    });
    let started = std::time::Instant::now();
    let ran = run_command(stub, limits::COMMAND_BUDGET, cancel).await;
    assert_eq!(ran.result, Err(CallError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(ran.sandbox.is_none());
    assert_eq!(ran.live(), 0);
}

#[tokio::test]
async fn a_loop_that_never_checks_in_is_stopped_between_fuel_slices() {
    let stub = stub(&stub_module(spin_forever(), b""), FULL_MEMORY);
    let ran = run_command(stub, Duration::from_millis(50), CancellationToken::new()).await;
    assert_eq!(ran.result, Err(CallError::Timeout { limit_ms: 50 }));
    assert!(ran.sandbox.is_none());
    assert_eq!(ran.live(), 0);
}

#[tokio::test]
async fn cancelling_a_loop_that_never_checks_in_takes_effect_between_fuel_slices() {
    let stub = stub(&stub_module(spin_forever(), b""), FULL_MEMORY);
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        trigger.cancel();
    });
    let started = std::time::Instant::now();
    let ran = run_command(stub, limits::COMMAND_BUDGET, cancel).await;
    assert_eq!(ran.result, Err(CallError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(ran.sandbox.is_none());
}

#[tokio::test]
async fn a_trap_after_denied_growth_is_out_of_memory() {
    let stub = stub(&stub_module(grow_then_trap(), b""), 4 << 16);
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert_eq!(ran.result, Err(CallError::OutOfMemory));
    assert!(ran.sandbox.is_none());
    assert_eq!(ran.live(), 0);
}

#[tokio::test]
async fn a_plain_trap_is_reported_as_one() {
    let stub = stub(&stub_module(grow_then_trap(), b""), FULL_MEMORY);
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert!(
        matches!(&ran.result, Err(CallError::Trap { .. })),
        "实际：{:?}",
        ran.result
    );
    assert!(ran.sandbox.is_none());
}

#[tokio::test]
async fn script_errors_keep_the_instance() {
    let failure = r#"{"message":"坏了","stack":"at render (main.js:3)"}"#.as_bytes();
    let stub = stub(
        &stub_module(settle_with(abi::STATUS_SETTLED_ERR, failure.len()), failure),
        FULL_MEMORY,
    );
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert_eq!(
        ran.result,
        Err(CallError::Script {
            message: "坏了".into(),
            stack: Some("at render (main.js:3)".into())
        })
    );
    assert!(ran.sandbox.is_some());
}

#[tokio::test]
async fn a_missing_handler_is_named_and_keeps_the_instance() {
    let failure = br#"{"reason":"handler_missing","kind":"command","id":"run"}"#;
    let stub = stub(
        &stub_module(settle_with(abi::STATUS_PROTOCOL, failure.len()), failure),
        FULL_MEMORY,
    );
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert_eq!(
        ran.result,
        Err(CallError::HandlerMissing {
            kind: "command",
            id: "run".into()
        })
    );
    assert!(ran.sandbox.is_some());
}

#[tokio::test]
async fn other_protocol_failures_poison() {
    let failure = br#"{"reason":"bad_request"}"#;
    let stub = stub(
        &stub_module(settle_with(abi::STATUS_PROTOCOL, failure.len()), failure),
        FULL_MEMORY,
    );
    let ran = run_command(stub, limits::COMMAND_BUDGET, CancellationToken::new()).await;
    assert_eq!(
        ran.result,
        Err(CallError::Protocol {
            reason: "bad_request".into()
        })
    );
    assert!(ran.sandbox.is_none());
}

#[tokio::test(start_paused = true)]
async fn rate_windows_slide_per_kind() {
    let rates = RateLimits::default();
    let notify = HostCall::Notify {
        level: NotifyLevel::Info,
        text: "x".into(),
    };
    let notify_refused = |first| Refused {
        what: "通知",
        limit: limits::NOTIFY_PER_MINUTE,
        first,
    };
    for _ in 0..limits::NOTIFY_PER_MINUTE {
        assert_eq!(rates.admit(&notify), Ok(()));
    }
    assert_eq!(rates.admit(&notify), Err(notify_refused(true)));

    let fetch =
        HostCall::from_wire(br#"{"method":"net.fetch","args":{"url":"https://example.org/"}}"#)
            .expect("合法请求");
    for _ in 0..limits::FETCH_PER_MINUTE {
        assert_eq!(rates.admit(&fetch), Ok(()));
    }
    assert_eq!(
        rates.admit(&fetch),
        Err(Refused {
            what: "联网",
            limit: limits::FETCH_PER_MINUTE,
            first: true,
        })
    );
    // 存储不限频。
    for _ in 0..200 {
        assert_eq!(rates.admit(&HostCall::InstancesList), Ok(()));
    }

    tokio::time::advance(Duration::from_secs(59)).await;
    // 连着被拒只有头一次要记日志。
    assert_eq!(rates.admit(&notify), Err(notify_refused(false)));
    tokio::time::advance(Duration::from_secs(1)).await;
    for _ in 0..limits::NOTIFY_PER_MINUTE {
        assert_eq!(rates.admit(&notify), Ok(()));
    }
    // 放行过之后再被拒，又算头一次。
    assert_eq!(rates.admit(&notify), Err(notify_refused(true)));
}

#[test]
fn only_crashes_count_and_cancelling_still_poisons() {
    let view_error = crate::ViewError::TooDeep;
    let cases = [
        (CallError::Timeout { limit_ms: 1 }, true, true),
        (CallError::OutOfMemory, true, true),
        (CallError::Trap { reason: "x".into() }, true, true),
        (CallError::Protocol { reason: "x".into() }, true, true),
        (CallError::Cancelled, false, true),
        (
            CallError::Script {
                message: "x".into(),
                stack: None,
            },
            false,
            false,
        ),
        (CallError::InvalidView(view_error), false, false),
        (
            CallError::HandlerMissing {
                kind: "panel",
                id: "x".into(),
            },
            false,
            false,
        ),
        (CallError::Poisoned, false, false),
    ];
    for (error, crash, poisons) in cases {
        assert_eq!(error.counts_as_crash(), crash, "{error:?}");
        assert_eq!(error.poisons_instance(), poisons, "{error:?}");
    }
}

// ---------- 用内置 JS 运行时的路径 ----------

fn runtime_wasm() -> Vec<u8> {
    let path = match std::env::var_os("PETALFALL_JS_RUNTIME") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugin-runtime/out/petalfall-js.wasm"),
    };
    std::fs::read(&path).unwrap_or_else(|err| {
        panic!(
            "运行时模块不存在或无法读取：先在仓库根运行 bash plugin-runtime/build.sh（{}：{err}）",
            path.display()
        )
    })
}

fn panel_plugin(main_js: &str) -> LoadedPlugin {
    let manifest = json!({
        "manifest_version": 1,
        "id": "org.example.probe",
        "name": "探针",
        "description": "运行时单元测试用的插件",
        "version": "1.0.0",
        "api": 1,
        "main": "main.js",
        "license": "MIT",
        "contributes": {"instance_panels": [{"id": "probe", "title": "探针", "estimated_rows": 1}]},
    });
    LoadedPlugin {
        manifest: parse_manifest(manifest.to_string().as_bytes()).expect("测试清单合规"),
        main_js: main_js.to_owned(),
        grants: Grants::default(),
        settings: Map::new(),
    }
}

#[tokio::test]
async fn linear_memory_running_out_before_the_js_heap_is_out_of_memory() {
    let module = Arc::new(RuntimeModule::load(&runtime_wasm()).expect("运行时模块可加载"));
    let host = Arc::new(RecordingHost::default());
    // 低于 JS 堆上限：先撑满的是线性内存，QuickJS 自己的堆上限来不及起作用。
    let limit = 24 << 20;
    assert!((limit as u64) < limits::JS_HEAP_LIMIT_BYTES);
    let runtime = PluginRuntime::new(module, host, ApiSurface::Stable).with_memory_limit(limit);
    let cancel = CancellationToken::new();
    let handle = runtime
        .activate(
            panel_plugin(
                r#"export function activate(ctx) {
                    ctx.panels.on("probe", { render() {
                        const keep = [];
                        for (;;) { keep.push(new Uint8Array(1 << 20)); }
                    } });
                }"#,
            ),
            &cancel,
        )
        .await
        .expect("激活成功");
    assert_eq!(
        handle.render_panel("probe", "survival", &cancel).await,
        Err(CallError::OutOfMemory)
    );
    assert!(handle.is_poisoned());
    assert_eq!(handle.memory_bytes().await, None);
    assert_eq!(runtime.live_instances(), 0);
    assert_eq!(
        handle.render_panel("probe", "survival", &cancel).await,
        Err(CallError::Poisoned)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fast_path_sync_host_calls_respect_budget_and_cancel() {
    let module = Arc::new(RuntimeModule::load(&runtime_wasm()).expect("运行时模块可加载"));
    let host = Arc::new(RecordingHost::default());
    let runtime = PluginRuntime::new(module, host, ApiSurface::Stable);
    let js = r#"export function activate(ctx) {
        let big = Array(2000).fill(0);
        for (let i = 0; i < 80; i += 1) { big = [big]; }
        ctx.panels.on("probe", { async render() {
            for (;;) {
                await Promise.all(
                    Array.from({ length: 16 }, () => petalfall.storage.set("", big).catch(() => {}))
                );
            }
        } });
    }"#;

    // 1. 同步落定的宿主调用快路径必须受渲染时间预算约束。
    let handle = runtime
        .activate(panel_plugin(js), &CancellationToken::new())
        .await
        .expect("激活成功");
    let started = std::time::Instant::now();
    let result = handle
        .render_panel("probe", "survival", &CancellationToken::new())
        .await;
    assert_eq!(
        result,
        Err(CallError::Timeout {
            limit_ms: super::wasmi_engine::millis(limits::RENDER_BUDGET),
        })
    );
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "快路径未按渲染预算及时打断：{:?}",
        started.elapsed()
    );
    assert!(handle.is_poisoned());

    // 2. 同步落定快路径在收到取消后必须在 1 秒内返回 Cancelled。
    let handle = runtime
        .activate(panel_plugin(js), &CancellationToken::new())
        .await
        .expect("再次激活成功");
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        trigger.cancel();
    });
    let started = std::time::Instant::now();
    let result = handle.render_panel("probe", "survival", &cancel).await;
    assert_eq!(result, Err(CallError::Cancelled));
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "快路径取消响应过慢：{:?}",
        started.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn detached_calls_respect_lifecycle_wall_limit_and_concurrency_cap() {
    let module = Arc::new(RuntimeModule::load(&runtime_wasm()).expect("运行时模块可加载"));
    let host = Arc::new(RecordingHost {
        wait: HostWait::Forever,
        ..RecordingHost::default()
    });
    let runtime = PluginRuntime::new(module, Arc::clone(&host), ApiSurface::Stable);
    let js = r#"export function activate(ctx) {
        ctx.panels.on("probe", { async render(view) {
            const count = Number(view.instanceId);
            let rejected = 0;
            for (let i = 0; i < count; i += 1) {
                try {
                    petalfall.storage.keys().catch(() => {});
                } catch (e) {
                    rejected += 1;
                }
            }
            return { type: "text", text: String(rejected) };
        } });
    }"#;
    let handle = runtime
        .activate(panel_plugin(js), &CancellationToken::new())
        .await
        .expect("激活成功");
    let detached = runtime.detached_counter(handle.plugin_id());

    // 第一次不 await 发出 60 次宿主调用并立即返回；全部纳入后台计数。
    let v1 = handle
        .render_panel("probe", "60", &CancellationToken::new())
        .await
        .expect("第一次渲染成功");
    assert_eq!(v1.to_json()["text"], "0");
    assert_eq!(detached.load(std::sync::atomic::Ordering::SeqCst), 60);

    // 第二次再发 10 次：受单插件 64 并发上限约束，只能再进 4 次，后 6 次在宿主调用入口被拒。
    let v2 = handle
        .render_panel("probe", "10", &CancellationToken::new())
        .await
        .expect("第二次渲染成功");
    assert_eq!(v2.to_json()["text"], "0");
    assert_eq!(
        detached.load(std::sync::atomic::Ordering::SeqCst),
        limits::MAX_PENDING_HOST_CALLS
    );

    // 推进 61 秒超过 CALL_WALL_LIMIT，未等待的后台调用全部按墙钟上限中止并释放计数。
    tokio::time::advance(limits::CALL_WALL_LIMIT + Duration::from_secs(1)).await;
    for _ in 0..20 {
        if detached.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        detached.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "超过墙钟上限后后台调用应全部中止"
    );

    // 再发一次不 await 调用，然后丢弃 handle（模拟停用/卸载/释放实例），生命周期令牌应立即中止它。
    handle
        .render_panel("probe", "5", &CancellationToken::new())
        .await
        .expect("第三次渲染成功");
    assert_eq!(detached.load(std::sync::atomic::Ordering::SeqCst), 5);
    drop(handle);
    for _ in 0..20 {
        if detached.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        detached.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "释放插件句柄后后台调用应立即中止"
    );
}

/// 标定 [`super::wasmi_engine`] 里每片燃料的量：release 构建下让两种死循环跑满渲染预算，
/// 打印每片的平均耗时与超出预算多久才停下。解释器循环每片最短，大对象 JSON 往返几乎全是 C 代码、每片最长，
/// 且它两次中断回调之间隔得很久，只能靠燃料片之间的检查停下。
#[tokio::test]
#[ignore = "燃料片标定：release 构建下跑"]
async fn fuel_slices() {
    let module = RuntimeModule::load(&runtime_wasm()).expect("运行时模块可加载");
    let host = Arc::new(RecordingHost::default());
    let id = plugin_id();
    for panel in ["interpreter", "json"] {
        let host = Arc::clone(&host);
        let id = id.clone();
        let config = SandboxConfig {
            memory_limit: FULL_MEMORY,
            fuel_slice: super::wasmi_engine::FUEL_SLICE,
            log: Box::new(move |level, line| host.log(&id, level, line)),
            live: Arc::new(AtomicUsize::new(0)),
            detached: Arc::new(AtomicUsize::new(0)),
        };
        let call_limits = |budget| CallLimits {
            budget,
            wall_deadline: std::time::Instant::now() + limits::CALL_WALL_LIMIT,
            cancel: CancellationToken::new(),
        };
        let mut sandbox = Sandbox::instantiate(
            &module.compiled,
            config,
            call_limits(limits::ACTIVATE_BUDGET),
        )
        .expect("实例化");
        let boot = dispatch::boot_config(&plugin_id(), ApiSurface::Stable);
        let main = br#"export function activate(ctx) {
            ctx.panels.on("interpreter", { render() { let n = 0; for (;;) { n = (n + 1) | 0; } } });
            ctx.panels.on("json", { render() {
                const big = Array.from({ length: 50000 }, (_, i) => ({ i, s: "x" + i }));
                for (;;) { JSON.parse(JSON.stringify(big)); }
            } });
        }"#;
        let loaded = sandbox.boot_and_load(&boot, main).expect("激活");
        assert_eq!(loaded.status, abi::STATUS_SETTLED_OK);

        let budget = limits::RENDER_BUDGET;
        sandbox.begin_call(call_limits(budget));
        let request = serde_json::to_vec(
            &json!({"kind": "render", "target": panel, "instanceId": "survival", "event": null}),
        )
        .expect("请求");
        let result = sandbox.dispatch(&request);
        let (slices, used) = sandbox.slices_and_time();
        let used_ms = used.as_secs_f64() * 1000.0;
        println!(
            "{panel}：{:?}，{slices} 片，沙箱内 {used_ms:.1} 毫秒，每片 {:.3} 毫秒，超出预算 {:.1} 毫秒",
            result.as_ref().map(|outcome| outcome.status),
            used_ms / slices.max(1) as f64,
            used_ms - budget.as_secs_f64() * 1000.0
        );
    }
}
