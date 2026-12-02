//! 安装包体积估算的上界：把插件运行时整条链接进来（引擎、调用循环、权限判定、清单与界面校验），
//! 激活探针插件并渲染它的第一个面板，界面的 JSON 打到标准输出。
//! 与 `size_floor` 压缩后的体积之差，再加上压缩后的运行时模块，就是插件运行时给安装包带来的增量估计。
//!
//! 用法：`size_probe <运行时模块> <探针目录>`，探针目录里放清单与它的 main 脚本。

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_plugin::host::{CallerInfo, HostCall, HostError, HostFuture, HostServices, LogLevel};
use petalfall_plugin::manifest::MANIFEST_FILE;
use petalfall_plugin::{
    ApiSurface, Grants, LoadedPlugin, PluginId, PluginRuntime, RuntimeModule, parse_manifest,
};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

/// 存储永远是空的，其余宿主调用一律以暂不可用拒绝；console 输出转到标准错误。
struct ProbeHost;

impl HostServices for ProbeHost {
    fn call<'a>(&'a self, _caller: &'a CallerInfo, call: HostCall) -> HostFuture<'a, Value> {
        Box::pin(async move {
            match call {
                HostCall::StorageGet { .. } => Ok(json!({"found": false, "value": null})),
                other => Err(HostError::Unavailable {
                    reason: format!("体积探针不提供 {}", other.method()),
                }),
            }
        })
    }

    fn log(&self, plugin: &PluginId, level: LogLevel, line: &str) {
        eprintln!("[{} {level:?}] {line}", plugin.as_str());
    }
}

fn load_plugin(dir: &Path) -> Result<LoadedPlugin, Box<dyn Error>> {
    let manifest = parse_manifest(&std::fs::read(dir.join(MANIFEST_FILE))?)?;
    let main = manifest.main.as_ref().ok_or("探针插件没有 main 脚本")?;
    let main_js = std::fs::read_to_string(dir.join(main.as_str()))?;
    let grants = Grants::all_declared(&manifest.permissions);
    Ok(LoadedPlugin {
        manifest,
        main_js,
        grants,
        settings: Map::new(),
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(module_path), Some(probe_dir), None) = (args.next(), args.next(), args.next()) else {
        return Err("用法：size_probe <运行时模块> <探针目录>".into());
    };
    let wasm = std::fs::read(PathBuf::from(module_path))?;
    let plugin = load_plugin(Path::new(&probe_dir))?;
    let panel = plugin
        .manifest
        .contributes
        .instance_panels
        .first()
        .ok_or("探针插件没有面板")?
        .id
        .as_str()
        .to_owned();

    let tokio = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let view = tokio.block_on(async {
        let module = RuntimeModule::load(&wasm)?;
        let runtime = PluginRuntime::new(Arc::new(module), Arc::new(ProbeHost), ApiSurface::Stable);
        let cancel = CancellationToken::new();
        let handle = runtime.activate(plugin, &cancel).await?;
        let view = handle.render_panel(&panel, "size-probe", &cancel).await?;
        Ok::<_, petalfall_plugin::Error>(view)
    })?;
    println!("{}", view.to_json());
    Ok(())
}
