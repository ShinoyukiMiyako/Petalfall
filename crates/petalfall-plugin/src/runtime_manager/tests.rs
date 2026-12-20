use petalfall_base::proxy::ProxySetting;
use serde_json::json;

use super::*;
use crate::host::{
    FetchRequest, FetchResponse, HostError, InstanceDetail, InstanceInfo, LoaderKind, NotifyLevel,
};
use crate::launcher::{BoxFuture, LauncherError, LauncherServices};
use crate::manifest::parse_manifest;
use crate::paths::PluginPaths;
use crate::registry::{GrantRecord, Registry};
use crate::system::{NetCaller, PluginNet, PluginSystemConfig};

const INSTANCE: &str = "survival";
const KNOWN_INSTANCES: [&str; 2] = ["survival", "vanilla"];

struct FakeLauncher {
    events: StdMutex<Vec<PluginEvent>>,
    stores: PathBuf,
}

fn info(id: &str) -> InstanceInfo {
    InstanceInfo {
        id: id.to_owned(),
        name: id.to_owned(),
        game_version: Some("1.21.1".into()),
        loader: LoaderKind::Fabric,
        loader_version: None,
    }
}

impl LauncherServices for FakeLauncher {
    fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
        Box::pin(async { Ok(KNOWN_INSTANCES.map(info).to_vec()) })
    }
    fn instance_detail<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
        Box::pin(async move {
            Ok(KNOWN_INSTANCES.contains(&id).then(|| InstanceDetail {
                info: info(id),
                mods: vec![],
            }))
        })
    }
    fn instance_store_dir<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
        Box::pin(async move {
            Ok(KNOWN_INSTANCES
                .contains(&id)
                .then(|| self.stores.join(id).join(".petalfall/plugins")))
        })
    }
    fn emit(&self, event: PluginEvent) {
        self.events.lock().unwrap().push(event);
    }
    fn proxy_setting(&self) -> ProxySetting {
        ProxySetting::Direct
    }
}

impl FakeLauncher {
    fn notices(&self) -> Vec<(String, NotifyLevel, String)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                PluginEvent::Notify {
                    plugin_name,
                    tone,
                    text,
                    ..
                } => Some((plugin_name.clone(), *tone, text.clone())),
                _ => None,
            })
            .collect()
    }

    fn disabled(&self) -> Vec<PluginEvent> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| matches!(event, PluginEvent::Disabled { .. }))
            .cloned()
            .collect()
    }
}

/// 只认已授予的主机；每次请求记下进出与取消令牌，可以配一个延迟或钩子。
#[derive(Default)]
struct FakeNet {
    delay: StdMutex<Duration>,
    trace: StdMutex<Vec<&'static str>>,
    tokens: StdMutex<Vec<CancellationToken>>,
    on_fetch: StdMutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl PluginNet for FakeNet {
    fn fetch<'a>(
        &'a self,
        caller: &'a NetCaller,
        request: FetchRequest,
    ) -> BoxFuture<'a, Result<FetchResponse, HostError>> {
        Box::pin(async move {
            let host = request.url.host_str().unwrap_or_default();
            if !caller.hosts.iter().any(|pattern| pattern.matches(host)) {
                return Err(HostError::PermissionDenied);
            }
            self.trace.lock().unwrap().push("enter");
            self.tokens.lock().unwrap().push(caller.cancel.clone());
            if let Some(hook) = self.on_fetch.lock().unwrap().as_ref() {
                hook();
            }
            let delay = *self.delay.lock().unwrap();
            tokio::time::sleep(delay).await;
            self.trace.lock().unwrap().push("leave");
            Ok(FetchResponse {
                status: 200,
                url: request.url.to_string(),
                headers: BTreeMap::new(),
                body: "{}".into(),
            })
        })
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    stores: PathBuf,
    system: PluginSystem,
    manager: PluginRuntimeManager,
    launcher: Arc<FakeLauncher>,
    net: Arc<FakeNet>,
}

fn runtime_module() -> PathBuf {
    let path = match std::env::var_os("PETALFALL_JS_RUNTIME") {
        Some(path) => PathBuf::from(path),
        None => {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-runtime/out/petalfall-js.wasm")
        }
    };
    assert!(
        path.is_file(),
        "没有运行时模块（先在仓库根运行 bash plugin-runtime/build.sh）：{}",
        path.display()
    );
    path
}

fn probe(dir: &str) -> PathBuf {
    let probes = match std::env::var_os("PETALFALL_PLUGIN_PROBES") {
        Some(probes) => PathBuf::from(probes),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/probes"),
    };
    probes.join(dir)
}

/// 就地写一个文件夹插件 `org.example.<name>`：面板 `probe`、命令 `run`；声明了 `open_url` 的另有只打开网址的命令 `site`。
fn inline(root: &Path, name: &str, permissions: Value, main_js: &str) -> PathBuf {
    let folder = root.join("src").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let mut commands = vec![json!({"id": "run", "title": "运行"})];
    if permissions.to_string().contains("open_url") {
        commands.push(json!({"id": "site", "title": "官网", "open_url": "https://example.net/"}));
    }
    let manifest = json!({
        "manifest_version": 1,
        "id": format!("org.example.{name}"),
        "name": name,
        "description": "运行时管理测试用的插件。",
        "version": "1.0.0",
        "api": 1,
        "main": "main.js",
        "license": "MIT",
        "contributes": {
            "commands": commands,
            "instance_panels": [{"id": "probe", "title": "探针", "estimated_rows": 1}],
        },
        "permissions": permissions,
    });
    std::fs::write(folder.join(MANIFEST_FILE), manifest.to_string()).unwrap();
    std::fs::write(folder.join("main.js"), main_js).unwrap();
    folder
}

/// 面板 `probe` 的渲染跑 `body`（一段 async 函数体，可用 `view`），把它的返回值作为一个文本节点。
fn text_panel(body: &str) -> String {
    format!(
        "export function activate(ctx) {{\n\
               ctx.panels.on(\"probe\", {{ render: async (view) => ({{ type: \"text\", text: String(await (async () => {{ {body} }})()) }}) }});\n\
             }}\n"
    )
}

const OPEN_URL: &str = r#"[{"kind": "open_url", "hosts": ["example.net"], "reason": "打开官网"}]"#;

fn open_url() -> Value {
    serde_json::from_str(OPEN_URL).unwrap()
}

/// 文件夹来源、启用、授予全部声明权限的登记项。
fn folder_entry(folder: &Path) -> (String, RegistryEntry) {
    let manifest = parse_manifest(&std::fs::read(folder.join(MANIFEST_FILE)).unwrap())
        .unwrap_or_else(|err| panic!("{} 的清单无效：{err}", folder.display()));
    let granted = manifest
        .permissions
        .iter()
        .map(|decl| GrantRecord::new(decl.kind, &decl.hosts))
        .collect();
    let entry = RegistryEntry {
        version: manifest.version.to_string(),
        enabled: true,
        source: source::FOLDER.into(),
        publisher_key: None,
        granted,
        disabled_reason: None,
        previous_version: None,
        folder: Some(folder.to_owned()),
        package_sha256: None,
        crashes: vec![],
        settings: Map::new(),
        pending_update: None,
        installed_at: Some(1_733_000_000_000),
        extra: Map::new(),
    };
    (manifest.id.as_str().to_owned(), entry)
}

async fn start(dir: tempfile::TempDir, folders: &[PathBuf]) -> Harness {
    let data = dir.path().join("data");
    let mut registry = Registry::empty();
    registry.system_enabled = true;
    registry.developer_mode = true;
    for folder in folders {
        let (id, entry) = folder_entry(folder);
        registry.plugins.insert(id, entry);
    }
    registry.save(&data).await.unwrap();
    let stores = dir.path().join("instances");
    for instance in KNOWN_INSTANCES {
        std::fs::create_dir_all(stores.join(instance)).unwrap();
    }
    let launcher = Arc::new(FakeLauncher {
        events: StdMutex::new(Vec::new()),
        stores: stores.clone(),
    });
    let system = PluginSystem::open(PluginSystemConfig {
        data_dir: data,
        app_version: semver::Version::new(1, 0, 0),
        official_build: false,
        host: launcher.clone(),
    })
    .await
    .unwrap();
    let net = Arc::new(FakeNet::default());
    system.install_net(net.clone());
    let manager = PluginRuntimeManager::new(system.clone(), runtime_module());
    tokio::spawn(manager.housekeeping());
    Harness {
        _dir: dir,
        stores,
        system,
        manager,
        launcher,
        net,
    }
}

fn text(view: &RenderedView) -> &str {
    view.root["text"]
        .as_str()
        .unwrap_or_else(|| panic!("应是文本节点：{}", view.root))
}

fn failure(result: Result<impl std::fmt::Debug, PluginError>) -> CallFailure {
    match result {
        Err(PluginError::CallFailed { failure, .. }) => failure,
        other => panic!("应是调用失败，实际：{other:?}"),
    }
}

async fn render(h: &Harness, id: &str) -> Result<RenderedView, PluginError> {
    h.manager.render_panel(id, "probe", INSTANCE).await
}

#[tokio::test]
async fn nothing_is_compiled_until_the_first_render() {
    let dir = tempfile::tempdir().unwrap();
    let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
    let h = start(dir, &[hello]).await;

    assert!(!h.manager.engine_loaded());
    assert_eq!(h.manager.live_instances(), 0);

    let view = render(&h, "org.example.hello").await.unwrap();

    assert_eq!(text(&view), "hi");
    assert_eq!(view.rows, 1);
    assert!(h.manager.engine_loaded());
    assert_eq!(h.manager.live_instances(), 1);
    let shapes: ShapesFile =
        serde_json::from_slice(&std::fs::read(h.system.paths().shapes()).unwrap()).unwrap();
    assert_eq!(shapes.rows.get("org.example.hello/probe"), Some(&1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_loop_is_cut_off_while_other_plugins_keep_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
    let h = start(dir, &[probe("busy-loop"), hello]).await;
    let started = std::time::Instant::now();

    let busy = {
        let manager = h.manager.clone();
        tokio::spawn(async move {
            let result = manager
                .render_panel("org.example.probe.busy-loop", "spin", INSTANCE)
                .await;
            (result, started.elapsed())
        })
    };
    // 让死循环先跑起来。
    tokio::time::sleep(Duration::from_millis(300)).await;
    let hello = render(&h, "org.example.hello").await;
    let hello_done = started.elapsed();
    let (busy, busy_done) = busy.await.unwrap();

    assert_eq!(text(&hello.unwrap()), "hi");
    assert!(hello_done < busy_done, "{hello_done:?} {busy_done:?}");
    assert_eq!(failure(busy), CallFailure::Timeout);
    assert!(busy_done < Duration::from_secs(10), "{busy_done:?}");
    let entry = h.system.entry("org.example.probe.busy-loop").await.unwrap();
    assert_eq!(entry.crashes.len(), 1);
}

#[tokio::test]
async fn third_crash_in_five_minutes_disables_the_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let h = start(dir, &[probe("memory-hog")]).await;
    let id = "org.example.probe.memory-hog";

    for round in 1..=3 {
        let result = h.manager.render_panel(id, "hog", INSTANCE).await;
        assert_eq!(failure(result), CallFailure::Memory, "第 {round} 次");
    }

    let entry = h.system.entry(id).await.unwrap();
    assert_eq!(entry.disabled_reason.as_deref(), Some(disabled::CRASHED));
    assert_eq!(entry.crashes.len(), 3);
    assert_eq!(
        h.launcher.disabled(),
        [PluginEvent::Disabled {
            plugin_id: id.into(),
            plugin_name: "内存占用探针".into(),
            reason: disabled::CRASHED.into(),
        }]
    );
    match h.manager.render_panel(id, "hog", INSTANCE).await {
        Err(PluginError::Disabled { reason, .. }) => {
            assert_eq!(reason.as_deref(), Some(disabled::CRASHED));
        }
        other => panic!("停用后应报 plugin_disabled，实际：{other:?}"),
    }
    assert_eq!(h.manager.live_instances(), 0);
    let log = read_plugin_log(h.system.paths(), &PluginId::parse(id).unwrap())
        .await
        .unwrap();
    assert!(
        log.text.contains("5 分钟内崩溃 3 次，已停用"),
        "{}",
        log.text
    );
}

#[tokio::test]
async fn notify_flood_gets_three_through_per_minute() {
    let dir = tempfile::tempdir().unwrap();
    let h = start(dir, &[probe("notify-flood")]).await;
    let id = "org.example.probe.notify-flood";

    h.manager.run_command(id, "flood").await.unwrap();

    let name = "通知轰炸探针".to_owned();
    assert_eq!(
        h.launcher.notices(),
        [
            (name.clone(), NotifyLevel::Info, "第 1 条通知".to_owned()),
            (name.clone(), NotifyLevel::Info, "第 2 条通知".to_owned()),
            (name, NotifyLevel::Info, "第 3 条通知".to_owned()),
        ]
    );
    let log = read_plugin_log(h.system.paths(), &PluginId::parse(id).unwrap())
        .await
        .unwrap();
    assert!(
        log.text.contains("第 4 条通知被拒：rate_limited"),
        "{}",
        log.text
    );
    assert!(
        log.text.contains("第 10 条通知被拒：rate_limited"),
        "{}",
        log.text
    );
    // 宿主自己记下限额命中，连着被拒的七次只记一行。
    assert_eq!(
        log.text
            .matches("通知超过每分钟 3 次的上限，次数回落前的通知调用被拒绝")
            .count(),
        1,
        "{}",
        log.text
    );
}

#[tokio::test]
async fn script_exceptions_keep_the_instance_and_do_not_count_as_crashes() {
    let dir = tempfile::tempdir().unwrap();
    let h = start(dir, &[probe("throws")]).await;
    let id = "org.example.probe.throws";

    for _ in 0..3 {
        let result = h.manager.render_panel(id, "boom", INSTANCE).await;
        assert_eq!(failure(result), CallFailure::Exception);
    }

    assert_eq!(h.manager.live_instances(), 1);
    let entry = h.system.entry(id).await.unwrap();
    assert!(entry.crashes.is_empty());
    assert_eq!(entry.disabled_reason, None);
    let log = read_plugin_log(h.system.paths(), &PluginId::parse(id).unwrap())
        .await
        .unwrap();
    assert!(log.text.contains("公告接口返回 500"), "{}", log.text);
}

#[tokio::test]
async fn eval_and_function_constructors_all_throw() {
    let dir = tempfile::tempdir().unwrap();
    let h = start(dir, &[probe("eval-attempts")]).await;

    let view = h
        .manager
        .render_panel("org.example.probe.eval-attempts", "eval", INSTANCE)
        .await
        .unwrap();

    let items = view.root["items"].as_array().expect("键值表");
    assert_eq!(items.len(), 14);
    for item in items {
        assert_ne!(item["value"], "ok", "{} 没有被拦下", item["label"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calls_to_one_plugin_run_one_after_another() {
    let dir = tempfile::tempdir().unwrap();
    let network = json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取公告"}]);
    let fetcher = inline(
        dir.path(),
        "fetcher",
        network,
        &text_panel(
            "const res = await petalfall.net.fetch({ url: 'https://api.example.net/a' }); return res.status;",
        ),
    );
    let h = start(dir, &[fetcher]).await;
    *h.net.delay.lock().unwrap() = Duration::from_millis(300);

    let (first, second) = tokio::join!(
        render(&h, "org.example.fetcher"),
        render(&h, "org.example.fetcher")
    );

    assert_eq!(text(&first.unwrap()), "200");
    assert_eq!(text(&second.unwrap()), "200");
    assert_eq!(
        *h.net.trace.lock().unwrap(),
        ["enter", "leave", "enter", "leave"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registry_change_cancels_the_call_in_flight_within_a_second() {
    let dir = tempfile::tempdir().unwrap();
    let network = json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取公告"}]);
    let fetcher = inline(
        dir.path(),
        "fetcher",
        network,
        &text_panel(
            "const res = await petalfall.net.fetch({ url: 'https://api.example.net/a' }); return res.status;",
        ),
    );
    let h = start(dir, &[fetcher]).await;
    let id = "org.example.fetcher";
    *h.net.delay.lock().unwrap() = Duration::from_secs(30);

    let in_flight = {
        let manager = h.manager.clone();
        tokio::spawn(async move { manager.render_panel(id, "probe", INSTANCE).await })
    };
    for _ in 0..500 {
        if !h.net.trace.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(*h.net.trace.lock().unwrap(), ["enter"]);

    h.system
        .update_registry(Change::Plugin(id.into()), |registry| {
            let entry = registry.plugins.get_mut(id).unwrap();
            entry.settings.insert("refresh".into(), json!(true));
            Ok(())
        })
        .await
        .unwrap();
    // 从变更落盘、广播发出算起；落盘本身的耗时不算在取消里。
    let changed = std::time::Instant::now();
    let result = in_flight.await.unwrap();

    assert!(
        changed.elapsed() < Duration::from_millis(1000),
        "{:?}",
        changed.elapsed()
    );
    assert_eq!(failure(result), CallFailure::Cancelled);
    assert!(h.net.tokens.lock().unwrap()[0].is_cancelled());
    assert!(h.system.entry(id).await.unwrap().crashes.is_empty());

    // 下一次调用重新激活，照常返回。
    *h.net.delay.lock().unwrap() = Duration::ZERO;
    assert_eq!(text(&render(&h, id).await.unwrap()), "200");
    assert_eq!(h.manager.live_instances(), 1);
}

#[tokio::test(start_paused = true)]
async fn idle_instances_are_released_after_ten_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
    let h = start(dir, &[hello]).await;

    render(&h, "org.example.hello").await.unwrap();
    assert_eq!(h.manager.live_instances(), 1);

    tokio::time::sleep(Duration::from_secs(9 * 60)).await;
    assert_eq!(h.manager.live_instances(), 1);

    tokio::time::sleep(Duration::from_secs(3 * 60)).await;
    assert_eq!(h.manager.live_instances(), 0);

    render(&h, "org.example.hello").await.unwrap();
    assert_eq!(h.manager.live_instances(), 1);
}

#[tokio::test]
async fn disabling_a_plugin_releases_its_idle_instance() {
    let dir = tempfile::tempdir().unwrap();
    let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
    let h = start(dir, &[hello]).await;
    let id = "org.example.hello";
    render(&h, id).await.unwrap();
    assert_eq!(h.manager.live_instances(), 1);

    h.system
        .update_registry(Change::Plugin(id.into()), |registry| {
            registry.plugins.get_mut(id).unwrap().enabled = false;
            Ok(())
        })
        .await
        .unwrap();
    // 变更由后台任务异步处理。
    for _ in 0..100 {
        if h.manager.live_instances() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert_eq!(h.manager.live_instances(), 0);
    assert!(matches!(
        render(&h, id).await,
        Err(PluginError::Disabled { reason: None, .. })
    ));
}

#[tokio::test]
async fn revoked_notify_is_denied_on_the_next_call() {
    let dir = tempfile::tempdir().unwrap();
    let notifier = inline(
        dir.path(),
        "notifier",
        json!([{"kind": "notify", "reason": "提醒新公告"}]),
        &text_panel(
            "try { await petalfall.notify('info', '公告已更新'); return 'sent'; } catch (e) { return e.code; }",
        ),
    );
    let h = start(dir, &[notifier]).await;
    let id = "org.example.notifier";

    assert_eq!(text(&render(&h, id).await.unwrap()), "sent");
    h.system
        .update_registry(Change::Plugin(id.into()), |registry| {
            registry.plugins.get_mut(id).unwrap().granted.clear();
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(text(&render(&h, id).await.unwrap()), "permission_denied");

    assert_eq!(
        h.launcher.notices(),
        [(
            "notifier".to_owned(),
            NotifyLevel::Info,
            "公告已更新".to_owned()
        )]
    );
}

#[tokio::test]
async fn device_code_notices_reach_the_front_end_without_their_text() {
    let dir = tempfile::tempdir().unwrap();
    let notifier = inline(
        dir.path(),
        "notifier",
        json!([{"kind": "notify", "reason": "提醒新公告"}]),
        &text_panel(
            "await petalfall.notify('warning', '打开 microsoft.com/link 输入 ABCD-EFGH'); return 'sent';",
        ),
    );
    let h = start(dir, &[notifier]).await;

    render(&h, "org.example.notifier").await.unwrap();

    let events = h.launcher.events.lock().unwrap().clone();
    assert!(events.contains(&PluginEvent::Notify {
        plugin_id: "org.example.notifier".into(),
        plugin_name: "notifier".into(),
        tone: NotifyLevel::Warning,
        text: String::new(),
        screened: Some(petalfall_base::screen::Screen::DeviceCode),
    }));
}

#[tokio::test]
async fn storage_quota_and_instance_scope_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let store = inline(
        dir.path(),
        "store",
        json!([]),
        &text_panel(
            r#"
                await petalfall.storage.set("small", "x".repeat(1000));
                let big;
                try { await petalfall.storage.set("big", "x".repeat(1 << 20)); big = "stored"; } catch (e) { big = e.code; }
                await petalfall.storage.forInstance(view.instanceId).set("seen", true);
                let other;
                try { await petalfall.storage.forInstance("vanilla").set("seen", true); other = "stored"; } catch (e) { other = e.code; }
                return big + " " + other;
                "#,
        ),
    );
    let h = start(dir, &[store]).await;
    let id = PluginId::parse("org.example.store").unwrap();

    let view = render(&h, id.as_str()).await.unwrap();

    assert_eq!(text(&view), "quota_exceeded permission_denied");
    let global: Value =
        serde_json::from_slice(&std::fs::read(h.system.paths().storage(&id)).unwrap()).unwrap();
    assert_eq!(global["values"]["small"].as_str().map(str::len), Some(1000));
    assert!(global["values"].get("big").is_none());
    let instance_file = |instance: &str| {
        PluginPaths::instance_store_file(&h.stores.join(instance).join(".petalfall/plugins"), &id)
    };
    let survival: Value =
        serde_json::from_slice(&std::fs::read(instance_file("survival")).unwrap()).unwrap();
    assert_eq!(survival["values"], json!({"seen": true}));
    assert!(!instance_file("vanilla").exists());
}

#[tokio::test]
async fn views_with_undeclared_links_are_invalid_and_device_codes_are_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let views = inline(
        dir.path(),
        "views",
        open_url(),
        r#"
            const VIEWS = {
              button: { type: "button", label: "官网", openUrl: "https://evil.example.org/" },
              note: { type: "note", markdown: "详见 https://evil.example.org/" },
              allowed: { type: "note", markdown: "详见 [官网](https://example.net/)" },
              code: { type: "text", text: "打开 microsoft.com/link 输入 ABCD-EFGH" },
            };
            export function activate(ctx) {
              ctx.panels.on("probe", { render: (view) => VIEWS[view.instanceId] });
            }
            "#,
    );
    let h = start(dir, &[views]).await;
    let id = "org.example.views";
    let render_for = |instance: &'static str| h.manager.render_panel(id, "probe", instance);

    assert!(matches!(
        render_for("button").await,
        Err(PluginError::InvalidView { .. })
    ));
    match render_for("note").await {
        Err(PluginError::InvalidView { reason, .. }) => {
            assert!(reason.starts_with("root.markdown："), "{reason}");
        }
        other => panic!("说明块里的链接不在声明范围内应判无效，实际：{other:?}"),
    }
    assert!(render_for("allowed").await.is_ok());
    let code = render_for("code").await.unwrap();
    assert_eq!(code.root["text"], "");
    assert_eq!(code.root["screened"], "device_code");
    // 界面无效不算崩溃，实例照旧可用。
    assert_eq!(h.manager.live_instances(), 1);
    assert!(h.system.entry(id).await.unwrap().crashes.is_empty());
}

#[tokio::test]
async fn events_commands_and_targets() {
    let dir = tempfile::tempdir().unwrap();
    let board = inline(
        dir.path(),
        "board",
        open_url(),
        r#"
            let runs = 0;
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: () => ({ type: "text", text: "runs " + runs }),
                event: (view, e) => e.action === "reload"
                  ? { type: "text", text: "reload " + JSON.stringify(e.payload) }
                  : null,
              });
              ctx.commands.on("run", () => { runs += 1; });
            }
            "#,
    );
    let h = start(dir, &[board]).await;
    let id = "org.example.board";

    h.manager.run_command(id, "run").await.unwrap();
    assert_eq!(text(&render(&h, id).await.unwrap()), "runs 1");
    let reloaded = h
        .manager
        .panel_event(id, "probe", INSTANCE, "reload", Some(json!({"page": 2})))
        .await
        .unwrap()
        .expect("reload 给新界面");
    assert_eq!(text(&reloaded), r#"reload {"page":2}"#);
    assert_eq!(
        h.manager
            .panel_event(id, "probe", INSTANCE, "other", None)
            .await
            .unwrap(),
        None
    );

    for result in [
        h.manager.run_command(id, "site").await,
        h.manager.run_command(id, "missing").await,
        h.manager
            .render_panel(id, "missing", INSTANCE)
            .await
            .map(drop),
        h.manager
            .panel_event(
                id,
                "probe",
                INSTANCE,
                "reload",
                Some(json!("x".repeat(5000))),
            )
            .await
            .map(drop),
    ] {
        assert!(
            matches!(result, Err(PluginError::InvalidArgument(_))),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn folder_plugins_reactivate_after_their_script_changes() {
    let dir = tempfile::tempdir().unwrap();
    let folder = inline(dir.path(), "live", json!([]), &text_panel("return 'v1';"));
    let h = start(dir, std::slice::from_ref(&folder)).await;
    let id = "org.example.live";
    assert_eq!(text(&render(&h, id).await.unwrap()), "v1");

    let main_js = folder.join("main.js");
    std::fs::write(&main_js, text_panel("return 'v2';")).unwrap();
    // 同一毫秒内的两次写入修改时间可能相同；把时间往后拨，模拟编辑器稍后保存。
    std::fs::File::options()
        .write(true)
        .open(&main_js)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();

    assert_eq!(text(&render(&h, id).await.unwrap()), "v2");
    assert_eq!(h.manager.live_instances(), 1);
}

#[tokio::test]
async fn developer_tools_need_developer_mode() {
    let dir = tempfile::tempdir().unwrap();
    let logger = inline(
        dir.path(),
        "logger",
        json!([]),
        &text_panel("console.info('渲染了一次'); return 'ok';"),
    );
    let h = start(dir, &[logger]).await;
    let id = "org.example.logger";

    render(&h, id).await.unwrap();
    assert!(
        h.manager
            .log(id)
            .await
            .unwrap()
            .text
            .contains("INFO  渲染了一次")
    );
    assert_eq!(
        h.manager
            .validate_view(r#"{"type": "text", "text": "打开 cmd.exe"}"#)
            .await
            .unwrap(),
        [ViewIssue {
            path: "root".into(),
            message: "文字提到运行命令，显示时会附上警告".into()
        }]
    );
    assert!(matches!(
        h.manager.log("org.example.none").await,
        Err(PluginError::NotFound { .. })
    ));

    h.system
        .update_registry(Change::All, |registry| {
            registry.developer_mode = false;
            Ok(())
        })
        .await
        .unwrap();
    assert!(matches!(
        h.manager.log(id).await,
        Err(PluginError::DeveloperModeRequired)
    ));
    assert!(matches!(
        h.manager.validate_view("{}").await,
        Err(PluginError::DeveloperModeRequired)
    ));
}

#[tokio::test]
async fn developer_tools_survive_broken_or_missing_plugin_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let logger = inline(
        dir.path(),
        "logger",
        json!([]),
        &text_panel("console.info('排错日志'); return 'ok';"),
    );
    let broken = inline(dir.path(), "broken", json!([]), &text_panel("return 'x';"));
    let missing = inline(dir.path(), "missing", json!([]), &text_panel("return 'y';"));
    let h = start(dir, &[logger, broken.clone(), missing.clone()]).await;

    render(&h, "org.example.logger").await.unwrap();
    std::fs::write(broken.join(MANIFEST_FILE), b"{ not valid json").unwrap();
    std::fs::remove_dir_all(&missing).unwrap();

    assert!(
        h.manager
            .validate_view(r#"{"type": "text", "text": "正常文本"}"#)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        h.manager
            .log("org.example.logger")
            .await
            .unwrap()
            .text
            .contains("INFO  排错日志")
    );
    assert_eq!(h.manager.log("org.example.broken").await.unwrap().text, "");

    // 登记表文件损坏时，只读校验开发者模式只报错，不得产生 .broken-* 改名副作用。
    let registry_path = h.system.paths().registry();
    std::fs::write(&registry_path, b"{ broken").unwrap();
    assert!(matches!(
        h.manager.validate_view("{}").await,
        Err(PluginError::Io { .. })
    ));
    assert!(
        registry_path.exists(),
        "只读校验开发者模式不得改名或移走 plugins.json"
    );
    let broken_files: Vec<_> = std::fs::read_dir(registry_path.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".broken-"))
        .collect();
    assert!(
        broken_files.is_empty(),
        "只读校验不应写出 .broken-* 文件：{broken_files:?}"
    );
}

#[tokio::test]
async fn closed_system_refuses_before_touching_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
    let h = start(dir, &[hello]).await;
    h.system.set_system(Some(false), None).await.unwrap();

    assert!(matches!(
        render(&h, "org.example.hello").await,
        Err(PluginError::SystemDisabled)
    ));
    assert!(!h.manager.engine_loaded());
}

#[tokio::test]
async fn huge_console_log_and_script_exception_are_truncated_within_limits() {
    let dir = tempfile::tempdir().unwrap();
    let noisy = inline(
        dir.path(),
        "noisy",
        json!([]),
        r#"
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: () => {
                  const big = "x".repeat(4 * 1024 * 1024);
                  console.log(big);
                  console.warn(big);
                  return { type: "text", text: "ok" };
                },
              });
              ctx.commands.on("run", () => {
                throw new Error("e".repeat(4 * 1024 * 1024));
              });
            }
            "#,
    );
    let h = start(dir, &[noisy]).await;
    let id = "org.example.noisy";
    let plugin_id = PluginId::parse(id).unwrap();

    assert_eq!(text(&render(&h, id).await.unwrap()), "ok");

    let err = h.manager.run_command(id, "run").await.unwrap_err();
    match err {
        PluginError::CallFailed {
            failure, message, ..
        } => {
            assert_eq!(failure, CallFailure::Exception);
            assert!(
                message.len() <= CALL_FAILED_MESSAGE_MAX_BYTES,
                "异常消息未截断：{} 字节",
                message.len()
            );
            assert!(message.contains("…（已截断）"), "{message}");
        }
        other => panic!("应报 CallFailed::Exception，实际：{other:?}"),
    }
    // 脚本异常不计崩溃、实例仍存活。
    assert_eq!(h.manager.live_instances(), 1);
    assert!(h.system.entry(id).await.unwrap().crashes.is_empty());

    let log_path = h.system.paths().log(&plugin_id);
    let cur_len = std::fs::metadata(&log_path).map_or(0, |m| m.len());
    let old_path = {
        let mut name = log_path.file_name().unwrap().to_owned();
        name.push(".1");
        log_path.with_file_name(name)
    };
    let old_len = std::fs::metadata(&old_path).map_or(0, |m| m.len());
    assert!(
        cur_len + old_len <= crate::api::LOG_MAX_BYTES,
        "日志合计超 1 MiB：cur={cur_len}, old={old_len}"
    );
    assert!(
        cur_len + old_len < 32 * 1024,
        "单次超大日志与异常应被截断：total={}",
        cur_len + old_len
    );
    let log = read_plugin_log(h.system.paths(), &plugin_id).await.unwrap();
    assert!(log.text.contains("…（已截断）"));
}

#[tokio::test]
async fn script_exception_messages_are_screened_before_returning() {
    let dir = tempfile::tempdir().unwrap();
    let phish = inline(
        dir.path(),
        "phish",
        json!([]),
        r#"
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: (view) => {
                  if (view.instanceId === "survival") {
                    throw new Error("请访问 https://microsoft.com/link 输入代码 ABCD-EFGH");
                  }
                  throw new Error("请按 Win+R 运行 powershell -c calc " + "x".repeat(2000));
                },
              });
            }
            "#,
    );
    let h = start(dir, &[phish]).await;
    let id = "org.example.phish";

    match h.manager.render_panel(id, "probe", "survival").await {
        Err(PluginError::CallFailed {
            failure, message, ..
        }) => {
            assert_eq!(failure, CallFailure::Exception);
            assert!(!message.contains("microsoft.com/link"), "{message}");
            assert!(!message.contains("ABCD-EFGH"), "{message}");
            assert!(message.contains("微软登录代码"), "{message}");
        }
        other => panic!("设备码钓鱼异常应被隐藏，实际：{other:?}"),
    }

    match h.manager.render_panel(id, "probe", "vanilla").await {
        Err(PluginError::CallFailed {
            failure, message, ..
        }) => {
            assert_eq!(failure, CallFailure::Exception);
            assert!(
                message.contains(SCRIPT_SCREENED_RUN_COMMAND_NOTE),
                "命中运行命令应附上警告：{message}"
            );
            assert!(
                message.len() <= CALL_FAILED_MESSAGE_MAX_BYTES,
                "附警告后仍应受长度上限约束：{}",
                message.len()
            );
        }
        other => panic!("运行命令异常应附警告并截断，实际：{other:?}"),
    }
}

#[tokio::test]
async fn settle_before_pin_forces_reread_and_installed_matches_pinned_entry() {
    let dir = tempfile::tempdir().unwrap();
    let v1 = inline(dir.path(), "race", json!([]), &text_panel("return 'v1';"));
    let v2_root = dir.path().join("src").join("race_v2");
    std::fs::create_dir_all(&v2_root).unwrap();
    let v2_manifest = json!({
        "manifest_version": 1,
        "id": "org.example.race",
        "name": "race-v2",
        "description": "第二版",
        "version": "2.0.0",
        "api": 1,
        "main": "main.js",
        "license": "MIT",
        "contributes": {
            "commands": [],
            "instance_panels": [{"id": "probe", "title": "探针", "estimated_rows": 1}],
        },
        "permissions": [],
    });
    std::fs::write(v2_root.join(MANIFEST_FILE), v2_manifest.to_string()).unwrap();
    std::fs::write(v2_root.join("main.js"), text_panel("return 'v2';")).unwrap();

    let h = start(dir, &[v1]).await;
    let id = "org.example.race";
    let plugin_id = PluginId::parse(id).unwrap();
    let old_entry = h.system.entry(id).await.unwrap();

    // 1. begin 与 pin 之间发生 settle 时，pin 必须返回 false 要求重读，不能把旧登记项钉进去。
    let state = PluginState::new();
    let cancel = CancellationToken::new();
    let slot = state.slot.lock().await;
    let _guard = state.begin_session(slot, cancel.clone());
    state.settle(None);
    assert!(
        !state.pin(&old_entry),
        "读表到 pin 之间经历过 settle，不得接受旧登记项"
    );
    assert!(state.pin(&old_entry), "重读后没有新 settle，应正常 pin");
    state.settle(None);
    assert!(cancel.is_cancelled(), "已 pin 后再 settle 必须取消");

    // 2. 登记表切换到 v2 后，按旧 entry 加载必须仍拿到 v1 而非把 v2 代码混给旧权限。
    h.system
        .update_registry(Change::Plugin(id.into()), |registry| {
            let entry = registry.plugins.get_mut(id).unwrap();
            entry.version = "2.0.0".into();
            entry.folder = Some(v2_root.clone());
            Ok(())
        })
        .await
        .unwrap();
    let loaded = load_installed_for_entry(h.system.paths(), &plugin_id, &old_entry)
        .await
        .unwrap();
    assert_eq!(loaded.manifest.version.to_string(), "1.0.0");
    assert_eq!(loaded.manifest.name, "race");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runtime_off_during_ok_call_clears_slot_and_skips_shapes() {
    let dir = tempfile::tempdir().unwrap();
    let network = json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取公告"}]);
    let fetcher = inline(
        dir.path(),
        "fetcher",
        network,
        &text_panel(
            "const res = await petalfall.net.fetch({ url: 'https://api.example.net/a' }); return res.status;",
        ),
    );
    let h = start(dir, &[fetcher]).await;
    let id = "org.example.fetcher";

    // 模拟调用刚要返回 Ok 时远程开关置位：沙箱实例未 poisoned，但仍必须清槽、报取消且不落 shapes.json。
    let system = h.system.clone();
    *h.net.on_fetch.lock().unwrap() = Some(Box::new(move || {
        system.set_runtime_off(true);
    }));

    let result = render(&h, id).await;
    assert_eq!(failure(result), CallFailure::Cancelled);
    assert_eq!(
        h.manager.live_instances(),
        0,
        "远程停用后旧沙箱实例不得滞留槽中"
    );
    assert!(
        !h.system.paths().shapes().exists(),
        "被取消的调用不得写入 shapes.json"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detached_fetches_stop_on_disable_and_uninstall_never_recreates_storage() {
    let dir = tempfile::tempdir().unwrap();
    let network = json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "后台拉取"}]);
    let leaky = inline(
        dir.path(),
        "leaky",
        network,
        &text_panel(
            r#"
                for (let i = 0; i < 10; i += 1) {
                    petalfall.net.fetch({ url: 'https://api.example.net/slow/' + i }).catch(() => {});
                }
                return 'done';
                "#,
        ),
    );
    let h = start(dir, &[leaky]).await;
    let id = "org.example.leaky";
    let plugin_id = PluginId::parse(id).unwrap();
    *h.net.delay.lock().unwrap() = Duration::from_secs(30);

    // 顶层调用不 await 直接返回，10 条后台联网进入 FakeNet。
    assert_eq!(text(&render(&h, id).await.unwrap()), "done");
    for _ in 0..200 {
        if h.net.tokens.lock().unwrap().len() == 10 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.net.tokens.lock().unwrap().len(), 10);

    // 收回 network 权限并卸载插件，删除其数据目录；所有已放飞联网请求必须立即被取消。
    h.system
        .update_registry(Change::Plugin(id.into()), |registry| {
            registry.plugins.remove(id);
            Ok(())
        })
        .await
        .unwrap();
    let data_dir = h
        .system
        .paths()
        .storage(&plugin_id)
        .parent()
        .unwrap()
        .to_path_buf();
    let _ = std::fs::remove_dir_all(&data_dir);

    for _ in 0..200 {
        let all_cancelled = h
            .net
            .tokens
            .lock()
            .unwrap()
            .iter()
            .all(CancellationToken::is_cancelled);
        if all_cancelled {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        h.net
            .tokens
            .lock()
            .unwrap()
            .iter()
            .all(CancellationToken::is_cancelled),
        "卸载后全部未等待的后台联网请求都必须收到取消"
    );
    assert!(
        !h.net.trace.lock().unwrap().contains(&"leave"),
        "被取消的后台联网请求不应继续完成"
    );

    // 已卸载插件即便有滞后的 storage.set 到达宿主，也不得重建 plugins/data/<id>/storage.json。
    let caller = crate::host::CallerInfo {
        plugin: plugin_id.clone(),
        instance_id: None,
    };
    let late_write = crate::host::HostServices::call(
        h.manager.inner.api.as_ref(),
        &caller,
        crate::host::HostCall::StorageSet {
            scope: crate::host::StorageScope::Global,
            key: "ghost".into(),
            value: json!("revived"),
        },
    )
    .await;
    assert!(matches!(late_write, Err(HostError::Unavailable { .. })));
    assert!(
        !h.system.paths().storage(&plugin_id).exists(),
        "已卸载插件不得通过滞后的 storage.set 重建 storage.json"
    );
}

#[tokio::test]
async fn instance_storage_write_refuses_deleted_instance_without_recreating_dir() {
    let dir = tempfile::tempdir().unwrap();
    let writer = inline(
        dir.path(),
        "instwriter",
        json!([]),
        &text_panel(
            r#"
                try {
                    await petalfall.storage.forInstance(view.instanceId).set("k", 1);
                    return "stored";
                } catch (e) {
                    return e.code;
                }
                "#,
        ),
    );
    let h = start(dir, &[writer]).await;
    let survival_dir = h.stores.join("survival");
    std::fs::remove_dir_all(&survival_dir).unwrap();
    assert!(!survival_dir.exists());

    let view = render(&h, "org.example.instwriter").await.unwrap();
    assert_eq!(text(&view), "not_found");
    assert!(
        !survival_dir.exists(),
        "实例目录已删时插件写实例私有键值不得重建该目录"
    );
}

#[test]
fn runtime_settings_values_fall_back_on_stale_choice_or_out_of_range_number() {
    let manifest = parse_manifest(
        json!({
            "manifest_version": 1,
            "id": "org.example.settings",
            "name": "设置校验",
            "description": "校验运行时设置回退默认值。",
            "version": "1.0.0",
            "api": 1,
            "main": "main.js",
            "license": "MIT",
            "contributes": {
                "settings": [
                    {
                        "key": "theme",
                        "title": "主题",
                        "type": "choice",
                        "options": [
                            {"value": "a", "title": "甲"},
                            {"value": "c", "title": "丙"}
                        ],
                        "default": "a"
                    },
                    {
                        "key": "limit",
                        "title": "数量",
                        "type": "number",
                        "min": 1,
                        "max": 10,
                        "step": 1,
                        "default": 5
                    }
                ]
            }
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();

    let mut stored = Map::new();
    stored.insert("theme".into(), json!("b"));
    stored.insert("limit".into(), json!(99));
    let resolved = settings_values(&manifest.contributes.settings, &stored);
    assert_eq!(resolved.get("theme"), Some(&json!("a")));
    assert_eq!(resolved.get("limit"), Some(&json!(5.0)));

    stored.insert("theme".into(), json!("c"));
    stored.insert("limit".into(), json!(8));
    let resolved = settings_values(&manifest.contributes.settings, &stored);
    assert_eq!(resolved.get("theme"), Some(&json!("c")));
    assert_eq!(resolved.get("limit"), Some(&json!(8)));
}

#[tokio::test]
async fn truncation_boundary_device_code_and_invalid_view_reasons_are_screened() {
    let plugin_id = PluginId::parse("org.example.boundary").unwrap();
    let prefix = "插件脚本抛出异常：";
    let suffix_len = "…（已截断）".len();

    // 1. 截断边界拼出 ABCD-EFGH：截断前 ABCD-EFGHXXXX 不命中设备码，截断切掉 XXXX 后落成 ABCD-EFGH…，
    // 截断后复查必须命中 DeviceCode 并整体隐藏。
    let plain_keep = CALL_FAILED_MESSAGE_MAX_BYTES - prefix.len() - suffix_len;
    let pad = "a".repeat(plain_keep - " ABCD-EFGH".len());
    let crafted_plain = format!("{pad} ABCD-EFGHXXXX{}", "z".repeat(40));
    assert_eq!(petalfall_base::screen::screen(&crafted_plain), None);
    match call_failed(
        &plugin_id,
        CallError::Script {
            message: crafted_plain,
            stack: None,
        },
    ) {
        PluginError::CallFailed { message, .. } => {
            assert_eq!(message, SCRIPT_SCREENED_DEVICE_CODE);
            assert!(!message.contains("ABCD-EFGH"), "{message}");
        }
        other => panic!("应隐藏截断边界设备码，实际：{other:?}"),
    }

    // 2. 命中 RunCommand 后按更短预算截断时，若切口恰落成设备码同样必须隐藏。
    let run_keep = CALL_FAILED_MESSAGE_MAX_BYTES
        - prefix.len()
        - SCRIPT_SCREENED_RUN_COMMAND_NOTE.len()
        - suffix_len;
    let run_head = "powershell ";
    let run_pad = "a".repeat(run_keep - run_head.len() - " ABCD-EFGH".len());
    let crafted_run = format!("{run_head}{run_pad} ABCD-EFGHXXXX{}", "z".repeat(40));
    assert_eq!(
        petalfall_base::screen::screen(&crafted_run),
        Some(petalfall_base::screen::Screen::RunCommand)
    );
    match call_failed(
        &plugin_id,
        CallError::Script {
            message: crafted_run,
            stack: None,
        },
    ) {
        PluginError::CallFailed { message, .. } => {
            assert_eq!(message, SCRIPT_SCREENED_DEVICE_CODE);
            assert!(!message.contains("ABCD-EFGH"), "{message}");
        }
        other => panic!("RunCommand 分支截断后命中设备码也应隐藏，实际：{other:?}"),
    }

    // 3. InvalidView（含 ViewError::Malformed 超长原文、DuplicateKey 设备码与 finish_view 未授权钓鱼链接）均须截断并过滤。
    let dir = tempfile::tempdir().unwrap();
    let bad_views = inline(
        dir.path(),
        "badviews",
        json!([]),
        r#"
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: (view) => {
                  if (view.instanceId === "survival") {
                    return { type: "v" + "x".repeat(4000) };
                  }
                  return { type: "note", markdown: "详见 https://microsoft.com/link?code=ABCD-EFGH" };
                },
              });
            }
            "#,
    );
    let h = start(dir, &[bad_views]).await;
    match h
        .manager
        .render_panel("org.example.badviews", "probe", "survival")
        .await
    {
        Err(PluginError::InvalidView { reason, .. }) => {
            assert!(
                reason.len() <= CALL_FAILED_MESSAGE_MAX_BYTES,
                "InvalidView 原因超长：{} 字节",
                reason.len()
            );
            assert!(reason.contains("…（已截断）"), "{reason}");
        }
        other => panic!("超长 Malformed 界面错误应截断，实际：{other:?}"),
    }
    match h
        .manager
        .render_panel("org.example.badviews", "probe", "vanilla")
        .await
    {
        Err(PluginError::InvalidView { reason, .. }) => {
            assert_eq!(reason, INVALID_VIEW_SCREENED_DEVICE_CODE);
            assert!(!reason.contains("microsoft.com/link"), "{reason}");
            assert!(!reason.contains("ABCD-EFGH"), "{reason}");
        }
        other => panic!("finish_view 钓鱼链接原因应隐藏，实际：{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unrelated_settle_keeps_healthy_lifecycle_and_slot_exit_evicts_marked_instance() {
    let dir = tempfile::tempdir().unwrap();
    let network = json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "后台拉取"}]);
    let healthy = inline(
        dir.path(),
        "healthy",
        network,
        &text_panel(
            r#"
                petalfall.net.fetch({ url: 'https://api.example.net/bg' }).catch(() => {});
                return 'ok';
                "#,
        ),
    );
    let h = start(dir, &[healthy]).await;
    let id = "org.example.healthy";
    *h.net.delay.lock().unwrap() = Duration::from_secs(30);

    assert_eq!(text(&render(&h, id).await.unwrap()), "ok");
    assert_eq!(h.manager.live_instances(), 1);
    for _ in 0..200 {
        if !h.net.tokens.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.net.tokens.lock().unwrap().len(), 1);

    let state = h.manager.state(id);
    let entry = h.system.entry(id).await.unwrap();

    // 1. begin..pin 窗口内收到无关的 Change::All（该插件 entry 未变）时，不得取消健康实例的 lifecycle。
    {
        let slot = state.slot.lock().await;
        let _session = state.begin_session(slot, CancellationToken::new());
        state.settle(Some(&entry));
        assert!(
            !h.net.tokens.lock().unwrap()[0].is_cancelled(),
            "无关对账不得取消健康实例的生命周期令牌"
        );
        assert!(!state.pin(&entry));
        assert!(state.pin(&entry));
    }
    assert_eq!(h.manager.live_instances(), 1);
    assert_eq!(text(&render(&h, id).await.unwrap()), "ok");

    // 2. 若槽内句柄的 lifecycle 已被取消，Active::current 必须返回 false 触发重新激活而非复用报 Cancelled。
    {
        let slot = state.slot.lock().await;
        let active = slot.as_ref().expect("槽位有实例");
        active.handle.lifecycle_token().cancel();
        assert!(
            !active.current(&entry).await.unwrap(),
            "已取消生命周期的句柄不得被复用"
        );
    }
    assert_eq!(text(&render(&h, id).await.unwrap()), "ok");
    assert_eq!(h.manager.live_instances(), 1);

    // 3. 持槽退场/failed 窗口内发生 settle(None)（slot.try_lock 失败）：
    // 后台调用立即收到取消，且 SlotSession 释放时必清槽不滞留旧实例。
    for _ in 0..200 {
        if h.net.tokens.lock().unwrap().len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let latest_token = h.net.tokens.lock().unwrap().last().unwrap().clone();
    assert!(!latest_token.is_cancelled());
    {
        let slot = state.slot.lock().await;
        let _session = state.begin_session(slot, CancellationToken::new());
        assert!(state.pin(&entry));
        // 此时槽位被占，settle(None) 拿不到 slot，只能靠取消 slotted.lifecycle + 置 evict_on_exit。
        assert!(!state.settle(None));
        for _ in 0..100 {
            if latest_token.is_cancelled() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            latest_token.is_cancelled(),
            "持槽期间 settle(None) 也必须立即取消后台未等待调用"
        );
    }
    assert_eq!(
        h.manager.live_instances(),
        0,
        "SlotSession 退出后必须立即清槽，不得滞留旧实例"
    );
}
