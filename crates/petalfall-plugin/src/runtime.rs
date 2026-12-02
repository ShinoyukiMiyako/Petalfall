//! 插件运行时：每个插件一个 WASM 沙箱实例，里面跑内置的 JS 引擎；插件只能经 [`crate::abi`] 的 4 个导入做事。
//!
//! 时长口径：渲染、事件、命令、激活的预算按沙箱内的执行时间计，不含等宿主 I/O 的时间；
//! 整次调用另有 [`crate::limits::CALL_WALL_LIMIT`] 的墙钟上限。见 [`crate::limits`]。

use std::convert::Infallible;
use std::marker::PhantomData;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

/// 编译好的内置 JS 运行时模块。进程内加载一次，所有插件实例共享。
pub struct RuntimeModule {
    // 占位：加载尚未实现，这个类型构造不出来，依赖它的方法因此不可达。
    unconstructible: Infallible,
}

impl RuntimeModule {
    /// 校验、编译，并核对导入表恰好是 abi::IMPORTS、导出含 abi::EXPORTS。
    pub fn load(wasm: &[u8]) -> Result<Self, ModuleError> {
        // 占位：尚未实现，任何模块都判无效。
        let _ = wasm;
        Err(ModuleError::Invalid {
            reason: "运行时模块的加载尚未实现".to_owned(),
        })
    }

    /// (模块名, 函数名)，按模块里的顺序。
    pub fn imports(&self) -> Vec<(String, String)> {
        match self.unconstructible {}
    }

    pub fn exports(&self) -> Vec<String> {
        match self.unconstructible {}
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ModuleError {
    #[error("运行时模块无效：{reason}")]
    Invalid { reason: String },
    #[error("运行时模块的导入与宿主接口不符：{found:?}")]
    ImportMismatch { found: Vec<(String, String)> },
    #[error("运行时模块缺少导出 {name}")]
    MissingExport { name: String },
}

/// 准备激活的插件：清单已过 parse_manifest 与 check_compatible，main.js 已读进内存且不超过上限。
pub struct LoadedPlugin {
    pub manifest: crate::Manifest,
    pub main_js: String,
    pub grants: crate::Grants,
    /// 清单声明的设置项的当前值，settings.get 由运行时直接回答，不经宿主。
    pub settings: serde_json::Map<String, serde_json::Value>,
}

pub struct PluginRuntime<H: crate::HostServices> {
    // 占位：同 RuntimeModule，构造不出来。
    unconstructible: Infallible,
    _host: PhantomData<Arc<H>>,
}

impl<H: crate::HostServices> PluginRuntime<H> {
    pub fn new(module: Arc<RuntimeModule>, host: Arc<H>, surface: crate::ApiSurface) -> Self {
        let _ = (host, surface);
        match module.unconstructible {}
    }

    /// 建实例、调 _initialize、pf_boot、pf_load（求值 main.js 并等 activate(ctx) 落定）。
    /// 受 ACTIVATE_BUDGET 与 CALL_WALL_LIMIT 约束。没有 main 的插件不该走到这里，传进来判 Protocol。
    pub async fn activate(
        &self,
        plugin: LoadedPlugin,
        cancel: &CancellationToken,
    ) -> Result<PluginHandle<H>, CallError> {
        let _ = (plugin, cancel);
        match self.unconstructible {}
    }

    /// 还活着的沙箱实例数（含作废后尚未释放的）。门槛测试用它判不泄漏，诊断页也用。
    pub fn live_instances(&self) -> usize {
        match self.unconstructible {}
    }
}

/// 一个已激活的插件。同一插件的调用串行；任何计为崩溃的失败都让实例作废，之后的调用返回 Poisoned。
pub struct PluginHandle<H: crate::HostServices> {
    // 占位：同 RuntimeModule，构造不出来。
    unconstructible: Infallible,
    _host: PhantomData<Arc<H>>,
}

impl<H: crate::HostServices> PluginHandle<H> {
    pub fn plugin_id(&self) -> &crate::PluginId {
        match self.unconstructible {}
    }

    pub async fn render_panel(
        &self,
        panel: &str,
        instance_id: &str,
        cancel: &CancellationToken,
    ) -> Result<crate::ValidatedView, CallError> {
        let _ = (panel, instance_id, cancel);
        match self.unconstructible {}
    }

    /// Ok(None) 表示插件返回 null，界面保持原样。
    pub async fn panel_event(
        &self,
        panel: &str,
        instance_id: &str,
        event: ViewEvent,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::ValidatedView>, CallError> {
        let _ = (panel, instance_id, event, cancel);
        match self.unconstructible {}
    }

    pub async fn run_command(
        &self,
        command: &str,
        cancel: &CancellationToken,
    ) -> Result<(), CallError> {
        let _ = (command, cancel);
        match self.unconstructible {}
    }

    /// 线性内存当前字节数；实例已作废时为 None。
    pub async fn memory_bytes(&self) -> Option<usize> {
        match self.unconstructible {}
    }

    pub fn is_poisoned(&self) -> bool {
        match self.unconstructible {}
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewEvent {
    pub action: String,
    pub payload: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CallError {
    #[error("插件调用超出时限（{limit_ms} 毫秒）")]
    Timeout { limit_ms: u64 },
    #[error("插件调用已取消")]
    Cancelled,
    #[error("插件内存超出上限")]
    OutOfMemory,
    #[error("插件运行时中止：{reason}")]
    Trap { reason: String },
    #[error("插件脚本抛出异常：{message}")]
    Script {
        message: String,
        stack: Option<String>,
    },
    #[error("插件返回的界面无效：{0}")]
    InvalidView(crate::ViewError),
    #[error("插件未登记 {kind} {id} 的处理函数")]
    HandlerMissing { kind: &'static str, id: String },
    #[error("插件实例已作废，需要重新激活")]
    Poisoned,
    #[error("插件与宿主之间的调用格式无效：{reason}")]
    Protocol { reason: String },
}

impl CallError {
    /// Timeout、OutOfMemory、Trap、Protocol 计为崩溃（实例作废，插件管理按 5 分钟 3 次停用）；
    /// Script、InvalidView、HandlerMissing 不作废实例；Cancelled 作废实例但不计崩溃。
    pub fn counts_as_crash(&self) -> bool {
        // 占位：尚未实现，一律按崩溃算，宁可多作废实例。
        true
    }
}
