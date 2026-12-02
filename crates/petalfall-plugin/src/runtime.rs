//! 插件运行时：每个插件一个 WASM 沙箱实例，里面跑内置的 JS 引擎；插件只能经 [`crate::abi`] 的 4 个导入做事。
//!
//! 时长口径：渲染、事件、命令、激活的预算按沙箱内的执行时间计，不含等宿主 I/O 的时间；
//! 整次调用另有 [`crate::limits::CALL_WALL_LIMIT`] 的墙钟上限。见 [`crate::limits`]。
//!
//! 宿主调用不用 wasmi 的可恢复调用，而是「排队加落定」：JS 把请求排进队列、返回 PENDING，
//! 宿主在异步一侧并发跑完再逐个落定回去。这样每一步都是一次普通的同步调用，换引擎时调用循环不用改。

mod dispatch;
#[cfg(test)]
mod tests;
mod wasmi_engine;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use self::dispatch::{Call, Plugin, RateLimits, Target};
use self::wasmi_engine::{CompiledModule, FUEL_SLICE, Sandbox, SandboxConfig};
use crate::host::{CallerInfo, HostServices};
use crate::permission::PermissionKind;
use crate::{ApiSurface, PluginId, ValidatedView, ViewContext, limits, validate_view};

/// 编译好的内置 JS 运行时模块。进程内加载一次，所有插件实例共享。
pub struct RuntimeModule {
    compiled: CompiledModule,
}

impl RuntimeModule {
    /// 校验、编译，并核对导入表恰好是 abi::IMPORTS、导出含 abi::EXPORTS，签名与宿主接口一致。
    pub fn load(wasm: &[u8]) -> Result<Self, ModuleError> {
        Ok(Self {
            compiled: CompiledModule::compile(wasm)?,
        })
    }

    /// (模块名, 函数名)，按模块里的顺序。
    pub fn imports(&self) -> Vec<(String, String)> {
        self.compiled.imports()
    }

    pub fn exports(&self) -> Vec<String> {
        self.compiled.exports()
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

pub struct PluginRuntime<H: HostServices> {
    module: Arc<RuntimeModule>,
    host: Arc<H>,
    surface: ApiSurface,
    live: Arc<AtomicUsize>,
    rates: Mutex<HashMap<PluginId, Arc<RateLimits>>>,
    detached: Mutex<HashMap<PluginId, Arc<AtomicUsize>>>,
    memory_limit: usize,
}

impl<H: HostServices> PluginRuntime<H> {
    pub fn new(module: Arc<RuntimeModule>, host: Arc<H>, surface: ApiSurface) -> Self {
        Self {
            module,
            host,
            surface,
            live: Arc::new(AtomicUsize::new(0)),
            rates: Mutex::new(HashMap::new()),
            detached: Mutex::new(HashMap::new()),
            memory_limit: usize::try_from(limits::MEMORY_LIMIT_BYTES)
                .expect("线性内存上限放得进 usize"),
        }
    }

    /// 把线性内存上限调到低于 JS 堆上限，好让测试走「线性内存先撑满」的那条路。
    #[cfg(test)]
    pub(crate) fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.memory_limit = bytes;
        self
    }

    fn rate_limits(&self, plugin: &PluginId) -> Arc<RateLimits> {
        let mut rates = self.rates.lock().expect("限频表的锁不会在持锁时崩溃");
        Arc::clone(rates.entry(plugin.clone()).or_default())
    }

    fn detached_counter(&self, plugin: &PluginId) -> Arc<AtomicUsize> {
        let mut detached = self
            .detached
            .lock()
            .expect("后台调用计数表的锁不会在持锁时崩溃");
        Arc::clone(detached.entry(plugin.clone()).or_default())
    }

    /// 建实例、调 _initialize、pf_boot、pf_load（求值 main.js 并等 activate(ctx) 落定）。
    /// 受 ACTIVATE_BUDGET 与 CALL_WALL_LIMIT 约束。没有 main 的插件不该走到这里，传进来判 Protocol。
    pub async fn activate(
        &self,
        plugin: LoadedPlugin,
        cancel: &CancellationToken,
    ) -> Result<PluginHandle<H>, CallError> {
        let LoadedPlugin {
            manifest,
            main_js,
            grants,
            settings,
        } = plugin;
        if manifest.main.is_none() {
            return Err(CallError::Protocol {
                reason: format!("插件 {} 没有 main 脚本，不需要激活", manifest.id.as_str()),
            });
        }
        if cancel.is_cancelled() {
            return Err(CallError::Cancelled);
        }
        let id = manifest.id;
        let lifecycle = CancellationToken::new();
        let mut lifecycle_guard = Some(lifecycle.clone().drop_guard());
        let detached = self.detached_counter(&id);
        let plugin = Plugin {
            host: Arc::clone(&self.host),
            id: id.clone(),
            grants,
            settings,
            open_url_hosts: manifest
                .permissions
                .iter()
                .filter(|decl| decl.kind == PermissionKind::OpenUrl)
                .flat_map(|decl| decl.hosts.iter().cloned())
                .collect(),
            rates: self.rate_limits(&id),
            lifecycle,
            detached: Arc::clone(&detached),
        };

        let call_cancel = cancel.child_token();
        let _stop_on_drop = call_cancel.clone().drop_guard();
        let caller = CallerInfo {
            plugin: id.clone(),
            instance_id: None,
        };
        let call = Call::new(caller, Target::Activate, id.as_str(), call_cancel);

        let module = Arc::clone(&self.module);
        let host = Arc::clone(&self.host);
        let log_id = id.clone();
        let config = SandboxConfig {
            memory_limit: self.memory_limit,
            fuel_slice: FUEL_SLICE,
            log: Box::new(move |level, line| host.log(&log_id, level, line)),
            live: Arc::clone(&self.live),
            detached,
        };
        let boot = dispatch::boot_config(&id, self.surface);
        let limits = call.limits();
        let (sandbox, first) = dispatch::run_blocking(move || {
            let mut sandbox = Sandbox::instantiate(&module.compiled, config, limits)?;
            let first = sandbox.boot_and_load(&boot, main_js.as_bytes());
            Ok::<_, CallError>((sandbox, first))
        })
        .await??;

        let (sandbox, result) = dispatch::drive(&plugin, &call, sandbox, first).await;
        // 激活失败时实例不交出去，Store 与生命周期令牌随之释放。
        result?;
        let sandbox = sandbox.expect("调用成功时沙箱总会交回");
        if let Some(guard) = lifecycle_guard.take() {
            guard.disarm();
        }
        Ok(PluginHandle {
            plugin,
            sandbox: tokio::sync::Mutex::new(Some(sandbox)),
            poisoned: AtomicBool::new(false),
        })
    }

    /// 还活着的沙箱实例数（含作废后尚未释放的）。门槛测试用它判不泄漏，诊断页也用。
    pub fn live_instances(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
}

/// 一个已激活的插件。同一插件的调用串行；任何计为崩溃的失败都让实例作废，之后的调用返回 Poisoned。
pub struct PluginHandle<H: HostServices> {
    plugin: Plugin<H>,
    /// 调用进行中沙箱被移进阻塞线程池，这里是 None；作废后永远是 None。
    sandbox: tokio::sync::Mutex<Option<Sandbox>>,
    poisoned: AtomicBool,
}

/// 调用的 future 在中途被丢弃时，沙箱已经交给阻塞线程池、拿不回来，实例就此作废并取消全部未等待的后台调用。
struct PoisonOnDrop<'a> {
    flag: &'a AtomicBool,
    lifecycle: &'a CancellationToken,
    armed: bool,
}

impl Drop for PoisonOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.flag.store(true, Ordering::SeqCst);
            self.lifecycle.cancel();
        }
    }
}

impl<H: HostServices> Drop for PluginHandle<H> {
    fn drop(&mut self) {
        self.plugin.lifecycle.cancel();
    }
}

impl<H: HostServices> PluginHandle<H> {
    pub fn plugin_id(&self) -> &PluginId {
        &self.plugin.id
    }

    pub(crate) fn lifecycle_token(&self) -> CancellationToken {
        self.plugin.lifecycle.clone()
    }

    async fn call(
        &self,
        target: Target,
        id: &str,
        instance_id: Option<&str>,
        event: Option<&ViewEvent>,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, CallError> {
        // 还没进沙箱就已取消的调用不碰实例，实例照旧可用。
        if cancel.is_cancelled() {
            return Err(CallError::Cancelled);
        }
        let mut slot = self.sandbox.lock().await;
        let Some(mut sandbox) = slot.take() else {
            return Err(CallError::Poisoned);
        };
        if self.plugin.lifecycle.is_cancelled() {
            *slot = Some(sandbox);
            return Err(CallError::Cancelled);
        }
        let mut poison = PoisonOnDrop {
            flag: &self.poisoned,
            lifecycle: &self.plugin.lifecycle,
            armed: true,
        };

        let call_cancel = cancel.child_token();
        let _stop_on_drop = call_cancel.clone().drop_guard();
        let caller = CallerInfo {
            plugin: self.plugin.id.clone(),
            instance_id: instance_id.map(str::to_owned),
        };
        let call = Call::new(caller, target, id, call_cancel);
        sandbox.begin_call(call.limits());
        let request = call.request(event);
        let (sandbox, first) =
            dispatch::step(sandbox, move |sandbox| sandbox.dispatch(&request)).await?;
        let (sandbox, result) = dispatch::drive(&self.plugin, &call, sandbox, first).await;
        if let Some(sandbox) = sandbox {
            *slot = Some(sandbox);
            poison.armed = false;
        }
        result
    }

    fn view(&self, output: &[u8]) -> Result<ValidatedView, CallError> {
        let ctx = ViewContext {
            open_url_hosts: &self.plugin.open_url_hosts,
        };
        validate_view(output, &ctx).map_err(CallError::InvalidView)
    }

    pub async fn render_panel(
        &self,
        panel: &str,
        instance_id: &str,
        cancel: &CancellationToken,
    ) -> Result<ValidatedView, CallError> {
        let output = self
            .call(Target::Render, panel, Some(instance_id), None, cancel)
            .await?;
        self.view(&output)
    }

    /// Ok(None) 表示插件返回 null，界面保持原样。
    pub async fn panel_event(
        &self,
        panel: &str,
        instance_id: &str,
        event: ViewEvent,
        cancel: &CancellationToken,
    ) -> Result<Option<ValidatedView>, CallError> {
        let output = self
            .call(
                Target::Event,
                panel,
                Some(instance_id),
                Some(&event),
                cancel,
            )
            .await?;
        if output.trim_ascii() == b"null" {
            return Ok(None);
        }
        self.view(&output).map(Some)
    }

    pub async fn run_command(
        &self,
        command: &str,
        cancel: &CancellationToken,
    ) -> Result<(), CallError> {
        // 命令处理函数的返回值没有意义，丢弃。
        self.call(Target::Command, command, None, None, cancel)
            .await
            .map(drop)
    }

    /// 线性内存当前字节数；实例已作废时为 None。
    pub async fn memory_bytes(&self) -> Option<usize> {
        self.sandbox
            .lock()
            .await
            .as_ref()
            .map(Sandbox::memory_bytes)
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::SeqCst)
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
        match self {
            Self::Timeout { .. }
            | Self::OutOfMemory
            | Self::Trap { .. }
            | Self::Protocol { .. } => true,
            Self::Cancelled
            | Self::Script { .. }
            | Self::InvalidView(_)
            | Self::HandlerMissing { .. }
            | Self::Poisoned => false,
        }
    }

    /// 这次失败之后实例是否不再可信、必须丢弃。
    fn poisons_instance(&self) -> bool {
        self.counts_as_crash() || matches!(self, Self::Cancelled)
    }
}
