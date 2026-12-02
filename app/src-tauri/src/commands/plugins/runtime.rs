//! 插件的面板、命令与开发者工具：渲染面板、面板事件、执行命令、界面校验与插件日志。
//!
//! 都经 setup 里托管的 [`PluginRuntimeManager`]：插件在第一次渲染面板或执行带代码的命令时才激活，
//! 内置的运行时模块也在那时才读盘编译，冷启动不碰它们。

use std::path::{Path, PathBuf};

use petalfall_core::plugin::api::PluginLog;
use petalfall_core::plugin::runtime_manager::PluginRuntimeManager;
use petalfall_core::plugin::views::{RenderedView, ViewIssue, VIEW_VERSION};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};

use super::{PluginLogDto, PluginViewDto, PluginViewIssueDto};
use crate::commands::CommandError;

/// 发行构建里内置 JS 运行时模块相对应用资源目录的子目录与文件名，须与预览版打包注入的 `bundle.resources` 一致。
pub const RUNTIME_MODULE_DIR: &str = "plugin-runtime";
pub const RUNTIME_MODULE_FILE: &str = "petalfall-js.wasm";
const WORKSPACE_RUNTIME_MODULE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../plugin-runtime/out/petalfall-js.wasm"
);

/// 内置 JS 运行时模块的位置。调试构建直接读仓库里构建脚本的产物（`bash plugin-runtime/build.sh`），
/// 发行构建读资源目录里随安装包分发的那份（非官方本机发行构建未打入资源目录时退回仓库产物）。
/// 这里只算路径，第一次激活插件时才读。
pub fn runtime_module_path(app: &AppHandle) -> tauri::Result<PathBuf> {
    if cfg!(debug_assertions) {
        return Ok(PathBuf::from(WORKSPACE_RUNTIME_MODULE));
    }
    let resource_dir = app.path().resource_dir()?;
    Ok(resolve_runtime_module_path(
        &resource_dir,
        false,
        petalfall_core::plugins::OFFICIAL_BUILD,
        Path::new(WORKSPACE_RUNTIME_MODULE),
    ))
}

fn resolve_runtime_module_path(
    resource_dir: &Path,
    debug_assertions: bool,
    official_build: bool,
    workspace_module: &Path,
) -> PathBuf {
    if debug_assertions {
        return workspace_module.to_path_buf();
    }
    let bundled = resource_dir
        .join(RUNTIME_MODULE_DIR)
        .join(RUNTIME_MODULE_FILE);
    if !official_build && !bundled.is_file() && workspace_module.is_file() {
        return workspace_module.to_path_buf();
    }
    bundled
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

    #[test]
    fn runtime_module_path_uses_bundled_resource_in_official_release_and_falls_back_locally() {
        let dir = tempfile::tempdir().unwrap();
        let resource_dir = dir.path().join("resources");
        let workspace_module = dir.path().join("workspace").join("petalfall-js.wasm");
        let bundled = resource_dir
            .join(RUNTIME_MODULE_DIR)
            .join(RUNTIME_MODULE_FILE);
        std::fs::create_dir_all(workspace_module.parent().unwrap()).unwrap();
        std::fs::write(&workspace_module, b"wasm-workspace").unwrap();

        // 调试构建总是读仓库产物。
        assert_eq!(
            resolve_runtime_module_path(&resource_dir, true, false, &workspace_module),
            workspace_module
        );
        // 官方发行构建只认应用资源目录，绝不回落到编译机上的源码路径。
        assert_eq!(
            resolve_runtime_module_path(&resource_dir, false, true, &workspace_module),
            bundled
        );
        // 非官方本机发行构建未随资源目录打包时退回仓库产物，存在打包产物时优先读资源目录。
        assert_eq!(
            resolve_runtime_module_path(&resource_dir, false, false, &workspace_module),
            workspace_module
        );
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, b"wasm-bundled").unwrap();
        assert_eq!(
            resolve_runtime_module_path(&resource_dir, false, false, &workspace_module),
            bundled
        );
    }

    #[test]
    fn dev_build_workflow_bundles_runtime_module_at_expected_resource_path() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.join("../..");
        let conf: Value = serde_json::from_str(
            &std::fs::read_to_string(manifest_dir.join("tauri.conf.json")).unwrap(),
        )
        .unwrap();
        let resources = conf
            .pointer("/bundle/resources")
            .and_then(Value::as_object)
            .expect("tauri.conf.json 应以对象形式声明 bundle.resources");
        assert!(resources.contains_key("../../LICENSE"));

        let workflow =
            std::fs::read_to_string(repo_root.join(".github/workflows/dev-build.yml")).unwrap();
        let target = format!("{RUNTIME_MODULE_DIR}/{RUNTIME_MODULE_FILE}");
        let mapping = format!("'../../plugin-runtime/out/petalfall-js.wasm': '{target}'");
        assert!(
            workflow.contains("bash plugin-runtime/build.sh"),
            "dev-build.yml 打包前必须构建 petalfall-js.wasm"
        );
        assert!(
            workflow.contains(&mapping),
            "dev-build.yml 必须将 petalfall-js.wasm 映射到 bundle.resources 的 {target}"
        );
    }
}
