//! 插件索引：「插件」分区浏览索引的命令，以及系统开着时定时刷新索引、补取维护者吊销列表的后台任务。
//!
//! 冷启动不联网：后台任务启动 60 秒后才第一次去取，之后每 12 小时一次；索引缓存不到 12 小时、吊销列表缓存不到
//! 24 小时的不真去取。远程开关与恶意条目表只记在内存里，启动时系统已开就先按本机缓存恢复（只读盘）；
//! 若启动时关着、在 60 秒等待期内被打开，除 `set_plugin_system` 同步恢复外，后台任务也在等待期内订阅变更立即补齐。
//! 系统关着时不取任何东西，等登记表变了（多半是用户开了系统）再看。

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use petalfall_core::plugin::index::{IndexClient, IndexSources};
use petalfall_core::plugin::revocations::{revocations_to_apply, runtime_switched_off};
use petalfall_core::plugin::{PluginError, PluginSystem};
use petalfall_core::plugin_revocation::{RevocationList, RevocationSource};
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
        let app_version = app.package_info().version.clone();
        let ready = wait_first_check_with_cache(&plugins, FIRST_CHECK_DELAY, &app_version, || {
            let app = app.clone();
            async move { app.state::<Facade>().snapshot().await.revocation_source() }
        })
        .await;
        if !ready {
            return;
        }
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

/// 在首次联网前的冷启动等待期内，尽早订阅登记表变更：启动时系统已开就立即按本机缓存恢复，启动时关着、
/// 随后在等待期内打开也能不等满 60 秒即恢复远程开关与恶意撤回，同时不提前触发联网刷新。
async fn wait_first_check_with_cache<F, Fut>(
    plugins: &PluginSystem,
    delay: Duration,
    app_version: &semver::Version,
    mut load_source: F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = RevocationSource>,
{
    let mut changes = plugins.subscribe();
    let mut cache_applied = apply_cached_if_running(plugins, app_version, &mut load_source).await;
    let first_check = tokio::time::sleep(delay);
    tokio::pin!(first_check);
    loop {
        tokio::select! {
            () = &mut first_check => return true,
            recv = changes.recv() => match recv {
                Ok(_) | Err(RecvError::Lagged(_)) => {
                    if !cache_applied {
                        cache_applied =
                            apply_cached_if_running(plugins, app_version, &mut load_source).await;
                    }
                }
                Err(RecvError::Closed) => return false,
            }
        }
    }
}

/// 系统开着时按本机缓存的吊销列表恢复远程开关并补上恶意撤回；系统关着时不碰缓存，返回 false 等开启后再试。
async fn apply_cached_if_running<F, Fut>(
    plugins: &PluginSystem,
    app_version: &semver::Version,
    load_source: &mut F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = RevocationSource>,
{
    match plugins.ensure_running().await {
        Ok(()) => {}
        // 远程开关已由本机缓存恢复（例如 set_plugin_system 同步恢复），无需重复读盘。
        Err(PluginError::RuntimeSwitchedOff) => return true,
        Err(_) => return false,
    }
    let source = load_source().await;
    apply_cached_from_source(plugins, app_version, &source).await
}

/// 按给定的本机吊销缓存源恢复远程开关并补上恶意撤回（只读盘不联网）；缓存里标为缺陷的已在它到来时处置过，这里不再处置。
pub(super) async fn apply_cached_from_source(
    plugins: &PluginSystem,
    app_version: &semver::Version,
    source: &RevocationSource,
) -> bool {
    match source.cached().await {
        Ok(Some(list)) => apply_list(plugins, app_version, &list, false).await,
        Ok(None) => true,
        Err(err) => {
            tracing::warn!(
                error = %petalfall_base::error_with_causes(&err),
                "读不了本机缓存的吊销列表，等第一次拉取"
            );
            false
        }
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
        Ok(Some(refresh)) => {
            apply_list(
                plugins,
                &app.package_info().version,
                &refresh.list,
                refresh.newer,
            )
            .await;
        }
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

async fn apply_list(
    plugins: &PluginSystem,
    app_version: &semver::Version,
    list: &RevocationList,
    newer: bool,
) -> bool {
    let revocations = revocations_to_apply(&list.plugin_revocations, newer);
    let runtime_off = runtime_switched_off(&list.plugin_switches, app_version);
    match plugins
        .apply_plugin_revocations(&revocations, runtime_off)
        .await
    {
        Ok(()) => true,
        Err(err) => {
            tracing::error!(
                serial = list.serial,
                error = %petalfall_base::error_with_causes(&err),
                "吊销列表没能落到插件登记表"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use petalfall_base::proxy::ProxySetting;
    use petalfall_core::plugin::host::{InstanceDetail, InstanceInfo};
    use petalfall_core::plugin::launcher::{BoxFuture, LauncherError, LauncherServices};
    use petalfall_core::plugin::manifest::{PluginId, MANIFEST_FILE};
    use petalfall_core::plugin::model::{IndexEntryView, IndexLatest, IndexView, PluginEvent};
    use petalfall_core::plugin::paths::PluginPaths;
    use petalfall_core::plugin::registry::{disabled, source, Registry, RegistryEntry};
    use petalfall_core::plugin::system::PluginSystemConfig;
    use serde_json::{json, Map};

    use super::*;

    // 与 petalfall-core revocation.rs 测试同一对钥及合法预哈希签名：包含针对 1.1.0-dev.1..=1.1.0-dev.5 的
    // plugin_switch 与针对 org.example.notice-board 1.4.0 的恶意 plugin_version。
    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const REV_A3: &str = r#"{"format":"petalfall-revocations","serial":3,"issued_at":"2026-12-20T08:00:00Z","entries":[{"kind":"plugin_version","action":"malicious","id":"org.example.notice-board","versions":["1.4.0"]},{"kind":"plugin_package","action":"defect","sha256":"EFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEF"},{"kind":"plugin_switch","action":"off","launcher_versions":{"from":"1.1.0-dev.1","to":"1.1.0-dev.5"}},{"kind":"project","action":"block","platform":"modrinth","project_id":"AANobbMI"}]}"#;
    const REV_A3_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQBAgMEBQYHCKSBBvoW7kQ4+dZWqecVzqePaLS78ghiJCrw78FH7PF/IEd93qZTCOMx1WlX5WHcOeAjxw0cA/+4tjlLmFzUVwQ=\ntrusted comment: timestamp:1766217600\tserial:3\nntmGIBKV2+LlDWloCz2bcCzTgzblL9Xlel6OVJ8x5lWrcMInpDeGs1LqWJmzko7KP+9c1prsnOwEkn8NYB8xAA==\n";

    struct FakeLauncher;

    impl LauncherServices for FakeLauncher {
        fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn instance_detail<'a>(
            &'a self,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
            Box::pin(async { Ok(None) })
        }
        fn instance_store_dir<'a>(
            &'a self,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
            Box::pin(async { Ok(None) })
        }
        fn emit(&self, _event: PluginEvent) {}
        fn proxy_setting(&self) -> ProxySetting {
            ProxySetting::Direct
        }
    }

    fn write_cached_revocations(dir: &Path) -> RevocationSource {
        let rev_dir = dir.join("revocations");
        std::fs::create_dir_all(&rev_dir).unwrap();
        std::fs::write(rev_dir.join("list.json"), REV_A3).unwrap();
        std::fs::write(rev_dir.join("list.json.minisig"), REV_A3_SIG).unwrap();
        RevocationSource {
            urls: Vec::new(),
            public_keys: vec![KEY_A.to_owned()],
            dir: rev_dir,
        }
    }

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

    #[tokio::test(start_paused = true)]
    async fn enabling_system_during_first_check_delay_restores_cached_revocations_immediately() {
        let data = tempfile::tempdir().unwrap();
        let app_version = semver::Version::parse("1.1.0-dev.3").unwrap();
        let id = PluginId::parse("org.example.notice-board").unwrap();
        let pkg_dir = PluginPaths::new(data.path())
            .package_dir(&id, &semver::Version::parse("1.4.0").unwrap());
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join(MANIFEST_FILE),
            json!({
                "manifest_version": 1,
                "id": id.as_str(),
                "name": "服务器公告板",
                "description": "测试用。",
                "version": "1.4.0",
                "api": 1,
                "license": "MIT",
            })
            .to_string(),
        )
        .unwrap();

        let mut registry = Registry::empty();
        registry.system_enabled = false;
        registry.plugins.insert(
            id.as_str().into(),
            RegistryEntry {
                version: "1.4.0".into(),
                enabled: true,
                source: source::INDEX.into(),
                publisher_key: None,
                granted: Vec::new(),
                disabled_reason: None,
                previous_version: None,
                folder: None,
                package_sha256: None,
                crashes: Vec::new(),
                settings: Map::new(),
                pending_update: None,
                installed_at: None,
                extra: Map::new(),
            },
        );
        registry.save(data.path()).await.unwrap();
        let source = write_cached_revocations(data.path());

        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data.path().to_owned(),
            app_version: app_version.clone(),
            official_build: true,
            host: Arc::new(FakeLauncher),
        })
        .await
        .unwrap();

        let loads = Arc::new(AtomicUsize::new(0));
        let task_system = system.clone();
        let task_version = app_version.clone();
        let task_loads = Arc::clone(&loads);
        let handle = tokio::spawn(async move {
            wait_first_check_with_cache(&task_system, FIRST_CHECK_DELAY, &task_version, move || {
                let source = source.clone();
                let loads = Arc::clone(&task_loads);
                async move {
                    loads.fetch_add(1, Ordering::SeqCst);
                    source
                }
            })
            .await
        });

        // 启动后系统仍关着：不碰缓存，也不提前结束冷启动等待。
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(loads.load(Ordering::SeqCst), 0);
        assert!(!system.runtime_off());
        assert!(!handle.is_finished());

        // 60 秒等待期内开启插件系统：立即恢复缓存里的远程开关与恶意撤回，不等满 60 秒。
        let mut applied = system.subscribe();
        system.set_system(Some(true), None).await.unwrap();
        // 第一条变更来自 set_system，第二条来自后台任务把本机吊销缓存落到登记表。
        assert!(applied.recv().await.is_ok());
        assert!(applied.recv().await.is_ok());
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(system.runtime_off());
        assert!(matches!(
            system.ensure_running().await,
            Err(PluginError::RuntimeSwitchedOff)
        ));
        assert_eq!(
            system
                .entry(id.as_str())
                .await
                .unwrap()
                .disabled_reason
                .as_deref(),
            Some(disabled::REVOKED_MALICIOUS)
        );
        // 首次联网仍遵守 60 秒冷启动延迟，不提前结束等待。
        assert!(!handle.is_finished());

        tokio::time::advance(FIRST_CHECK_DELAY).await;
        assert!(handle.await.unwrap());
    }
}
