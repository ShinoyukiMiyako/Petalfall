//! 插件索引：「插件」分区浏览索引的命令，以及系统开着时定时刷新索引、补取维护者吊销列表的后台任务。
//!
//! 冷启动不联网：后台任务启动 60 秒后才第一次去取，之后每 12 小时一次；索引缓存不到 12 小时、吊销列表缓存不到
//! 24 小时的不真去取。远程开关只记在内存里，所以任务一开始先按本机缓存的吊销列表恢复它（只读盘）。
//! 系统关着时不取任何东西，等登记表变了（多半是用户开了系统）再看。

use std::sync::Arc;
use std::time::Duration;

use petalfall_core::plugin::index::{IndexClient, IndexSources};
use petalfall_core::plugin::revocations::{revocations_to_apply, runtime_switched_off};
use petalfall_core::plugin::{PluginError, PluginSystem};
use petalfall_core::revocation::RevocationList;
use tauri::{AppHandle, Manager, State};
use tokio::sync::broadcast::error::RecvError;

use super::PluginIndexDto;
use crate::commands::CommandError;
use crate::facade::Facade;

/// 启动后等这么久才第一次联网。
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
/// 定时检查的间隔，也是索引缓存的有效期：缓存没过期就不真去取。
const CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
/// 吊销列表缓存的有效期。
const REVOCATION_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// `refresh` 为真时强制去取；为假时缓存不超过 10 分钟就直接用。取不到时用缓存并标 `stale`，从没取到过报
/// `plugin_index_unavailable`。
#[tauri::command]
pub async fn plugin_index(
    plugins: State<'_, PluginSystem>,
    refresh: bool,
) -> Result<PluginIndexDto, CommandError> {
    Ok(plugins.index_view(refresh).await?.into())
}

/// setup 里调用：装上索引客户端，可用的构建再起后台检查。客户端构造时不读盘、不联网。
pub fn install(app: &AppHandle) {
    let plugins = app.state::<PluginSystem>().inner().clone();
    plugins.install_index(Arc::new(IndexClient::new(
        IndexSources::official(),
        plugins.paths().clone(),
        &app.package_info().version,
        Arc::clone(plugins.host()),
    )));
    if plugins.gate().available {
        check_in_background(app.clone(), plugins);
    }
}

fn check_in_background(app: AppHandle, plugins: PluginSystem) {
    tauri::async_runtime::spawn(async move {
        apply_cached_revocations(&app, &plugins).await;
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        loop {
            // 先订阅再检查：检查期间用户开了系统，这次变更也收得到。
            let mut changes = plugins.subscribe();
            if check_once(&app, &plugins).await {
                tokio::time::sleep(CHECK_EVERY).await;
                continue;
            }
            match changes.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
}

/// 系统开着时按本机缓存的吊销列表恢复远程开关并补上恶意撤回；缓存里标为缺陷的已在它到来时处置过，这里不再处置。
async fn apply_cached_revocations(app: &AppHandle, plugins: &PluginSystem) {
    if plugins.ensure_running().await.is_err() {
        return;
    }
    match app
        .state::<Facade>()
        .snapshot()
        .await
        .cached_revocations()
        .await
    {
        Ok(Some(list)) => apply_list(app, plugins, &list, false).await,
        Ok(None) => {}
        Err(err) => tracing::warn!(
            error = %petalfall_base::error_with_causes(&err),
            "读不了本机缓存的吊销列表，等第一次拉取"
        ),
    }
}

/// 一次定时检查。系统没开（或已关掉）时什么都不做，交回 false。
async fn check_once(app: &AppHandle, plugins: &PluginSystem) -> bool {
    let index_due = match plugins.ensure_running().await {
        Ok(()) => true,
        // 远程开关关着时照样补取吊销列表：只有更新的列表能把它重新打开。
        Err(PluginError::RuntimeSwitchedOff) => false,
        Err(_) => return false,
    };
    let petalfall = app.state::<Facade>().snapshot().await;
    match petalfall.refresh_revocations(REVOCATION_MAX_AGE).await {
        Ok(Some(refresh)) => apply_list(app, plugins, &refresh.list, refresh.newer).await,
        Ok(None) => {}
        // 只有读写缓存失败才到这里；网络与验签的失败在里面记过日志、按沿用缓存处理。
        Err(err) => tracing::error!(
            error = %petalfall_base::error_with_causes(&err),
            "吊销列表的缓存读写失败，这次不处置"
        ),
    }
    if index_due && !plugins.runtime_off() {
        match plugins.index().refresh(CHECK_EVERY).await {
            Ok(snapshot) if !snapshot.stale => plugins.notify_index_refreshed(),
            // 取不到、沿用缓存：客户端里已记过各处的原因。
            Ok(_) => {}
            Err(err) => tracing::warn!(
                error = %petalfall_base::error_with_causes(&err),
                "后台刷新插件索引失败，下次检查再试"
            ),
        }
    }
    true
}

async fn apply_list(app: &AppHandle, plugins: &PluginSystem, list: &RevocationList, newer: bool) {
    let revocations = revocations_to_apply(&list.plugin_revocations, newer);
    let runtime_off = runtime_switched_off(&list.plugin_switches, &app.package_info().version);
    if let Err(err) = plugins
        .apply_plugin_revocations(&revocations, runtime_off)
        .await
    {
        tracing::error!(
            serial = list.serial,
            error = %petalfall_base::error_with_causes(&err),
            "吊销列表没能落到插件登记表"
        );
    }
}

#[cfg(test)]
mod tests {
    use petalfall_core::plugin::model::{IndexEntryView, IndexLatest, IndexView};
    use serde_json::json;

    use super::*;

    #[test]
    fn index_serializes_with_the_front_end_field_names() {
        let dto = PluginIndexDto::from(IndexView {
            updated_at: Some(1_733_000_000_000),
            stale: true,
            entries: vec![IndexEntryView {
                id: "org.example.notice-board".into(),
                name: "Notice board".into(),
                description: "Shows server notices.".into(),
                license: "MIT".into(),
                repository: None,
                publisher_fingerprint: "5647 5aa7 5463 474c 0285 df5d bf2b cab7".into(),
                latest: Some(IndexLatest {
                    version: "1.4.0".into(),
                    api: 1,
                    published_at: 1_732_000_000_000,
                    size: 12,
                }),
                needs_newer_launcher: true,
                installed_version: Some("1.3.0".into()),
            }],
        });
        assert_eq!(
            serde_json::to_value(dto).unwrap(),
            json!({
                "updated_at": 1_733_000_000_000u64, "stale": true,
                "entries": [{
                    "id": "org.example.notice-board", "name": "Notice board",
                    "description": "Shows server notices.", "license": "MIT", "repository": null,
                    "publisher_fingerprint": "5647 5aa7 5463 474c 0285 df5d bf2b cab7",
                    "latest": {"version": "1.4.0", "api": 1, "published_at": 1_732_000_000_000u64, "size": 12},
                    "needs_newer_launcher": true, "installed_version": "1.3.0",
                }],
            })
        );
    }
}
