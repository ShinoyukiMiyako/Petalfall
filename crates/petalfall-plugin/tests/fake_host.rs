//! 假宿主本身的行为：运行时与门槛测试都拿它当对照，它错了别的测试的结论也跟着错。

mod common;

use std::time::Duration;

use common::{FakeHost, LogLine, Notification};
use petalfall_plugin::host::{
    CallerInfo, HostCall, HostError, HostServices, LogLevel, NotifyLevel, StorageScope,
};
use petalfall_plugin::{PluginId, limits};
use serde_json::{Value, json};

fn caller(plugin: &str, instance: Option<&str>) -> CallerInfo {
    CallerInfo {
        plugin: PluginId::parse(plugin).expect("测试用插件 id 合规"),
        instance_id: instance.map(str::to_owned),
    }
}

fn wire(value: Value) -> HostCall {
    HostCall::from_wire(value.to_string().as_bytes()).expect("测试请求合法")
}

#[tokio::test]
async fn storage_round_trips_per_plugin_and_scope() {
    let host = FakeHost::new();
    let board = caller("org.example.board", Some("survival"));
    let other = caller("org.example.other", None);

    let set = |instance: Value, key: &str, value: Value| {
        wire(
            json!({"method": "storage.set", "args": {"instance": instance, "key": key, "value": value}}),
        )
    };
    assert_eq!(
        host.call(&board, set(Value::Null, "seen", json!(3))).await,
        Ok(Value::Null)
    );
    assert_eq!(
        host.call(&board, set(json!("survival"), "seen", json!("x")))
            .await,
        Ok(Value::Null)
    );

    let get_global =
        wire(json!({"method": "storage.get", "args": {"instance": null, "key": "seen"}}));
    assert_eq!(
        host.call(&board, get_global.clone()).await,
        Ok(json!({"found": true, "value": 3}))
    );
    assert_eq!(
        host.call(&other, get_global).await,
        Ok(json!({"found": false, "value": null}))
    );
    assert_eq!(
        host.storage_value(&board.plugin, Some("survival"), "seen"),
        Some(json!("x"))
    );

    let keys = HostCall::StorageKeys {
        scope: StorageScope::Instance("survival".into()),
    };
    assert_eq!(host.call(&board, keys).await, Ok(json!(["seen"])));

    let delete =
        wire(json!({"method": "storage.delete", "args": {"instance": null, "key": "seen"}}));
    assert_eq!(host.call(&board, delete).await, Ok(Value::Null));
    assert_eq!(host.storage_value(&board.plugin, None, "seen"), None);
    assert_eq!(host.call_count("storage.set"), 2);
    assert_eq!(host.call_count("storage.get"), 2);
}

#[tokio::test]
async fn storage_enforces_the_quota_and_counts_replacements_once() {
    let host = FakeHost::new();
    let board = caller("org.example.board", None);
    // 键 1 字节、值是带引号的字符串：一项正好占满实例配额。
    let fill = "a".repeat(limits::STORAGE_INSTANCE_BYTES as usize - 1 - 2);
    let set = |value: &str| HostCall::StorageSet {
        scope: StorageScope::Instance("survival".into()),
        key: "k".into(),
        value: json!(value),
    };
    assert_eq!(host.call(&board, set(&fill)).await, Ok(Value::Null));
    // 覆盖同一个键时旧值不重复计。
    assert_eq!(host.call(&board, set(&fill)).await, Ok(Value::Null));
    let over = format!("{fill}a");
    assert_eq!(
        host.call(&board, set(&over)).await,
        Err(HostError::QuotaExceeded)
    );
    assert_eq!(
        host.storage_value(&board.plugin, Some("survival"), "k"),
        Some(json!(fill))
    );

    // 全局存储另有一份更大的配额。
    let global = HostCall::StorageSet {
        scope: StorageScope::Global,
        key: "k".into(),
        value: json!(over),
    };
    assert_eq!(host.call(&board, global).await, Ok(Value::Null));
}

#[tokio::test]
async fn notify_and_open_url_are_recorded() {
    let host = FakeHost::new();
    let board = caller("org.example.board", None);
    let notify =
        wire(json!({"method": "notify", "args": {"level": "success", "text": "公告已更新"}}));
    assert_eq!(host.call(&board, notify).await, Ok(Value::Null));
    assert_eq!(
        host.notifications(),
        [Notification {
            plugin: board.plugin.clone(),
            level: NotifyLevel::Success,
            text: "公告已更新".into()
        }]
    );

    let open = wire(json!({"method": "open_url", "args": {"url": "https://example.org/notes"}}));
    assert_eq!(host.call(&board, open.clone()).await, Ok(Value::Bool(true)));
    host.set_open_url_result(false);
    assert_eq!(host.call(&board, open).await, Ok(Value::Bool(false)));
    assert_eq!(
        host.opened_urls(),
        ["https://example.org/notes", "https://example.org/notes"]
    );
}

#[tokio::test(start_paused = true)]
async fn fetch_answers_registered_urls_after_the_configured_delay() {
    let host = FakeHost::new();
    let board = caller("org.example.board", None);
    host.respond("https://api.example.org/notices", 200, r#"{"items":[]}"#);
    host.set_fetch_delay(Duration::from_millis(800));

    let fetch =
        wire(json!({"method": "net.fetch", "args": {"url": "https://api.example.org/notices"}}));
    let started = tokio::time::Instant::now();
    let response = host.call(&board, fetch).await;
    assert_eq!(started.elapsed(), Duration::from_millis(800));
    assert_eq!(
        response,
        Ok(
            json!({"status": 200, "url": "https://api.example.org/notices", "headers": {}, "body": r#"{"items":[]}"#})
        )
    );

    let unknown =
        wire(json!({"method": "net.fetch", "args": {"url": "https://unknown.example.org/"}}));
    assert_eq!(
        host.call(&board, unknown).await,
        Err(HostError::Network {
            kind: "connect".into()
        })
    );
    assert_eq!(
        host.fetched_urls(),
        [
            "https://api.example.org/notices",
            "https://unknown.example.org/"
        ]
    );
    assert_eq!(host.call_count("net.fetch"), 2);
}

#[tokio::test]
async fn instances_are_fixed_and_exclude_local_details() {
    let host = FakeHost::new();
    let board = caller("org.example.board", None);
    let list = host
        .call(&board, HostCall::InstancesList)
        .await
        .expect("列表总能给出");
    assert_eq!(
        list,
        json!([
            {"id": "survival", "name": "生存", "gameVersion": "1.21.1", "loader": "fabric", "loaderVersion": "0.16.10"},
            {"id": "vanilla", "name": "原版", "gameVersion": "1.20.1", "loader": "vanilla", "loaderVersion": null},
        ])
    );

    let detail = host
        .call(
            &board,
            HostCall::InstanceGet {
                id: "survival".into(),
            },
        )
        .await
        .expect("实例存在");
    assert_eq!(detail["mods"].as_array().map(Vec::len), Some(3));
    assert_eq!(
        detail["mods"][1]["source"],
        json!({"platform": "curseforge", "projectId": "238222"})
    );
    let missing = host
        .call(&board, HostCall::InstanceGet { id: "nope".into() })
        .await;
    assert_eq!(missing, Ok(Value::Null));
}

#[tokio::test]
async fn settings_never_belong_to_the_host() {
    let host = FakeHost::new();
    let board = caller("org.example.board", None);
    let result = host.call(&board, HostCall::SettingsAll).await;
    assert!(
        matches!(result, Err(HostError::Unavailable { .. })),
        "实际：{result:?}"
    );
    assert_eq!(host.call_count("settings.all"), 1);
}

#[test]
fn console_lines_are_recorded_in_order() {
    let host = FakeHost::new();
    let plugin = PluginId::parse("org.example.board").expect("合规");
    host.log(&plugin, LogLevel::Info, "已激活");
    host.log(&plugin, LogLevel::Error, "渲染失败");
    assert_eq!(
        host.logs(),
        [
            LogLine {
                plugin: plugin.clone(),
                level: LogLevel::Info,
                line: "已激活".into()
            },
            LogLine {
                plugin,
                level: LogLevel::Error,
                line: "渲染失败".into()
            },
        ]
    );
    assert_eq!(host.total_calls(), 0);
}
