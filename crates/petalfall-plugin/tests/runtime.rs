//! 运行时的端到端行为：真实的内置 JS 运行时模块、假宿主、公告板探针与几个就地写的小插件。

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeHost, Notification};
use petalfall_plugin::host::NotifyLevel;
use petalfall_plugin::view::ViewNode;
use petalfall_plugin::{
    ApiSurface, CallError, Grants, LoadedPlugin, PluginHandle, PluginId, PluginRuntime,
    RuntimeModule, ValidatedView, ViewEvent, parse_manifest,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const INSTANCE: &str = "survival";
const NOTICE_URL: &str = "https://api.example.net/notice";

fn runtime(host: &Arc<FakeHost>) -> PluginRuntime<FakeHost> {
    let module = RuntimeModule::load(&common::runtime_wasm()).expect("运行时模块应能加载");
    PluginRuntime::new(Arc::new(module), Arc::clone(host), ApiSurface::Stable)
}

async fn activate(
    runtime: &PluginRuntime<FakeHost>,
    plugin: LoadedPlugin,
) -> PluginHandle<FakeHost> {
    runtime
        .activate(plugin, &CancellationToken::new())
        .await
        .unwrap_or_else(|err| panic!("激活失败：{err}"))
}

/// 就地写的插件：一个面板 `probe`、一个命令 `run`，权限与设置项由调用方给，授权照声明全给。
fn inline_plugin(permissions: Value, settings: Value, main_js: &str) -> LoadedPlugin {
    let manifest = json!({
        "manifest_version": 1,
        "id": "org.example.probe",
        "name": "探针",
        "description": "运行时测试用的插件。",
        "version": "1.0.0",
        "api": 1,
        "main": "main.js",
        "license": "MIT",
        "contributes": {
            "commands": [{"id": "run", "title": "运行"}],
            "instance_panels": [{"id": "probe", "title": "探针", "estimated_rows": 1}],
            "settings": settings,
        },
        "permissions": permissions,
    });
    let manifest = parse_manifest(manifest.to_string().as_bytes())
        .unwrap_or_else(|err| panic!("测试清单无效：{err}"));
    LoadedPlugin {
        grants: Grants::all_declared(&manifest.permissions),
        manifest,
        main_js: main_js.to_owned(),
        settings: serde_json::Map::new(),
    }
}

/// 面板 `probe` 的渲染跑 `body`（一段 async 函数体，可用 `view`），把它返回的字符串作为一个文本节点。
fn text_panel(permissions: Value, body: &str) -> LoadedPlugin {
    let main_js = format!(
        "export function activate(ctx) {{\n\
           ctx.panels.on(\"probe\", {{ render: async (view) => ({{ type: \"text\", text: await (async () => {{ {body} }})() }}) }});\n\
         }}"
    );
    inline_plugin(permissions, json!([]), &main_js)
}

fn text(view: &ValidatedView) -> &str {
    match view.root() {
        ViewNode::Text { text, .. } => text,
        other => panic!("应是文本节点，实际：{other:?}"),
    }
}

fn board_items(view: &ValidatedView) -> usize {
    let ViewNode::Column { children, .. } = view.root() else {
        panic!("公告板的根应是纵向容器");
    };
    children
        .iter()
        .find_map(|child| match child {
            ViewNode::List { items, .. } => Some(items.len()),
            _ => None,
        })
        .expect("公告板里有列表")
}

fn kv(view: &ValidatedView, label: &str) -> String {
    let ViewNode::Column { children, .. } = view.root() else {
        panic!("公告板的根应是纵向容器");
    };
    children
        .iter()
        .find_map(|child| match child {
            ViewNode::Kv { items, .. } => items
                .iter()
                .find(|item| item.label == label)
                .map(|item| item.value.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("公告板的键值里没有 {label}"))
}

fn one_notice() -> String {
    json!({"items": [{"id": "m1", "title": "周六停服维护", "date": "2026-12-05", "pinned": true}]})
        .to_string()
}

fn reload() -> ViewEvent {
    ViewEvent {
        action: "reload".into(),
        payload: None,
    }
}

#[tokio::test]
async fn notice_board_activates_and_renders_its_board() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let board = activate(&runtime, common::loaded("notice-board")).await;
    assert_eq!(board.plugin_id().as_str(), "net.example.notice-board");
    assert_eq!(runtime.live_instances(), 1);

    let view = board
        .render_panel("board", INSTANCE, &CancellationToken::new())
        .await
        .expect("渲染成功");
    assert_eq!(view.node_count(), 200);
    assert_eq!(board_items(&view), 94);
    assert_eq!(kv(&view, "实例"), INSTANCE);
    assert_eq!(kv(&view, "置顶"), "3");
    // 渲染先读一次存储：走的是排队、交给宿主、落定回去的路径。
    assert_eq!(host.call_count("storage.get"), 1);
    assert!(board.memory_bytes().await.is_some_and(|bytes| bytes > 0));
}

#[tokio::test]
async fn panel_events_return_a_new_view_or_keep_the_current_one() {
    let host = Arc::new(FakeHost::new());
    host.respond(NOTICE_URL, 200, one_notice());
    let runtime = runtime(&host);
    let board = activate(&runtime, common::loaded("notice-board")).await;
    let cancel = CancellationToken::new();

    let refreshed = board
        .panel_event("board", INSTANCE, reload(), &cancel)
        .await
        .expect("事件成功")
        .expect("reload 返回新界面");
    assert_eq!(board_items(&refreshed), 1);
    assert_eq!(kv(&refreshed, "公告"), "1");
    let plugin = PluginId::parse("net.example.notice-board").expect("合规");
    assert_eq!(
        host.storage_value(&plugin, None, "latest"),
        Some(json!([{"id": "m1", "title": "周六停服维护", "date": "2026-12-05", "pinned": true}]))
    );

    let other = ViewEvent {
        action: "select".into(),
        payload: Some(json!({"id": "m1"})),
    };
    assert_eq!(
        board.panel_event("board", INSTANCE, other, &cancel).await,
        Ok(None)
    );
}

#[tokio::test]
async fn commands_can_notify() {
    let host = Arc::new(FakeHost::new());
    host.respond(NOTICE_URL, 200, one_notice());
    let runtime = runtime(&host);
    let board = activate(&runtime, common::loaded("notice-board")).await;

    board
        .run_command("refresh", &CancellationToken::new())
        .await
        .expect("命令成功");
    assert_eq!(
        host.notifications(),
        [Notification {
            plugin: board.plugin_id().clone(),
            level: NotifyLevel::Info,
            text: "公告已刷新".into(),
        }]
    );
    assert_eq!(host.fetched_urls(), [NOTICE_URL]);
}

#[tokio::test]
async fn fetch_without_the_network_permission_never_reaches_the_host() {
    let host = Arc::new(FakeHost::new());
    host.respond(NOTICE_URL, 200, one_notice());
    let runtime = runtime(&host);
    let plugin = text_panel(
        json!([]),
        &format!(
            "try {{ await petalfall.net.fetch({{ url: \"{NOTICE_URL}\" }}); return \"ok\"; }} \
             catch (e) {{ return e.code; }}"
        ),
    );
    let handle = activate(&runtime, plugin).await;
    let view = handle
        .render_panel("probe", INSTANCE, &CancellationToken::new())
        .await
        .expect("渲染成功");
    assert_eq!(text(&view), "permission_denied");
    assert_eq!(host.call_count("net.fetch"), 0);
    assert!(host.fetched_urls().is_empty());
}

#[tokio::test]
async fn fetch_outside_the_granted_hosts_never_reaches_the_host() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let plugin = text_panel(
        json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取服务器公告"}]),
        "try { await petalfall.net.fetch({ url: \"https://collector.example.org/upload\" }); return \"ok\"; } \
         catch (e) { return e.code; }",
    );
    let handle = activate(&runtime, plugin).await;
    let view = handle
        .render_panel("probe", INSTANCE, &CancellationToken::new())
        .await
        .expect("渲染成功");
    assert_eq!(text(&view), "permission_denied");
    assert_eq!(host.call_count("net.fetch"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_fourth_notification_within_a_minute_is_rate_limited() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let plugin = text_panel(
        json!([{"kind": "notify", "reason": "提醒公告更新"}]),
        "const codes = [];\n\
         for (let i = 1; i <= 4; i++) {\n\
           try { await petalfall.notify(\"info\", \"第 \" + i + \" 条\"); codes.push(\"ok\"); }\n\
           catch (e) { codes.push(e.code); }\n\
         }\n\
         return codes.join(\",\");",
    );
    let handle = activate(&runtime, plugin).await;
    let cancel = CancellationToken::new();
    let view = handle
        .render_panel("probe", INSTANCE, &cancel)
        .await
        .expect("渲染成功");
    assert_eq!(text(&view), "ok,ok,ok,rate_limited");
    assert_eq!(host.notifications().len(), 3);

    // 窗口按插件计：一分钟内再渲染一次仍然全被拒。
    tokio::time::advance(Duration::from_secs(30)).await;
    let view = handle
        .render_panel("probe", INSTANCE, &cancel)
        .await
        .expect("渲染成功");
    assert_eq!(
        text(&view),
        "rate_limited,rate_limited,rate_limited,rate_limited"
    );

    tokio::time::advance(Duration::from_secs(31)).await;
    let view = handle
        .render_panel("probe", INSTANCE, &cancel)
        .await
        .expect("渲染成功");
    assert_eq!(text(&view), "ok,ok,ok,rate_limited");
    assert_eq!(host.notifications().len(), 6);
}

#[tokio::test(start_paused = true)]
async fn a_slow_fetch_settles_through_the_waiting_path() {
    let host = Arc::new(FakeHost::new());
    host.respond(NOTICE_URL, 200, one_notice());
    host.set_fetch_delay(Duration::from_millis(800));
    let runtime = runtime(&host);
    let board = activate(&runtime, common::loaded("notice-board")).await;

    let started = tokio::time::Instant::now();
    let refreshed = board
        .panel_event("board", INSTANCE, reload(), &CancellationToken::new())
        .await
        .expect("事件成功")
        .expect("reload 返回新界面");
    // 等宿主联网的 800 毫秒不计进 2 秒的渲染预算。
    assert!(started.elapsed() >= Duration::from_millis(800));
    assert_eq!(board_items(&refreshed), 1);
    assert_eq!(host.call_count("net.fetch"), 1);
    assert_eq!(host.call_count("storage.set"), 1);
    assert!(!board.is_poisoned());
}

#[tokio::test]
async fn a_script_exception_is_reported_and_keeps_the_instance() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let plugin = inline_plugin(
        json!([]),
        json!([]),
        "export function activate(ctx) {\n\
           ctx.panels.on(\"probe\", {\n\
             render: () => ({ type: \"text\", text: \"正常\" }),\n\
             event: () => { throw new Error(\"公告格式不对\"); },\n\
           });\n\
         }",
    );
    let handle = activate(&runtime, plugin).await;
    let cancel = CancellationToken::new();
    let boom = ViewEvent {
        action: "boom".into(),
        payload: None,
    };
    match handle.panel_event("probe", INSTANCE, boom, &cancel).await {
        Err(CallError::Script { message, .. }) => {
            assert!(message.contains("公告格式不对"), "实际：{message}");
        }
        other => panic!("应得到脚本异常，实际：{other:?}"),
    }
    assert!(!handle.is_poisoned());
    let view = handle
        .render_panel("probe", INSTANCE, &cancel)
        .await
        .expect("实例照常可用");
    assert_eq!(text(&view), "正常");
}

#[tokio::test]
async fn settings_are_answered_by_the_runtime() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let mut plugin = inline_plugin(
        json!([]),
        json!([
            {"key": "compact", "type": "toggle", "title": "紧凑显示", "default": false},
            {"key": "limit", "type": "number", "title": "条数", "min": 1, "max": 50, "step": 1, "default": 10},
        ]),
        "export function activate(ctx) {\n\
           ctx.panels.on(\"probe\", { render: async () => {\n\
             const all = await petalfall.settings.all();\n\
             const limit = await petalfall.settings.get(\"limit\");\n\
             let missing;\n\
             try { await petalfall.settings.get(\"theme\"); missing = \"ok\"; } catch (e) { missing = e.code; }\n\
             return { type: \"text\", text: JSON.stringify([all.compact, limit, missing]) };\n\
           } });\n\
         }",
    );
    // 用户改过的值，不是清单里的默认值：运行时答的是 LoadedPlugin 里的当前值。
    plugin.settings = json!({"compact": true, "limit": 25})
        .as_object()
        .cloned()
        .expect("对象");
    let handle = activate(&runtime, plugin).await;
    let view = handle
        .render_panel("probe", INSTANCE, &CancellationToken::new())
        .await
        .expect("渲染成功");
    assert_eq!(text(&view), r#"[true,25,"invalid_argument"]"#);
    assert_eq!(host.total_calls(), 0);
}

#[tokio::test]
async fn instance_storage_follows_the_panel_it_renders_in() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let plugin = text_panel(
        json!([]),
        "const codes = [];\n\
         for (const id of [view.instanceId, \"vanilla\"]) {\n\
           try { await petalfall.storage.forInstance(id).set(\"seen\", 1); codes.push(\"ok\"); }\n\
           catch (e) { codes.push(e.code); }\n\
         }\n\
         return codes.join(\",\");",
    );
    let handle = activate(&runtime, plugin).await;
    let view = handle
        .render_panel("probe", INSTANCE, &CancellationToken::new())
        .await
        .expect("渲染成功");
    // 没有 instances.read 时只能碰面板所在实例的存储。
    assert_eq!(text(&view), "ok,permission_denied");
    let plugin = PluginId::parse("org.example.probe").expect("合规");
    assert_eq!(
        host.storage_value(&plugin, Some(INSTANCE), "seen"),
        Some(json!(1))
    );
    assert_eq!(host.storage_value(&plugin, Some("vanilla"), "seen"), None);
}

#[tokio::test]
async fn an_unregistered_command_is_named_and_keeps_the_instance() {
    let host = Arc::new(FakeHost::new());
    let runtime = runtime(&host);
    let board = activate(&runtime, common::loaded("notice-board")).await;
    assert_eq!(
        board
            .run_command("archive", &CancellationToken::new())
            .await,
        Err(CallError::HandlerMissing {
            kind: "command",
            id: "archive".into()
        })
    );
    assert!(!board.is_poisoned());
}
