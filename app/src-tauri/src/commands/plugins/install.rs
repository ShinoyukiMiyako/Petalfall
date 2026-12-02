//! 插件的安装、更新、回退与卸载，以及详情页里的启用开关、权限、设置项与图标。
//!
//! 安装分两步：`preview_plugin_install` 取包、校验、暂存并给出预览，用户看过权限后凭 token 调 `install_plugin`。
//! 都不登记任务：包不超过 8 MiB，几秒内做完，界面用按钮自身的进行中状态。改了登记表的命令返回那个插件的新概况。

use std::path::PathBuf;

use petalfall_core::plugin::install::InstallSource;
use petalfall_core::plugin::PluginSystem;
use serde::Deserialize;
use serde_json::Value;
use tauri::ipc::Response;
use tauri::State;

use super::{PluginInstallPreviewDto, PluginSummaryDto};
use crate::commands::CommandError;

/// 前端的 `PluginInstallSource`。旁加载的路径来自选文件与选文件夹的对话框，是绝对路径。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginInstallSourceDto {
    Index { id: String, version: String },
    Package { path: PathBuf },
    Folder { path: PathBuf },
}

impl From<PluginInstallSourceDto> for InstallSource {
    fn from(source: PluginInstallSourceDto) -> Self {
        match source {
            PluginInstallSourceDto::Index { id, version } => Self::Index { id, version },
            PluginInstallSourceDto::Package { path } => Self::Package { path },
            PluginInstallSourceDto::Folder { path } => Self::Folder { path },
        }
    }
}

/// 旁加载（包与文件夹）要开发者模式；签了名的包旁边要有同名的 `.minisig`。
#[tauri::command]
pub async fn preview_plugin_install(
    plugins: State<'_, PluginSystem>,
    source: PluginInstallSourceDto,
) -> Result<PluginInstallPreviewDto, CommandError> {
    Ok(plugins.preview_install(source.into()).await?.into())
}

/// 凭预览给的 token 落盘；token 只能用一次，10 分钟后过期。
#[tauri::command]
pub async fn install_plugin(
    plugins: State<'_, PluginSystem>,
    token: String,
) -> Result<PluginSummaryDto, CommandError> {
    Ok(plugins.install_previewed(&token).await?.into())
}

/// 删包、图标、全局键值与日志；实例里的私有键值随实例保留。
#[tauri::command]
pub async fn uninstall_plugin(
    plugins: State<'_, PluginSystem>,
    id: String,
) -> Result<(), CommandError> {
    Ok(plugins.uninstall(&id).await?)
}

#[tauri::command]
pub async fn rollback_plugin(
    plugins: State<'_, PluginSystem>,
    id: String,
) -> Result<PluginSummaryDto, CommandError> {
    Ok(plugins.rollback(&id).await?.into())
}

/// 授予待确认更新里新增的权限并切换到那一版。
#[tauri::command]
pub async fn accept_plugin_update(
    plugins: State<'_, PluginSystem>,
    id: String,
) -> Result<PluginSummaryDto, CommandError> {
    Ok(plugins.accept_update(&id).await?.into())
}

/// 恶意撤回的启用报 plugin_revoked，需要更新落樱的报 plugin_needs_newer_launcher，文件夹来源在开发者模式关着时报
/// plugin_developer_mode_required；崩溃停用与缺陷撤回的清掉原因后启用。
#[tauri::command]
pub async fn set_plugin_enabled(
    plugins: State<'_, PluginSystem>,
    id: String,
    enabled: bool,
) -> Result<PluginSummaryDto, CommandError> {
    Ok(plugins.set_enabled(&id, enabled).await?.into())
}

/// `permission` 是权限键；只能授予当前版本清单声明过的。
#[tauri::command]
pub async fn set_plugin_permission(
    plugins: State<'_, PluginSystem>,
    id: String,
    permission: String,
    granted: bool,
) -> Result<PluginSummaryDto, CommandError> {
    Ok(plugins
        .set_permission(&id, &permission, granted)
        .await?
        .into())
}

/// 按清单声明的类型与范围校验 `value`。
#[tauri::command]
pub async fn set_plugin_setting(
    plugins: State<'_, PluginSystem>,
    id: String,
    key: String,
    value: Value,
) -> Result<PluginSummaryDto, CommandError> {
    Ok(plugins.set_setting(&id, &key, value).await?.into())
}

/// 安装时重编码过的规范 PNG，以原始字节返回：不经材质协议，也不改内容安全策略。
#[tauri::command]
pub async fn plugin_icon(
    plugins: State<'_, PluginSystem>,
    id: String,
) -> Result<Response, CommandError> {
    Ok(Response::new(plugins.icon_png(&id).await?))
}

#[cfg(test)]
mod tests {
    use petalfall_core::plugin::manifest::Author;
    use petalfall_core::plugin::model::{InstallPreview, PermissionView};
    use petalfall_core::plugin::permission::PermissionKind;
    use serde_json::json;

    use super::*;

    #[test]
    fn install_sources_follow_the_front_end_shape() {
        let parse = |value: Value| serde_json::from_value::<PluginInstallSourceDto>(value);
        assert_eq!(
            InstallSource::from(
                parse(json!({"kind": "index", "id": "org.example.a", "version": "1.2.0"})).unwrap()
            ),
            InstallSource::Index {
                id: "org.example.a".into(),
                version: "1.2.0".into()
            }
        );
        assert_eq!(
            InstallSource::from(
                parse(json!({"kind": "package", "path": "D:/Downloads/a.pfplugin"})).unwrap()
            ),
            InstallSource::Package {
                path: "D:/Downloads/a.pfplugin".into()
            }
        );
        assert_eq!(
            InstallSource::from(parse(json!({"kind": "folder", "path": "D:/dev/a"})).unwrap()),
            InstallSource::Folder {
                path: "D:/dev/a".into()
            }
        );
        assert!(parse(json!({"kind": "url", "path": "https://example.org/a.pfplugin"})).is_err());
        assert!(parse(json!({"kind": "index", "id": "org.example.a"})).is_err());
    }

    #[test]
    fn install_preview_serializes_with_the_front_end_field_names() {
        let dto = PluginInstallPreviewDto::from(InstallPreview {
            token: "0123456789abcdef0123456789abcdef".into(),
            id: "org.example.notice-board".into(),
            name: "服务器公告板".into(),
            description: "显示服务器公告。".into(),
            version: "1.4.0".into(),
            authors: vec![Author {
                name: "示例作者".into(),
                url: None,
            }],
            license: "MIT".into(),
            repository: Some("https://example.org/notice-board".into()),
            source: "index".into(),
            signed: true,
            publisher_fingerprint: Some("5647 5aa7 5463 474c 0285 df5d bf2b cab7".into()),
            installed_version: Some("1.3.0".into()),
            permissions: vec![PermissionView {
                key: "network:*.example.org".into(),
                kind: PermissionKind::Network,
                host: Some("*.example.org".into()),
                reason: "读取公告".into(),
                granted: false,
                wide: true,
            }],
            added_permissions: vec!["network:*.example.org".into()],
            reads_and_sends: false,
            has_code: true,
        });
        assert_eq!(
            serde_json::to_value(dto).unwrap(),
            json!({
                "token": "0123456789abcdef0123456789abcdef", "id": "org.example.notice-board",
                "name": "服务器公告板", "description": "显示服务器公告。", "version": "1.4.0",
                "authors": [{"name": "示例作者", "url": null}], "license": "MIT",
                "repository": "https://example.org/notice-board", "source": "index", "signed": true,
                "publisher_fingerprint": "5647 5aa7 5463 474c 0285 df5d bf2b cab7",
                "installed_version": "1.3.0",
                "permissions": [{"key": "network:*.example.org", "kind": "network", "host": "*.example.org",
                                 "reason": "读取公告", "granted": false, "wide": true}],
                "added_permissions": ["network:*.example.org"],
                "reads_and_sends": false, "has_code": true,
            })
        );
    }
}
