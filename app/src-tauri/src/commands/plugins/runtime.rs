//! 插件的面板、命令与开发者工具：渲染面板、面板事件、执行命令、界面校验与插件日志。
//!
//! 都经 setup 里托管的 [`PluginRuntimeManager`]：插件在第一次渲染面板或执行带代码的命令时才激活，
//! 内置的运行时模块也在那时才读盘编译，冷启动不碰它们。

use std::path::PathBuf;

use petalfall_core::plugin::api::PluginLog;
use petalfall_core::plugin::runtime_manager::PluginRuntimeManager;
use petalfall_core::plugin::views::{RenderedView, ViewIssue, VIEW_VERSION};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};

use super::{PluginLogDto, PluginViewDto, PluginViewIssueDto};
use crate::commands::CommandError;

/// 内置 JS 运行时模块的位置。调试构建直接读仓库里构建脚本的产物（`bash plugin-runtime/build.sh`），
/// 发行构建读资源目录里随安装包分发的那份。这里只算路径，第一次激活插件时才读。
pub fn runtime_module_path(app: &AppHandle) -> tauri::Result<PathBuf> {
    if cfg!(debug_assertions) {
        Ok(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugin-runtime/out/petalfall-js.wasm"
        )))
    } else {
        Ok(app
            .path()
            .resource_dir()?
            .join("plugin-runtime")
            .join("petalfall-js.wasm"))
    }
}

impl From<RenderedView> for PluginViewDto {
    fn from(view: RenderedView) -> Self {
        Self {
            view_version: VIEW_VERSION,
            root: view.root,
        }
    }
}

impl From<ViewIssue> for PluginViewIssueDto {
    fn from(issue: ViewIssue) -> Self {
        Self {
            path: issue.path,
            message: issue.message,
        }
    }
}

impl From<PluginLog> for PluginLogDto {
    fn from(log: PluginLog) -> Self {
        Self {
            text: log.text,
            truncated: log.truncated,
        }
    }
}

#[tauri::command]
pub async fn render_plugin_panel(
    runtime: State<'_, PluginRuntimeManager>,
    plugin_id: String,
    panel_id: String,
    instance_id: String,
) -> Result<PluginViewDto, CommandError> {
    Ok(runtime
        .render_panel(&plugin_id, &panel_id, &instance_id)
        .await?
        .into())
}

/// 插件没给新界面时回 null，前端保持原样。`payload` 是按钮带的附加数据，原样交给插件。
#[tauri::command]
pub async fn plugin_panel_event(
    runtime: State<'_, PluginRuntimeManager>,
    plugin_id: String,
    panel_id: String,
    instance_id: String,
    action: String,
    payload: Option<Value>,
) -> Result<Option<PluginViewDto>, CommandError> {
    Ok(runtime
        .panel_event(&plugin_id, &panel_id, &instance_id, &action, payload)
        .await?
        .map(Into::into))
}

/// 只收带代码的命令；只打开网址的命令由前端确认后经 `open_plugin_url` 打开。
#[tauri::command]
pub async fn run_plugin_command(
    runtime: State<'_, PluginRuntimeManager>,
    plugin_id: String,
    command_id: String,
) -> Result<(), CommandError> {
    Ok(runtime.run_command(&plugin_id, &command_id).await?)
}

/// 开发者模式下的界面校验：没有问题时为空表。
#[tauri::command]
pub async fn validate_plugin_view(
    runtime: State<'_, PluginRuntimeManager>,
    json: String,
) -> Result<Vec<PluginViewIssueDto>, CommandError> {
    Ok(runtime
        .validate_view(&json)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

/// 开发者模式下看插件日志的尾部。
#[tauri::command]
pub async fn plugin_log(
    runtime: State<'_, PluginRuntimeManager>,
    id: String,
) -> Result<PluginLogDto, CommandError> {
    Ok(runtime.log(&id).await?.into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn views_issues_and_logs_serialize_with_the_front_end_field_names() {
        let view = PluginViewDto::from(RenderedView {
            root: json!({"type": "text", "text": "", "screened": "device_code"}),
            rows: 1,
        });
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({"view_version": 1, "root": {"type": "text", "text": "", "screened": "device_code"}})
        );
        let issue = PluginViewIssueDto::from(ViewIssue {
            path: "root.children[2].text".into(),
            message: "文字超过 4096 字节".into(),
        });
        assert_eq!(
            serde_json::to_value(issue).unwrap(),
            json!({"path": "root.children[2].text", "message": "文字超过 4096 字节"})
        );
        let log = PluginLogDto::from(PluginLog {
            text: "INFO  渲染了一次\n".into(),
            truncated: true,
        });
        assert_eq!(
            serde_json::to_value(log).unwrap(),
            json!({"text": "INFO  渲染了一次\n", "truncated": true})
        );
    }
}
