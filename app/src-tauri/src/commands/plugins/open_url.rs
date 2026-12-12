//! 打开插件给的链接。前端已让用户在确认框里看过完整网址；这里再核对一遍才交给系统浏览器：页面上的东西
//! 都可能被插件内容影响，放行与否只认登记表里的授权。

use petalfall_core::plugin::model::permission_key;
use petalfall_core::plugin::permission::{check_url, PermissionKind};
use petalfall_core::plugin::registry::grants_from_records;
use petalfall_core::plugin::{PluginError, PluginSystem};
use serde_json::json;
use tauri::{AppHandle, State, Url};
use tauri_plugin_opener::OpenerExt;

use crate::commands::error::code;
use crate::commands::CommandError;

/// 只收 https、主机在插件已授予的 `open_url` 主机里的网址；其余报 `plugin_permission_denied`。
/// 纯声明的打开网址命令同样走这里：清单声明过的主机也要仍在授权里，用户收回后就打不开。
#[tauri::command]
pub async fn open_plugin_url(
    app: AppHandle,
    plugins: State<'_, PluginSystem>,
    plugin_id: String,
    url: String,
) -> Result<(), CommandError> {
    let url = allowed_url(&plugins, &plugin_id, &url).await?;
    tracing::info!(plugin = plugin_id, url = %url, "打开插件给的链接");
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|err| {
            tracing::warn!(plugin = plugin_id, url = %url, error = %err, "打开插件给的链接失败");
            CommandError::new(code::OPEN_FAILED, format!("打开链接失败：{err}"))
                .with_detail(json!({ "url": url.as_str() }))
        })
}

/// 插件系统在跑、插件启用着且没被宿主停用（停用的插件不该再有任何动作，包括被撤回的），网址才进入主机核对。
async fn allowed_url(
    plugins: &PluginSystem,
    plugin_id: &str,
    raw: &str,
) -> Result<Url, PluginError> {
    plugins.ensure_running().await?;
    let entry = plugins.entry(plugin_id).await?;
    if !entry.enabled || entry.disabled_reason.is_some() {
        return Err(PluginError::Disabled {
            id: plugin_id.to_owned(),
            reason: entry.disabled_reason,
        });
    }
    let url = Url::parse(raw)
        .map_err(|err| PluginError::InvalidArgument(format!("网址 {raw} 无法解析：{err}")))?;
    let granted = grants_from_records(&entry.granted).open_url;
    check_url(&url, &granted).map_err(|denied| {
        tracing::warn!(plugin = plugin_id, reason = %denied, "插件给的链接不在授权范围内");
        PluginError::PermissionDenied {
            id: plugin_id.to_owned(),
            permission: permission_key(PermissionKind::OpenUrl, url.host_str()),
        }
    })?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use petalfall_base::proxy::ProxySetting;
    use petalfall_core::plugin::{
        BoxFuture, InstanceDetail, InstanceInfo, LauncherError, LauncherServices, PluginEvent,
        PluginSystemConfig,
    };

    use super::*;

    struct NoLauncher;

    impl LauncherServices for NoLauncher {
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

    /// 两个插件：一个授予了文档站与 CDN 的 open_url（另有一项 network，不算 open_url 授权），一个被撤回。
    const REGISTRY: &str = r#"{
        "registry_version": 1,
        "system_enabled": true,
        "plugins": {
            "org.example.links": {
                "version": "1.0.0",
                "enabled": true,
                "source": "index",
                "granted": [
                    {"kind": "open_url", "hosts": ["docs.example.org", "*.cdn.example.org"]},
                    {"kind": "network", "hosts": ["api.example.org"]}
                ]
            },
            "org.example.revoked": {
                "version": "1.0.0",
                "enabled": true,
                "source": "index",
                "disabled_reason": "revoked_malicious",
                "granted": [{"kind": "open_url", "hosts": ["docs.example.org"]}]
            }
        }
    }"#;

    async fn open(data_dir: &Path) -> PluginSystem {
        std::fs::create_dir_all(data_dir.join("plugins")).unwrap();
        std::fs::write(data_dir.join("plugins/plugins.json"), REGISTRY).unwrap();
        PluginSystem::open(PluginSystemConfig {
            data_dir: data_dir.to_owned(),
            app_version: semver::Version::new(1, 0, 0),
            official_build: false,
            host: Arc::new(NoLauncher),
        })
        .await
        .unwrap()
    }

    fn refused(result: Result<Url, PluginError>) -> CommandError {
        CommandError::from(result.expect_err("应被拒绝"))
    }

    #[tokio::test]
    async fn only_https_urls_on_granted_open_url_hosts_pass() {
        let data = tempfile::tempdir().unwrap();
        let plugins = open(data.path()).await;
        let id = "org.example.links";

        for allowed in [
            "https://docs.example.org/guide?tab=2",
            "https://img.cdn.example.org/a.png",
        ] {
            let url = allowed_url(&plugins, id, allowed).await.unwrap();
            assert_eq!(url.as_str(), allowed);
        }

        for (denied, permission) in [
            ("https://evil.example.org/", "open_url:evil.example.org"),
            ("https://api.example.org/", "open_url:api.example.org"),
            ("https://cdn.example.org/", "open_url:cdn.example.org"),
            ("http://docs.example.org/", "open_url:docs.example.org"),
            (
                "https://user@docs.example.org/",
                "open_url:docs.example.org",
            ),
            ("https://93.184.215.14/", "open_url:93.184.215.14"),
        ] {
            let error = refused(allowed_url(&plugins, id, denied).await);
            assert_eq!(error.code, code::PLUGIN_PERMISSION_DENIED, "{denied}");
            assert_eq!(
                error.detail,
                Some(json!({ "id": id, "permission": permission })),
                "{denied}"
            );
        }
    }

    #[tokio::test]
    async fn revoked_plugins_and_unparsable_urls_are_refused_before_the_host_check() {
        let data = tempfile::tempdir().unwrap();
        let plugins = open(data.path()).await;

        let revoked = refused(
            allowed_url(&plugins, "org.example.revoked", "https://docs.example.org/").await,
        );
        assert_eq!(revoked.code, code::PLUGIN_DISABLED);

        let missing =
            refused(allowed_url(&plugins, "org.example.none", "https://docs.example.org/").await);
        assert_eq!(missing.code, code::PLUGIN_NOT_FOUND);

        let garbled = refused(allowed_url(&plugins, "org.example.links", "not a url").await);
        assert_eq!(garbled.code, code::INVALID_ARGUMENT);
    }
}
