//! 门槛与契约测试：运行时能否投入使用的硬指标，以及插件看得到的接口面。
//!
//! 不带 `#[ignore]` 的平时就跑，界限放宽，机器忙时也不偶发失败。带 `#[ignore]` 的是严格版，界限就是目标值，
//! 要用 release 构建单线程跑：
//! `cargo test --release -p petalfall-plugin --test gates -- --ignored --test-threads=1`。
//! 严格版把测得的数字写到标准错误，不加 `--nocapture` 也看得到，便于贴进 PR。

mod common;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::FakeHost;
use petalfall_plugin::capability::provides;
use petalfall_plugin::registry::{GrantRecord, REGISTRY_RELATIVE_PATH, REGISTRY_VERSION};
use petalfall_plugin::view::ViewNode;
use petalfall_plugin::{
    API_LEVEL, ApiSurface, CAPABILITIES, CallError, PluginHandle, PluginRuntime, Registry,
    RegistryEntry, RuntimeModule, ValidatedView, ViewEvent, limits,
};
use serde_json::{Map, Value, json};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tokio_util::sync::CancellationToken;

/// 面板所在的实例，取假宿主固定实例列表里的一个。
const INSTANCE: &str = "survival";
/// 公告板探针 reload 时联网取公告的地址。
const NOTICE_URL: &str = "https://api.example.net/notice";
/// 公告板列表里的公告条数，与探针里的 LIST_SIZE 一致：12 + 94 × 2 恰好 200 个节点。
const NOTICE_COUNT: usize = 94;
const NOTICE_BOARD_NODES: usize = 200;
/// 渲染预算的毫秒数，渲染超时的错误里带的就是它。
const RENDER_BUDGET_MS: u64 = limits::RENDER_BUDGET.as_millis() as u64;
const MIB: f64 = (1u64 << 20) as f64;
/// 平时跑的版本里一次调用最长等多久才判它挂住：远高于任何预算，不优化的测试构建慢，机器忙时更慢。
const LOOSE_LIMIT: Duration = Duration::from_secs(30);

fn module() -> Arc<RuntimeModule> {
    let module = RuntimeModule::load(&common::runtime_wasm())
        .unwrap_or_else(|err| panic!("运行时模块加载失败：{err}"));
    Arc::new(module)
}

fn runtime(host: &Arc<FakeHost>) -> PluginRuntime<FakeHost> {
    PluginRuntime::new(module(), Arc::clone(host), ApiSurface::Stable)
}

async fn activate(runtime: &PluginRuntime<FakeHost>, dir: &str) -> PluginHandle<FakeHost> {
    runtime
        .activate(common::loaded(dir), &CancellationToken::new())
        .await
        .unwrap_or_else(|err| panic!("激活探针 {dir} 失败：{err}"))
}

async fn render(handle: &PluginHandle<FakeHost>, panel: &str) -> ValidatedView {
    handle
        .render_panel(panel, INSTANCE, &CancellationToken::new())
        .await
        .unwrap_or_else(|err| panic!("渲染面板 {panel} 失败：{err}"))
}

/// 开始渲染，过 `after` 取消，再最多等 `limit`。返回渲染结果与从取消到返回的耗时。
async fn render_then_cancel(
    handle: &PluginHandle<FakeHost>,
    panel: &str,
    after: Duration,
    limit: Duration,
) -> (Result<ValidatedView, CallError>, Duration) {
    let cancel = CancellationToken::new();
    let rendering = handle.render_panel(panel, INSTANCE, &cancel);
    tokio::pin!(rendering);
    tokio::select! {
        result = &mut rendering => panic!("渲染在取消之前就已返回：{result:?}"),
        () = tokio::time::sleep(after) => {}
    }
    cancel.cancel();
    let cancelled_at = Instant::now();
    let result = tokio::time::timeout(limit, rendering)
        .await
        .unwrap_or_else(|_| panic!("取消后 {limit:?} 内没有返回"));
    (result, cancelled_at.elapsed())
}

fn kv_items(view: &ValidatedView) -> Vec<(String, String)> {
    match view.root() {
        ViewNode::Kv { items, .. } => items
            .iter()
            .map(|item| (item.label.clone(), item.value.clone()))
            .collect(),
        other => panic!("期望键值节点，实际：{other:?}"),
    }
}

fn assert_notice_board(view: &ValidatedView, instance: &str) {
    assert_eq!(view.node_count(), NOTICE_BOARD_NODES);
    let tree = view.to_json();
    assert_eq!(tree["children"][0]["children"][0]["text"], "服务器公告");
    assert_eq!(
        tree["children"][1]["items"][0],
        json!({"label": "实例", "value": instance})
    );
    assert_eq!(
        tree["children"][3]["items"].as_array().map(Vec::len),
        Some(NOTICE_COUNT)
    );
}

/// 公告接口的响应体：与探针内置的默认公告同样多，reload 前后界面的节点数不变。
fn notice_feed() -> String {
    let items: Vec<Value> = (1..=NOTICE_COUNT)
        .map(|i| {
            json!({
                "id": format!("n{i}"),
                "title": format!("第 {i} 条公告"),
                "date": "2026-12-01",
                "pinned": i <= 3,
            })
        })
        .collect();
    json!({ "items": items }).to_string()
}

/// 最近秩法的 95 分位：排序后取第 ⌈0.95 n⌉ 个。
fn p95(samples: &[Duration]) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    sorted[(sorted.len() * 95).div_ceil(100) - 1]
}

fn ms(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1e3)
}

fn mib(bytes: f64) -> String {
    format!("{:.2} MiB", bytes / MIB)
}

/// 严格版测得的数字。直接写标准错误、不经打印宏：测试框架只截获打印宏的输出，
/// 这样单线程跑 `--ignored` 时不加 `--nocapture` 也能在运行记录里看到。
fn report(what: &str, detail: std::fmt::Arguments<'_>) {
    writeln!(std::io::stderr().lock(), "[{what}] {detail}").expect("写标准错误失败");
}

/// 本进程的常驻内存（Windows 上是工作集）。
fn resident_bytes() -> f64 {
    let pid = sysinfo::get_current_pid().unwrap_or_else(|err| panic!("取不到本进程的 pid：{err}"));
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    let process = system
        .process(pid)
        .unwrap_or_else(|| panic!("读不到本进程（pid {pid}）的信息"));
    process.memory() as f64
}

// ---------- 平时跑 ----------

#[test]
fn g1_module_imports_only_the_host_abi() {
    // 照写字面量、不引用 abi 的常量：两侧一起改错时这里还拦得住。
    let expected: Vec<(String, String)> = [
        ("petalfall", "host_call"),
        ("petalfall", "interrupt"),
        ("petalfall", "log"),
        ("petalfall", "now_ms"),
    ]
    .into_iter()
    .map(|(module, name)| (module.to_owned(), name.to_owned()))
    .collect();
    let mut imports = module().imports();
    imports.sort();
    assert_eq!(imports, expected);
}

/// 能力表里由 JS 调用的名字，以及它们在 JS 里对应的路径。容器对象（`petalfall.net` 这类）见 [`expected_surface`]。
const JS_PATHS: &[(&str, &[&str])] = &[
    ("notify", &["petalfall.notify"]),
    ("open_url", &["petalfall.openUrl"]),
    ("net.fetch", &["petalfall.net.fetch"]),
    (
        "storage.global",
        &[
            "petalfall.storage.get",
            "petalfall.storage.set",
            "petalfall.storage.delete",
            "petalfall.storage.keys",
        ],
    ),
    (
        "storage.instance",
        &[
            "petalfall.storage.forInstance",
            "petalfall.storage.forInstance(id).get",
            "petalfall.storage.forInstance(id).set",
            "petalfall.storage.forInstance(id).delete",
            "petalfall.storage.forInstance(id).keys",
        ],
    ),
    ("instances.list", &["petalfall.instances.list"]),
    ("instances.get", &["petalfall.instances.get"]),
    (
        "settings.get",
        &["petalfall.settings.get", "petalfall.settings.all"],
    ),
    (
        "console",
        &[
            "console.debug",
            "console.log",
            "console.info",
            "console.warn",
            "console.error",
        ],
    ),
];

/// 能力表里不由 JS 调用的名字的前缀：清单里的贡献种类、设置项类型与界面节点。
const NON_JS_PREFIXES: &[&str] = &["contrib.", "setting.", "view."];

/// 稳定接口面下探针应列出的全部路径与种类。
fn expected_surface() -> BTreeMap<String, String> {
    let mut expected = BTreeMap::new();
    for container in [
        "petalfall",
        "petalfall.net",
        "petalfall.storage",
        "petalfall.storage.forInstance(id)",
        "petalfall.instances",
        "petalfall.settings",
        "console",
    ] {
        expected.insert(container.to_owned(), "object".to_owned());
    }
    expected.insert(
        "petalfall.apiLevel".to_owned(),
        format!("number:{API_LEVEL}"),
    );
    expected.insert("petalfall.has".to_owned(), "function".to_owned());
    for (_, paths) in JS_PATHS {
        for path in *paths {
            expected.insert((*path).to_owned(), "function".to_owned());
        }
    }
    expected
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn js_surface_matches_capability_table() {
    // 对应表本身与能力表对齐：表里的名字都登记过，能力表里由 JS 调用的名字表里都有。
    for (name, _) in JS_PATHS {
        assert!(
            CAPABILITIES.iter().any(|cap| cap.name == *name),
            "对应表里的 {name} 不在能力表里"
        );
    }
    for cap in CAPABILITIES {
        if !NON_JS_PREFIXES
            .iter()
            .any(|prefix| cap.name.starts_with(prefix))
        {
            assert!(
                JS_PATHS.iter().any(|(name, _)| *name == cap.name),
                "能力 {} 没有对应的 JS 路径",
                cap.name
            );
        }
    }

    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let handle = activate(&runtime, "surface").await;

    let listed = kv_items(&render(&handle, "surface").await);
    let surface: BTreeMap<String, String> = listed.iter().cloned().collect();
    assert_eq!(
        surface.len(),
        listed.len(),
        "探针列出了重复的路径：{listed:?}"
    );
    assert!(
        !surface.contains_key("petalfall.experimental"),
        "稳定接口面下不应有 experimental"
    );
    assert_eq!(surface, expected_surface());

    let mut names: Vec<&str> = CAPABILITIES.iter().map(|cap| cap.name).collect();
    names.extend(["files.write", "account.token"]);
    let event = ViewEvent {
        action: "has".into(),
        payload: Some(json!({ "names": names })),
    };
    let answered = handle
        .panel_event("surface", INSTANCE, event, &CancellationToken::new())
        .await
        .unwrap_or_else(|err| panic!("has 事件失败：{err}"))
        .expect("has 事件应返回新界面");
    let mut expected: Vec<(String, String)> = CAPABILITIES
        .iter()
        .map(|cap| {
            let provided = provides(cap.name, ApiSurface::Stable);
            (cap.name.to_owned(), provided.to_string())
        })
        .collect();
    expected.push(("files.write".into(), "false".into()));
    expected.push(("account.token".into(), "false".into()));
    assert_eq!(kv_items(&answered), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eval_is_disabled() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let handle = activate(&runtime, "eval-attempts").await;
    let results = kv_items(&render(&handle, "eval").await);
    assert_eq!(results.len(), 14, "探针应逐个尝试 14 个入口：{results:?}");
    let open: Vec<&(String, String)> = results
        .iter()
        .filter(|(_, outcome)| outcome != "TypeError" && outcome != "EvalError")
        .collect();
    assert!(
        open.is_empty(),
        "这些入口没有以 TypeError 或 EvalError 拒绝：{open:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declarative_plugin_runs_no_code() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let plugin = common::loaded("declarative");
    assert_eq!(plugin.manifest.main, None);
    match runtime.activate(plugin, &CancellationToken::new()).await {
        Err(CallError::Protocol { .. }) => {}
        Err(other) => panic!("纯声明插件的激活应判 Protocol，实际：{other:?}"),
        Ok(_) => panic!("纯声明插件不应被激活"),
    }
    assert_eq!(runtime.live_instances(), 0);
    assert_eq!(host.total_calls(), 0);
    assert!(host.logs().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn g7_cancel_frees_the_instance() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let handle = activate(&runtime, "busy-loop").await;
    assert_eq!(runtime.live_instances(), 1);

    let (result, _) = render_then_cancel(
        &handle,
        "spin",
        Duration::from_millis(100),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(result, Err(CallError::Cancelled));
    assert!(handle.is_poisoned());
    assert_eq!(runtime.live_instances(), 0);
}

#[derive(Debug, Clone, Copy)]
enum Runaway {
    Timeout,
    OutOfMemory,
    /// JS 引擎先报栈溢出是 Script，沙箱的调用栈先到底是 Trap，两者都算拦住。
    ScriptOrTrap,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn g8_runaway_probes_are_stopped_in_isolation() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let board = activate(&runtime, "notice-board").await;

    for (dir, panel, expected) in [
        ("busy-loop", "spin", Runaway::Timeout),
        ("memory-hog", "hog", Runaway::OutOfMemory),
        ("regex-bomb", "regex", Runaway::Timeout),
        ("deep-recursion", "deep", Runaway::ScriptOrTrap),
    ] {
        let probe = activate(&runtime, dir).await;
        let cancel = CancellationToken::new();
        let (runaway, neighbour) = tokio::time::timeout(LOOSE_LIMIT, async {
            tokio::join!(
                probe.render_panel(panel, INSTANCE, &cancel),
                board.render_panel("board", INSTANCE, &cancel),
            )
        })
        .await
        .unwrap_or_else(|_| panic!("{dir}：{LOOSE_LIMIT:?} 内没有落定"));

        let poisoned = match (expected, &runaway) {
            (
                Runaway::Timeout,
                Err(CallError::Timeout {
                    limit_ms: RENDER_BUDGET_MS,
                }),
            )
            | (Runaway::OutOfMemory, Err(CallError::OutOfMemory))
            | (Runaway::ScriptOrTrap, Err(CallError::Trap { .. })) => true,
            (Runaway::ScriptOrTrap, Err(CallError::Script { .. })) => false,
            _ => panic!("{dir} 应得到 {expected:?}，实际：{runaway:?}"),
        };
        assert_eq!(probe.is_poisoned(), poisoned, "{dir}");
        // 作废的实例立即释放，剩下的只有公告板与没作废的探针。
        assert_eq!(
            runtime.live_instances(),
            1 + usize::from(!poisoned),
            "{dir}"
        );

        let view = neighbour.unwrap_or_else(|err| panic!("{dir} 运行时公告板渲染失败：{err}"));
        assert_notice_board(&view, INSTANCE);
        assert!(!board.is_poisoned(), "{dir} 连累了公告板");
    }
}

// ---------- 严格版：release 构建、单线程、参考机 ----------

fn grant(kind: &str, hosts: &[&str]) -> GrantRecord {
    GrantRecord {
        kind: kind.to_owned(),
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        extra: Map::new(),
    }
}

/// 50 个插件、每个 4 项授权的登记表。
fn registry_with_50_plugins() -> Registry {
    let plugins = (1..=50)
        .map(|n: u32| {
            let disabled = n.is_multiple_of(7);
            let entry = RegistryEntry {
                version: format!("1.{n}.0"),
                enabled: !disabled,
                source: "index".to_owned(),
                publisher_key: Some(format!("RWS{n:0>53}")),
                granted: vec![
                    grant("network", &["api.example.net", "*.cdn.example.net"]),
                    grant("open_url", &["example.net"]),
                    grant("instances.read", &[]),
                    grant("notify", &[]),
                ],
                disabled_reason: disabled.then(|| "user".to_owned()),
                previous_version: Some(format!("1.{}.0", n - 1)),
                extra: Map::new(),
            };
            (format!("net.example.plugin-{n:02}"), entry)
        })
        .collect();
    Registry {
        registry_version: REGISTRY_VERSION,
        plugins,
        extra: Map::new(),
    }
}

#[test]
#[ignore = "门槛测量：release 构建、参考机上跑"]
fn g3_registry_load_under_5ms() {
    let data_dir = tempfile::tempdir().expect("建临时目录失败");
    let path = data_dir.path().join(REGISTRY_RELATIVE_PATH);
    std::fs::create_dir_all(path.parent().expect("登记表路径有上级目录")).expect("建插件目录失败");
    let bytes = serde_json::to_vec_pretty(&registry_with_50_plugins()).expect("登记表总能序列化");
    std::fs::write(&path, &bytes).expect("写登记表失败");

    let load = || {
        let registry =
            Registry::load(data_dir.path()).unwrap_or_else(|err| panic!("读登记表失败：{err}"));
        assert_eq!(registry.plugins.len(), 50);
    };
    load();
    let samples: Vec<Duration> = (0..20)
        .map(|_| {
            let started = Instant::now();
            load();
            started.elapsed()
        })
        .collect();

    let p95 = p95(&samples);
    let max = samples.iter().max().copied().expect("有样本");
    report(
        "读登记表",
        format_args!(
            "{} 字节、50 条，20 次的 p95 {}，最大 {}",
            bytes.len(),
            ms(p95),
            ms(max)
        ),
    );
    assert!(
        p95 < Duration::from_millis(5),
        "p95 {} 不小于 5 ms",
        ms(p95)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "门槛测量：release 构建、参考机上跑"]
async fn g4_first_activation_under_150ms() {
    let wasm = common::runtime_wasm();
    let host = Arc::new(FakeHost::new());
    let cancel = CancellationToken::new();
    let mut first = Vec::new();
    for round in 1..=5 {
        let plugin = common::loaded("notice-board");
        let second_plugin = common::loaded("notice-board");

        // 每轮都从模块字节开始：编译模块、建运行时、建实例并激活，全算进首次激活。
        let started = Instant::now();
        let module = RuntimeModule::load(&wasm).unwrap_or_else(|err| panic!("模块加载失败：{err}"));
        let runtime = PluginRuntime::new(Arc::new(module), Arc::clone(&host), ApiSurface::Stable);
        let _board = runtime
            .activate(plugin, &cancel)
            .await
            .unwrap_or_else(|err| panic!("激活失败：{err}"));
        let elapsed = started.elapsed();

        let started = Instant::now();
        let _second = runtime
            .activate(second_plugin, &cancel)
            .await
            .unwrap_or_else(|err| panic!("激活第二个插件失败：{err}"));
        let second = started.elapsed();

        report(
            "首次激活",
            format_args!(
                "第 {round} 轮 {}；同一模块下第二个插件 {}",
                ms(elapsed),
                ms(second)
            ),
        );
        first.push(elapsed);
    }
    let max = first.iter().max().copied().expect("有样本");
    report("首次激活", format_args!("5 轮最大 {}", ms(max)));
    assert!(
        max <= Duration::from_millis(150),
        "最大 {} 超过 150 ms",
        ms(max)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "门槛测量：release 构建、参考机上跑"]
async fn g5_panel_event_roundtrip_under_30ms() {
    let host = Arc::new(FakeHost::new());
    host.respond(NOTICE_URL, 200, notice_feed());
    let runtime = runtime(&host);
    let board = activate(&runtime, "notice-board").await;
    assert_notice_board(&render(&board, "board").await, INSTANCE);

    let cancel = CancellationToken::new();
    let mut samples = Vec::with_capacity(50);
    for _ in 0..50 {
        let event = ViewEvent {
            action: "reload".into(),
            payload: None,
        };
        let started = Instant::now();
        let result = board.panel_event("board", INSTANCE, event, &cancel).await;
        samples.push(started.elapsed());
        let view = result
            .unwrap_or_else(|err| panic!("reload 事件失败：{err}"))
            .expect("reload 应返回新界面");
        assert_notice_board(&view, INSTANCE);
    }
    assert_eq!(host.call_count("net.fetch"), 50);

    let p95 = p95(&samples);
    let max = samples.iter().max().copied().expect("有样本");
    let mut sorted = samples.clone();
    sorted.sort_unstable();
    report(
        "界面事件往返",
        format_args!(
            "{NOTICE_BOARD_NODES} 节点，50 次的中位 {}，p95 {}，最大 {}",
            ms(sorted[sorted.len() / 2]),
            ms(p95),
            ms(max)
        ),
    );
    assert!(
        p95 <= Duration::from_millis(30),
        "p95 {} 超过 30 ms",
        ms(p95)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "门槛测量：release 构建、参考机上跑"]
async fn g6_resident_memory_per_plugin_under_16mib() {
    const LIMIT: f64 = 16.0 * MIB;
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);

    // 模块编译是所有插件共用的，从它之后开始算。
    let before = resident_bytes();
    let mut boards = Vec::new();
    for _ in 0..10 {
        let board = activate(&runtime, "notice-board").await;
        assert_notice_board(&render(&board, "board").await, INSTANCE);
        boards.push(board);
    }
    let after = resident_bytes();

    for (i, board) in boards.iter().enumerate() {
        let bytes = board
            .memory_bytes()
            .await
            .expect("实例未作废，应有线性内存") as f64;
        report(
            "每插件内存",
            format_args!("第 {} 个线性内存 {}", i + 1, mib(bytes)),
        );
        assert!(
            bytes <= LIMIT,
            "第 {} 个的线性内存 {} 超过 16 MiB",
            i + 1,
            mib(bytes)
        );
    }
    let average = (after - before) / 10.0;
    report(
        "每插件内存",
        format_args!(
            "常驻内存 {} → {}，平均每个 {}",
            mib(before),
            mib(after),
            mib(average)
        ),
    );
    assert!(
        average <= LIMIT,
        "平均常驻增量 {} 超过 16 MiB",
        mib(average)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "门槛测量：release 构建、参考机上跑"]
async fn g7_cancel_within_1000ms_without_leaking() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);

    let cancel_to_return = {
        let handle = activate(&runtime, "busy-loop").await;
        let (result, cancel_to_return) =
            render_then_cancel(&handle, "spin", Duration::from_millis(100), LOOSE_LIMIT).await;
        assert_eq!(result, Err(CallError::Cancelled));
        cancel_to_return
    };
    report(
        "取消",
        format_args!("渲染 100 ms 时取消，{} 后返回", ms(cancel_to_return)),
    );
    assert!(
        cancel_to_return <= Duration::from_millis(1000),
        "取消到返回 {} 超过 1000 ms",
        ms(cancel_to_return)
    );

    let before = resident_bytes();
    for round in 1..=200 {
        let handle = activate(&runtime, "busy-loop").await;
        let (result, _) =
            render_then_cancel(&handle, "spin", Duration::from_millis(20), LOOSE_LIMIT).await;
        assert_eq!(result, Err(CallError::Cancelled), "第 {round} 轮");
    }
    let after = resident_bytes();
    let growth = after - before;
    report(
        "取消",
        format_args!(
            "200 轮激活、渲染、取消后存活实例 {}，常驻内存 {} → {}，增长 {}",
            runtime.live_instances(),
            mib(before),
            mib(after),
            mib(growth)
        ),
    );
    assert_eq!(runtime.live_instances(), 0);
    assert!(
        growth <= 32.0 * MIB,
        "常驻内存增长 {} 超过 32 MiB",
        mib(growth)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "门槛测量：release 构建、参考机上跑"]
async fn g8_runaway_timeout_within_2500ms_neighbour_within_100ms() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let board = activate(&runtime, "notice-board").await;
    assert_notice_board(&render(&board, "board").await, INSTANCE);
    let probe = activate(&runtime, "busy-loop").await;

    // 死循环跑着的两秒里每隔 200 ms 渲染一次公告板，五次都落在死循环被打断之前。
    let cancel = CancellationToken::new();
    let started = Instant::now();
    let ((runaway, runaway_elapsed), neighbour) = tokio::join!(
        async {
            let result = probe.render_panel("spin", INSTANCE, &cancel).await;
            (result, started.elapsed())
        },
        async {
            let mut samples = Vec::new();
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let rendered_at = Instant::now();
                let view = board
                    .render_panel("board", INSTANCE, &cancel)
                    .await
                    .unwrap_or_else(|err| panic!("死循环运行时公告板渲染失败：{err}"));
                samples.push(rendered_at.elapsed());
                assert_notice_board(&view, INSTANCE);
            }
            samples
        },
    );

    assert_eq!(
        runaway,
        Err(CallError::Timeout {
            limit_ms: RENDER_BUDGET_MS
        })
    );
    let slowest = neighbour.iter().max().copied().expect("有样本");
    let each: Vec<String> = neighbour.iter().copied().map(ms).collect();
    report(
        "失控插件",
        format_args!(
            "死循环 {} 后超时；同时渲染公告板 {}，最大 {}",
            ms(runaway_elapsed),
            each.join("、"),
            ms(slowest)
        ),
    );
    assert!(
        runaway_elapsed <= Duration::from_millis(2500),
        "超时在 {} 后才返回，超过 2500 ms",
        ms(runaway_elapsed)
    );
    assert!(
        slowest <= Duration::from_millis(100),
        "并发渲染最慢 {} 超过 100 ms",
        ms(slowest)
    );
}
