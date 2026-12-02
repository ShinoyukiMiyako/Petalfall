//! 插件的按需激活与调用。外壳单独托管一个 [`PluginRuntimeManager`]，渲染面板、面板事件与命令都经它。
//!
//! - 冷启动什么都不做：内置的运行时模块在第一次激活时才读盘、编译，此前引擎实例数为 0。
//! - 第一次渲染面板、处理面板事件或执行带代码的命令时激活。同一插件的激活与调用在一把锁里串行，
//!   不同插件互不等待。
//! - 每次调用拿到锁之后按此刻的登记表核对：系统开着、远程开关没关、插件启用且没有停用原因。激活时的登记项
//!   （版本、授权、设置等）变了，或文件夹来源的清单与 main.js 的修改时间变了，先丢掉旧实例再激活。
//! - [`PluginRuntimeManager::housekeeping`]（外壳 spawn）订阅登记表的变更广播：拿此刻的登记表去比，按旧登记项
//!   在跑的调用经取消令牌尽快返回，对不上的闲置实例释放；另外每分钟查一次，10 分钟没有调用的实例释放。
//! - 失败按运行时的归类（[`CallError::counts_as_crash`]）：超时、内存超限、运行时中止计为崩溃，
//!   5 分钟内 3 次写停用原因 `crashed` 并推 `disabled`。会话日志只记激活、崩溃、停用与限额命中；
//!   插件自己的输出与每次失败的原因写插件日志。

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex, OnceCell};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::api::{PluginApi, PluginLog, read_plugin_log};
use crate::host::LogLevel;
use crate::limits;
use crate::manifest::{
    Incompatibility, MANIFEST_FILE, Manifest, PluginId, SettingContrib, check_compatible,
};
use crate::model::{CallFailure, PluginError, PluginEvent, SHAPES_VERSION, ShapesFile, shape_key};
use crate::permission::{HostPattern, PermissionKind};
use crate::registry::{RegistryEntry, disabled, grants_from_records, source};
use crate::runtime::{
    CallError, LoadedPlugin, PluginHandle, PluginRuntime, RuntimeModule, ViewEvent,
};
use crate::system::{Change, InstalledPlugin, PluginSystem};
use crate::view::ValidatedView;
use crate::views::{self, RenderedView, ViewIssue};

/// 多久查一次空闲实例。实例在空闲满 [`limits::IDLE_RELEASE`] 之后的这么久之内释放。
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct PluginRuntimeManager {
    inner: Arc<Inner>,
}

struct Inner {
    system: PluginSystem,
    /// 内置 JS 运行时模块的文件，第一次激活时才读。
    module: PathBuf,
    api: Arc<PluginApi>,
    /// 第一次激活时编译运行时模块、建好引擎；限频窗口挂在它上面，整个进程只有这一个。
    engine: OnceCell<Arc<PluginRuntime<PluginApi>>>,
    plugins: StdMutex<HashMap<String, Arc<PluginState>>>,
    /// 面板形状缓存在内存里的一份，第一次记形状时从磁盘读；行数没变就不写盘。
    shapes: Mutex<Option<BTreeMap<String, u32>>>,
}

/// 一个插件的实例槽。卸载之后槽还留在表里，空着，下一次调用照常报未安装。
struct PluginState {
    /// 激活与调用都在这把锁里，同一插件的调用因此串行。
    slot: Mutex<Option<Active>>,
    /// 运行态、槽位元信息与退场清槽标记受同一把同步锁保护，确保 `settle` 与 `call_in` 原子协作。
    meta: StdMutex<StateMeta>,
    last_used: StdMutex<Instant>,
}

#[derive(Default)]
struct StateMeta {
    next_run_id: u64,
    /// 持着 `slot` 的那次调用：它按哪份登记项跑、怎样取消它。
    running: Option<Running>,
    /// 当前留在 `slot` 里的实例依据与生命周期令牌（与 `slot` 同步更新）。
    slotted: Option<Slotted>,
    /// `settle` 发现槽位与当前登记项不符但抢不到 `slot` 时置位，由持锁方退出前或在释放 `slot` 后补清。
    evict_on_exit: bool,
}

struct Running {
    run_id: u64,
    /// 还没读登记项时为 None；若在此窗口内发生过 `settle`，置 `reconciled_before_pin` 让调用方重读登记表。
    entry: Option<RegistryEntry>,
    reconciled_before_pin: bool,
    cancel: CancellationToken,
}

struct Slotted {
    entry: RegistryEntry,
    lifecycle: CancellationToken,
}

/// 持有 `slot` 与对应 `running` 记录的会话守卫：无论正常返回、错误退出还是 future 被丢弃，
/// 都先在持 `slot` 期间按退场标记清槽，再释放 `slot`，随后按 `run_id` 清 `running` 并复核 `evict_on_exit`。
struct SlotSession<'a> {
    state: &'a PluginState,
    slot: Option<tokio::sync::MutexGuard<'a, Option<Active>>>,
    run_id: u64,
    cancel: CancellationToken,
}

impl SlotSession<'_> {
    fn slot(&self) -> &Option<Active> {
        self.slot.as_ref().expect("会话期间始终持有槽位锁")
    }

    fn set_active(&mut self, active: Active) {
        let slotted = Slotted {
            entry: active.entry.clone(),
            lifecycle: active.handle.lifecycle_token(),
        };
        **self.slot.as_mut().expect("会话期间始终持有槽位锁") = Some(active);
        let mut meta = self.state.meta.lock().expect("状态锁不会在持锁时崩溃");
        meta.slotted = Some(slotted);
        meta.evict_on_exit = false;
    }

    fn clear_slot(&mut self) {
        **self.slot.as_mut().expect("会话期间始终持有槽位锁") = None;
        let mut meta = self.state.meta.lock().expect("状态锁不会在持锁时崩溃");
        meta.slotted = None;
        meta.evict_on_exit = false;
    }
}

impl Drop for SlotSession<'_> {
    fn drop(&mut self) {
        if let Some(mut slot) = self.slot.take() {
            {
                let mut meta = self.state.meta.lock().expect("状态锁不会在持锁时崩溃");
                let should_clear = slot.as_ref().is_some_and(|active| {
                    meta.evict_on_exit
                        || self.cancel.is_cancelled()
                        || active.handle.is_poisoned()
                        || active.handle.lifecycle_token().is_cancelled()
                });
                if should_clear {
                    *slot = None;
                    meta.slotted = None;
                    meta.evict_on_exit = false;
                }
            }
            drop(slot);
        }
        let retry_evict = {
            let mut meta = self.state.meta.lock().expect("状态锁不会在持锁时崩溃");
            if meta
                .running
                .as_ref()
                .is_some_and(|running| running.run_id == self.run_id)
            {
                meta.running = None;
            }
            meta.evict_on_exit
        };
        if retry_evict {
            self.state.try_evict_marked();
        }
    }
}

impl PluginState {
    fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            meta: StdMutex::new(StateMeta::default()),
            last_used: StdMutex::new(Instant::now()),
        }
    }

    fn touch(&self) {
        *self.last_used.lock().expect("时刻的锁不会在持锁时崩溃") = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        self.last_used
            .lock()
            .expect("时刻的锁不会在持锁时崩溃")
            .elapsed()
    }

    /// 拿到 `slot` 之后、读登记项之前调用。
    fn begin_session<'a>(
        &'a self,
        slot: tokio::sync::MutexGuard<'a, Option<Active>>,
        cancel: CancellationToken,
    ) -> SlotSession<'a> {
        let run_id = {
            let mut meta = self.meta.lock().expect("状态锁不会在持锁时崩溃");
            meta.next_run_id = meta.next_run_id.wrapping_add(1);
            let run_id = meta.next_run_id;
            meta.running = Some(Running {
                run_id,
                entry: None,
                reconciled_before_pin: false,
                cancel: cancel.clone(),
            });
            run_id
        };
        SlotSession {
            state: self,
            slot: Some(slot),
            run_id,
            cancel,
        }
    }

    /// 固定本次调用依据的登记项；若读表期间发生过 `settle`，返回 `false` 要求调用方重读。
    fn pin(&self, entry: &RegistryEntry) -> bool {
        let mut meta = self.meta.lock().expect("状态锁不会在持锁时崩溃");
        let Some(running) = meta.running.as_mut() else {
            return false;
        };
        if running.reconciled_before_pin {
            running.reconciled_before_pin = false;
            return false;
        }
        running.entry = Some(entry.clone());
        true
    }

    fn evict_pending(&self) -> bool {
        self.meta
            .lock()
            .expect("状态锁不会在持锁时崩溃")
            .evict_on_exit
    }

    fn try_evict_marked(&self) -> bool {
        let Ok(mut slot) = self.slot.try_lock() else {
            return false;
        };
        let mut meta = self.meta.lock().expect("状态锁不会在持锁时崩溃");
        let should_clear = slot.as_ref().is_some_and(|active| {
            meta.evict_on_exit || active.handle.lifecycle_token().is_cancelled()
        });
        if should_clear {
            *slot = None;
            meta.slotted = None;
            meta.evict_on_exit = false;
            true
        } else {
            if slot.is_none() {
                meta.slotted = None;
                meta.evict_on_exit = false;
            }
            false
        }
    }

    /// 对照此刻的登记项（插件不该再跑时为 None）：按别的登记项在跑的调用取消，
    /// 槽位实例与 `current` 不符时立即取消其生命周期并置退场清槽标记，闲置时当场释放。
    /// 返回是否立即释放了实例。
    fn settle(&self, current: Option<&RegistryEntry>) -> bool {
        let mut need_evict = false;
        {
            let mut meta = self.meta.lock().expect("状态锁不会在持锁时崩溃");
            if let Some(running) = meta.running.as_mut() {
                match &running.entry {
                    Some(entry) if current != Some(entry) => running.cancel.cancel(),
                    None => running.reconciled_before_pin = true,
                    _ => {}
                }
            }
            if let Some(slotted) = meta.slotted.as_ref()
                && current != Some(&slotted.entry)
            {
                slotted.lifecycle.cancel();
                meta.evict_on_exit = true;
                need_evict = true;
            }
        }
        if !need_evict {
            return false;
        }
        self.try_evict_marked()
    }
}

/// 一个已激活的插件实例与激活时的依据。
struct Active {
    handle: PluginHandle<PluginApi>,
    entry: RegistryEntry,
    manifest: Manifest,
    /// 文件夹来源才有。
    watch: Option<FolderWatch>,
}

impl Active {
    async fn current(&self, entry: &RegistryEntry) -> Result<bool, PluginError> {
        if self.handle.is_poisoned()
            || self.handle.lifecycle_token().is_cancelled()
            || self.entry != *entry
        {
            return Ok(false);
        }
        match &self.watch {
            Some(watch) => watch.unchanged().await,
            None => Ok(true),
        }
    }
}

/// 文件夹来源的清单与 main.js 在激活时的修改时间。开发者改了文件，下一次调用前自动重新激活。
struct FolderWatch {
    manifest: PathBuf,
    main_js: PathBuf,
    stamp: (Option<SystemTime>, Option<SystemTime>),
}

async fn modified(path: &Path) -> Result<Option<SystemTime>, PluginError> {
    let io = |source| PluginError::Io {
        path: path.to_owned(),
        source,
    };
    match tokio::fs::metadata(path).await {
        Ok(meta) => meta.modified().map(Some).map_err(io),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(io(err)),
    }
}

impl FolderWatch {
    async fn read(manifest: PathBuf, main_js: PathBuf) -> Result<Self, PluginError> {
        let stamp = (modified(&manifest).await?, modified(&main_js).await?);
        Ok(Self {
            manifest,
            main_js,
            stamp,
        })
    }

    async fn unchanged(&self) -> Result<bool, PluginError> {
        Ok((
            modified(&self.manifest).await?,
            modified(&self.main_js).await?,
        ) == self.stamp)
    }
}

enum Request<'a> {
    Render {
        panel: &'a str,
        instance: &'a str,
    },
    Event {
        panel: &'a str,
        instance: &'a str,
        event: ViewEvent,
    },
    Command {
        command: &'a str,
    },
}

enum Outcome {
    View(ValidatedView),
    /// 面板事件返回 null：界面保持原样。
    Unchanged,
    Done,
}

struct Called {
    plugin: PluginId,
    outcome: Outcome,
    /// 清单 `open_url` 权限声明的主机，核对说明块里的链接用。
    open_url_hosts: Vec<HostPattern>,
}

fn unix_millis() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时间不早于 1970 年");
    u64::try_from(since.as_millis()).expect("毫秒数放得进 u64")
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// 用户关掉的、宿主停用的、来源不认识的都不跑。文件夹来源在开发者模式关掉时已由总开关写上停用原因。
fn runnable(id: &str, entry: &RegistryEntry) -> Result<(), PluginError> {
    if let Some(reason) = &entry.disabled_reason {
        return Err(PluginError::Disabled {
            id: id.to_owned(),
            reason: Some(reason.clone()),
        });
    }
    let known_source = matches!(
        entry.source.as_str(),
        source::INDEX | source::PACKAGE | source::FOLDER
    );
    if !entry.enabled || !known_source {
        return Err(PluginError::Disabled {
            id: id.to_owned(),
            reason: None,
        });
    }
    Ok(())
}

fn check_target(
    id: &PluginId,
    manifest: &Manifest,
    request: &Request<'_>,
) -> Result<(), PluginError> {
    let id = id.as_str();
    match request {
        Request::Render { panel, .. } | Request::Event { panel, .. } => {
            if manifest
                .contributes
                .instance_panels
                .iter()
                .any(|declared| declared.id.as_str() == *panel)
            {
                Ok(())
            } else {
                Err(PluginError::InvalidArgument(format!(
                    "插件 {id} 没有面板 {panel}"
                )))
            }
        }
        Request::Command { command } => {
            match manifest
                .contributes
                .commands
                .iter()
                .find(|declared| declared.id.as_str() == *command)
            {
                None => Err(PluginError::InvalidArgument(format!(
                    "插件 {id} 没有命令 {command}"
                ))),
                Some(declared) if declared.open_url.is_some() => Err(PluginError::InvalidArgument(
                    format!("插件 {id} 的命令 {command} 只打开网址，不运行代码"),
                )),
                Some(_) => Ok(()),
            }
        }
    }
}

fn declared_open_url(manifest: &Manifest) -> Vec<HostPattern> {
    manifest
        .permissions
        .iter()
        .filter(|decl| decl.kind == PermissionKind::OpenUrl)
        .flat_map(|decl| decl.hosts.iter().cloned())
        .collect()
}

fn incompatibility(why: &Incompatibility) -> String {
    match why {
        Incompatibility::ApiTooNew { required, provided } => {
            format!("插件要求接口级别 {required}，本机提供 {provided}")
        }
        Incompatibility::ExperimentalUnavailable { names } => {
            format!("插件用到本构建没有的实验接口：{}", names.join("、"))
        }
    }
}

/// 每个声明的设置项取存下的值；没存过、类型对不上、单选不在当前选项内或数值不在范围内时取清单默认值。
/// 与概览里给前端看的取值同一规则。
fn settings_values(declared: &[SettingContrib], stored: &Map<String, Value>) -> Map<String, Value> {
    declared
        .iter()
        .map(|setting| {
            let (key, value) = match setting {
                SettingContrib::Toggle { key, default, .. } => {
                    let value = stored
                        .get(key.as_str())
                        .filter(|v| v.is_boolean())
                        .cloned()
                        .unwrap_or(Value::Bool(*default));
                    (key.as_str(), value)
                }
                SettingContrib::Choice {
                    key,
                    options,
                    default,
                    ..
                } => {
                    let value = stored
                        .get(key.as_str())
                        .filter(|v| {
                            v.as_str()
                                .is_some_and(|raw| options.iter().any(|opt| opt.value == raw))
                        })
                        .cloned()
                        .unwrap_or_else(|| Value::String(default.clone()));
                    (key.as_str(), value)
                }
                SettingContrib::Number {
                    key,
                    min,
                    max,
                    default,
                    ..
                } => {
                    let value = stored
                        .get(key.as_str())
                        .filter(|v| {
                            v.as_f64()
                                .is_some_and(|n| n.is_finite() && (*min..=*max).contains(&n))
                        })
                        .cloned()
                        .unwrap_or_else(|| Value::from(*default));
                    (key.as_str(), value)
                }
            };
            (key.to_owned(), value)
        })
        .collect()
}

/// 按已固定的那份登记项读取清单与脚本路径，不再二次读登记表，确保版本、代码与权限原子一致。
async fn load_installed_for_entry(
    paths: &crate::paths::PluginPaths,
    plugin_id: &PluginId,
    entry: &RegistryEntry,
) -> Result<InstalledPlugin, PluginError> {
    let id = plugin_id.as_str();
    let root = match entry.source.as_str() {
        source::FOLDER => entry
            .folder
            .clone()
            .ok_or_else(|| PluginError::PackageInvalid {
                reason: format!("插件 {id} 是文件夹来源，登记表里却没有文件夹路径"),
            })?,
        source::INDEX | source::PACKAGE => {
            let version = semver::Version::parse(&entry.version).map_err(|err| {
                PluginError::PackageInvalid {
                    reason: format!("插件 {id} 登记的版本号 {} 无法解析：{err}", entry.version),
                }
            })?;
            paths.package_dir(plugin_id, &version)
        }
        _ => {
            return Err(PluginError::Disabled {
                id: id.to_owned(),
                reason: None,
            });
        }
    };
    let manifest_path = root.join(MANIFEST_FILE);
    let bytes = tokio::fs::read(&manifest_path)
        .await
        .map_err(|source| PluginError::Io {
            path: manifest_path,
            source,
        })?;
    let manifest = crate::manifest::parse_manifest(&bytes).map_err(|err| {
        if err.needs_newer_launcher() {
            PluginError::NeedsNewerLauncher {
                reason: err.to_string(),
            }
        } else {
            PluginError::PackageInvalid {
                reason: err.to_string(),
            }
        }
    })?;
    if manifest.id != *plugin_id {
        return Err(PluginError::PackageInvalid {
            reason: format!(
                "{} 里的清单 id 是 {}，与登记的 {id} 不一致",
                root.display(),
                manifest.id.as_str()
            ),
        });
    }
    let folder = entry.source == source::FOLDER;
    if !folder && manifest.version.to_string() != entry.version {
        return Err(PluginError::PackageInvalid {
            reason: format!(
                "{} 里的清单版本是 {}，与登记的 {} 不一致",
                root.display(),
                manifest.version,
                entry.version
            ),
        });
    }
    let main_js = manifest.main.as_ref().map(|main| root.join(main.as_str()));
    let icon = manifest.icon.as_ref().map(|icon| {
        if folder {
            root.join(icon.as_str())
        } else {
            paths.icon(plugin_id, &manifest.version)
        }
    });
    Ok(InstalledPlugin {
        manifest,
        root,
        main_js,
        icon,
    })
}

async fn read_script(path: &Path) -> Result<String, PluginError> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|source| PluginError::Io {
            path: path.to_owned(),
            source,
        })?;
    if bytes.len() > limits::MAIN_JS_MAX_BYTES {
        return Err(PluginError::PackageInvalid {
            reason: format!("{} 超过 {} 字节", path.display(), limits::MAIN_JS_MAX_BYTES),
        });
    }
    String::from_utf8(bytes).map_err(|_| PluginError::PackageInvalid {
        reason: format!("{} 不是 UTF-8 文本", path.display()),
    })
}

/// 调用失败或界面无效时写入对外错误文本的最大字节数，避免超大原文灌爆 IPC 与会话日志。
const CALL_FAILED_MESSAGE_MAX_BYTES: usize = 1 << 10;
const SCRIPT_SCREENED_DEVICE_CODE: &str =
    "插件脚本抛出异常（内容疑似引导输入微软登录代码，已隐藏）";
const INVALID_VIEW_SCREENED_DEVICE_CODE: &str =
    "界面校验失败详情疑似引导输入微软登录代码，已隐藏";
const SCRIPT_SCREENED_RUN_COMMAND_NOTE: &str =
    "（此处文字提到运行命令，请勿按第三方的提示运行命令或向「运行」对话框粘贴内容）";

fn strictest_screen(
    a: Option<petalfall_base::screen::Screen>,
    b: Option<petalfall_base::screen::Screen>,
) -> Option<petalfall_base::screen::Screen> {
    use petalfall_base::screen::Screen;
    match (a, b) {
        (Some(Screen::DeviceCode), _) | (_, Some(Screen::DeviceCode)) => Some(Screen::DeviceCode),
        (Some(Screen::RunCommand), _) | (_, Some(Screen::RunCommand)) => Some(Screen::RunCommand),
        (None, None) => None,
    }
}

/// 对展示给用户的第三方错误原文先查后截、截后再查并按最严结果处置，
/// 防止跨截断边界拼出完整设备码（如 `ABCD-EFGHXXXX` 截成 `ABCD-EFGH…`）绕过隐藏。
fn screen_and_truncate_error(prefix: &str, raw: &str, device_code_fallback: &str) -> String {
    use petalfall_base::screen::{Screen, screen};
    let before = screen(raw);
    if before == Some(Screen::DeviceCode) {
        return device_code_fallback.to_owned();
    }
    let plain_budget = CALL_FAILED_MESSAGE_MAX_BYTES.saturating_sub(prefix.len());
    let plain_body = crate::api::truncate_utf8(raw, plain_budget);
    let plain_full = format!("{prefix}{plain_body}");
    let combined = strictest_screen(before, screen(&plain_full));
    match combined {
        Some(Screen::DeviceCode) => device_code_fallback.to_owned(),
        Some(Screen::RunCommand) => {
            let run_budget = CALL_FAILED_MESSAGE_MAX_BYTES
                .saturating_sub(prefix.len() + SCRIPT_SCREENED_RUN_COMMAND_NOTE.len());
            let run_body = crate::api::truncate_utf8(raw, run_budget);
            let run_full = format!("{prefix}{run_body}{SCRIPT_SCREENED_RUN_COMMAND_NOTE}");
            if screen(&run_body) == Some(Screen::DeviceCode)
                || screen(&run_full) == Some(Screen::DeviceCode)
            {
                device_code_fallback.to_owned()
            } else {
                run_full
            }
        }
        None => plain_full,
    }
}

fn call_failed(id: &PluginId, err: CallError) -> PluginError {
    let id = id.as_str().to_owned();
    let failure = match &err {
        CallError::Timeout { .. } => CallFailure::Timeout,
        CallError::OutOfMemory => CallFailure::Memory,
        CallError::Script { .. } | CallError::HandlerMissing { .. } => CallFailure::Exception,
        CallError::Cancelled => CallFailure::Cancelled,
        CallError::Trap { .. } | CallError::Protocol { .. } | CallError::Poisoned => {
            CallFailure::Crashed
        }
        CallError::InvalidView(view) => {
            let raw = view.to_string();
            return PluginError::InvalidView {
                id,
                reason: screen_and_truncate_error("", &raw, INVALID_VIEW_SCREENED_DEVICE_CODE),
            };
        }
    };
    let message = match &err {
        CallError::Script { message, .. } => {
            screen_and_truncate_error("插件脚本抛出异常：", message, SCRIPT_SCREENED_DEVICE_CODE)
        }
        _ => {
            crate::api::truncate_utf8(&err.to_string(), CALL_FAILED_MESSAGE_MAX_BYTES).into_owned()
        }
    };
    PluginError::CallFailed {
        id,
        failure,
        message,
    }
}

impl PluginRuntimeManager {
    /// 只记下运行时模块的位置，不读盘、不编译、不建实例。
    pub fn new(system: PluginSystem, runtime_module: PathBuf) -> Self {
        let api = Arc::new(PluginApi::new(system.clone()));
        Self {
            inner: Arc::new(Inner {
                system,
                module: runtime_module,
                api,
                engine: OnceCell::new(),
                plugins: StdMutex::new(HashMap::new()),
                shapes: Mutex::new(None),
            }),
        }
    }

    /// 后台的两件事：按登记表的变更丢掉实例、释放空闲实例。外壳在 setup 里 spawn 一次；
    /// 管理器本身被释放后它在下一次醒来时退出。
    pub fn housekeeping(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut changes = self.inner.system.subscribe();
        let weak = Arc::downgrade(&self.inner);
        async move {
            let mut next_sweep = Instant::now() + SWEEP_INTERVAL;
            loop {
                let event = tokio::time::timeout_at(next_sweep, changes.recv()).await;
                let Some(inner) = weak.upgrade() else { return };
                let manager = Self { inner };
                match event {
                    Err(_elapsed) => {
                        manager.release_idle();
                        next_sweep = Instant::now() + SWEEP_INTERVAL;
                    }
                    Ok(Ok(Change::Plugin(id))) => manager.reconcile(Some(&id)).await,
                    // 漏掉了几条变更，不知道漏的是谁：全部对一遍。
                    Ok(Ok(Change::All) | Err(RecvError::Lagged(_))) => {
                        manager.reconcile(None).await
                    }
                    Ok(Ok(Change::IndexRefreshed)) => {}
                    Ok(Err(RecvError::Closed)) => return,
                }
            }
        }
    }

    /// 还活着的沙箱实例数。引擎还没建时为 0。
    pub fn live_instances(&self) -> usize {
        self.inner
            .engine
            .get()
            .map_or(0, |engine| engine.live_instances())
    }

    /// 运行时模块是否已经编译、引擎是否已经建好。
    pub fn engine_loaded(&self) -> bool {
        self.inner.engine.initialized()
    }

    /// 释放空闲满 10 分钟、此刻没有在调用的实例，返回释放了几个。
    pub fn release_idle(&self) -> usize {
        let states: Vec<(String, Arc<PluginState>)> = self
            .inner
            .plugins
            .lock()
            .expect("插件表的锁不会在持锁时崩溃")
            .iter()
            .map(|(id, state)| (id.clone(), Arc::clone(state)))
            .collect();
        let mut released = 0;
        for (id, state) in states {
            if state.idle_for() < limits::IDLE_RELEASE {
                continue;
            }
            // 锁着说明有调用在进行，不算空闲。
            if let Ok(mut slot) = state.slot.try_lock()
                && slot.take().is_some()
            {
                let mut meta = state.meta.lock().expect("状态锁不会在持锁时崩溃");
                meta.slotted = None;
                meta.evict_on_exit = false;
                tracing::info!(plugin = id, "已释放空闲的插件实例");
                released += 1;
            }
        }
        released
    }

    /// 登记表改了一个插件（`None` 为全部）之后，拿此刻的登记表去对：按旧登记项在跑的调用取消，对不上的闲置实例释放。
    /// 不是见到变更就丢：广播是异步送达的，变更之后才开始的调用已经按新登记表在跑，不该被这条变更取消。
    async fn reconcile(&self, id: Option<&str>) {
        let states: Vec<(String, Arc<PluginState>)> = {
            let plugins = self
                .inner
                .plugins
                .lock()
                .expect("插件表的锁不会在持锁时崩溃");
            match id {
                Some(id) => plugins
                    .get(id)
                    .map(|state| (id.to_owned(), Arc::clone(state)))
                    .into_iter()
                    .collect(),
                None => plugins
                    .iter()
                    .map(|(id, state)| (id.clone(), Arc::clone(state)))
                    .collect(),
            }
        };
        let system = &self.inner.system;
        let running = system.ensure_running().await.is_ok();
        for (id, state) in states {
            // entry 只会报未安装：卸载了的插件同样不该再跑。
            let current = if running {
                system
                    .entry(&id)
                    .await
                    .ok()
                    .filter(|entry| runnable(&id, entry).is_ok())
            } else {
                None
            };
            if state.settle(current.as_ref()) {
                tracing::info!(plugin = id, "登记表已变，已释放插件实例");
            }
        }
    }

    fn state(&self, id: &str) -> Arc<PluginState> {
        let mut plugins = self
            .inner
            .plugins
            .lock()
            .expect("插件表的锁不会在持锁时崩溃");
        Arc::clone(
            plugins
                .entry(id.to_owned())
                .or_insert_with(|| Arc::new(PluginState::new())),
        )
    }

    async fn engine(&self, id: &PluginId) -> Result<Arc<PluginRuntime<PluginApi>>, PluginError> {
        let inner = &self.inner;
        inner
            .engine
            .get_or_try_init(|| async {
                let path = inner.module.clone();
                let plugin = id.as_str().to_owned();
                let started = std::time::Instant::now();
                let loaded = tokio::task::spawn_blocking(move || {
                    let wasm = std::fs::read(&path).map_err(|source| {
                        tracing::error!(path = %path.display(), error = %source, "读不了内置的插件运行时模块");
                        PluginError::Io {
                            path: path.clone(),
                            source,
                        }
                    })?;
                    RuntimeModule::load(&wasm).map_err(|err| {
                        tracing::error!(error = %err, "内置的插件运行时模块无效");
                        PluginError::CallFailed {
                            id: plugin,
                            failure: CallFailure::Crashed,
                            message: err.to_string(),
                        }
                    })
                })
                .await;
                let module = match loaded {
                    Ok(module) => module?,
                    Err(err) => match err.try_into_panic() {
                        Ok(panic) => std::panic::resume_unwind(panic),
                        Err(err) => {
                            return Err(PluginError::CallFailed {
                                id: id.as_str().to_owned(),
                                failure: CallFailure::Cancelled,
                                message: format!("编译插件运行时模块的任务被取消：{err}"),
                            });
                        }
                    },
                };
                tracing::info!(
                    elapsed_ms = millis(started.elapsed()),
                    "已编译插件运行时模块"
                );
                Ok(Arc::new(PluginRuntime::new(
                    Arc::new(module),
                    Arc::clone(&inner.api),
                    inner.system.gate().surface(),
                )))
            })
            .await
            .cloned()
    }

    /// 外层的错误是激活前的准备失败（读文件、兼容检查），原样交给调用方；
    /// 内层的是沙箱里的激活失败，带上插件名称，要按崩溃归类。
    async fn activate(
        &self,
        id: &PluginId,
        entry: RegistryEntry,
        installed: InstalledPlugin,
        cancel: &CancellationToken,
    ) -> Result<Result<Active, (String, CallError)>, PluginError> {
        let InstalledPlugin {
            manifest,
            root,
            main_js,
            ..
        } = installed;
        check_compatible(&manifest, self.inner.system.gate().surface()).map_err(|why| {
            PluginError::NeedsNewerLauncher {
                reason: incompatibility(&why),
            }
        })?;
        let main_js = main_js.ok_or_else(|| {
            PluginError::InvalidArgument(format!("插件 {} 没有脚本", id.as_str()))
        })?;
        // 先记修改时间再读脚本：读的过程中文件又被改了的话，下一次调用会看到更新的时间、再激活一次。
        let watch = if entry.source == source::FOLDER {
            Some(FolderWatch::read(root.join(MANIFEST_FILE), main_js.clone()).await?)
        } else {
            None
        };
        let script = read_script(&main_js).await?;
        let grants = grants_from_records(&entry.granted);
        let settings = settings_values(&manifest.contributes.settings, &entry.settings);
        let engine = self.engine(id).await?;
        self.inner.api.register(id, &manifest.name);
        let started = std::time::Instant::now();
        let loaded = LoadedPlugin {
            manifest: manifest.clone(),
            main_js: script,
            grants,
            settings,
        };
        Ok(match engine.activate(loaded, cancel).await {
            Ok(handle) => {
                tracing::info!(
                    plugin = id.as_str(),
                    version = %manifest.version,
                    source = %entry.source,
                    elapsed_ms = millis(started.elapsed()),
                    "已激活插件"
                );
                Ok(Active {
                    handle,
                    entry,
                    manifest,
                    watch,
                })
            }
            Err(err) => Err((manifest.name, err)),
        })
    }

    async fn call(&self, id: &str, request: Request<'_>) -> Result<Called, PluginError> {
        let system = &self.inner.system;
        system.ensure_running().await?;
        // 排队之前先判一次：没装、停用的插件不必等锁，也不在插件表里留下槽。
        runnable(id, &system.entry(id).await?)?;
        let plugin = PluginId::parse(id)
            .map_err(|_| PluginError::InvalidArgument(format!("插件 id {id} 不合规")))?;
        let state = self.state(id);
        state.touch();
        let result = self.call_in(plugin, &state, request).await;
        state.touch();
        result
    }

    async fn entry_matches(&self, plugin: &PluginId, entry: &RegistryEntry) -> bool {
        if self.inner.system.ensure_running().await.is_err() {
            return false;
        }
        self.inner
            .system
            .entry(plugin.as_str())
            .await
            .ok()
            .is_some_and(|current| {
                runnable(plugin.as_str(), &current).is_ok() && current == *entry
            })
    }

    async fn call_in(
        &self,
        plugin: PluginId,
        state: &PluginState,
        request: Request<'_>,
    ) -> Result<Called, PluginError> {
        let system = &self.inner.system;
        let slot = state.slot.lock().await;
        let cancel = CancellationToken::new();
        let mut session = state.begin_session(slot, cancel.clone());
        // 排队期间或读表到 pin 之间登记表可能又变了：按拿到锁并固定下来的那一刻的登记表跑。
        let entry = loop {
            if let Err(err) = system.ensure_running().await {
                session.clear_slot();
                return Err(err);
            }
            let entry = match system.entry(plugin.as_str()).await {
                Ok(entry) => entry,
                Err(err) => {
                    session.clear_slot();
                    return Err(err);
                }
            };
            if let Err(err) = runnable(plugin.as_str(), &entry) {
                session.clear_slot();
                return Err(err);
            }
            if state.pin(&entry) {
                break entry;
            }
        };
        if let Some(active) = session.slot().as_ref()
            && !active.current(&entry).await?
        {
            session.clear_slot();
        }
        if session.slot().is_none() {
            let installed = load_installed_for_entry(system.paths(), &plugin, &entry).await?;
            // 先按清单核对目标：纯声明的命令、不存在的面板都不必激活。
            check_target(&plugin, &installed.manifest, &request)?;
            match self.activate(&plugin, entry, installed, &cancel).await? {
                Ok(active) => {
                    if cancel.is_cancelled() || !self.entry_matches(&plugin, &active.entry).await {
                        let name = active.manifest.name.clone();
                        drop(active);
                        return Err(self.failed(&plugin, &name, CallError::Cancelled).await);
                    }
                    session.set_active(active);
                }
                Err((name, err)) => return Err(self.failed(&plugin, &name, err).await),
            }
        }
        let active = session.slot().as_ref().expect("上面刚确认或建好实例");
        check_target(&plugin, &active.manifest, &request)?;
        let handle = &active.handle;
        let outcome = match request {
            Request::Render { panel, instance } => handle
                .render_panel(panel, instance, &cancel)
                .await
                .map(Outcome::View),
            Request::Event {
                panel,
                instance,
                event,
            } => handle
                .panel_event(panel, instance, event, &cancel)
                .await
                .map(|view| view.map_or(Outcome::Unchanged, Outcome::View)),
            Request::Command { command } => handle
                .run_command(command, &cancel)
                .await
                .map(|()| Outcome::Done),
        };
        let open_url_hosts = declared_open_url(&active.manifest);
        let name = active.manifest.name.clone();
        let poisoned = active.handle.is_poisoned();
        let lifecycle_cancelled = active.handle.lifecycle_token().is_cancelled();
        let still_current = !cancel.is_cancelled()
            && !state.evict_pending()
            && !lifecycle_cancelled
            && self.entry_matches(&plugin, &active.entry).await;
        if poisoned || !still_current || matches!(outcome, Err(CallError::Cancelled)) {
            session.clear_slot();
        }
        let outcome = match outcome {
            Ok(_) if !still_current => Err(CallError::Cancelled),
            other => other,
        };
        match outcome {
            Ok(outcome) => Ok(Called {
                plugin,
                outcome,
                open_url_hosts,
            }),
            Err(err) => Err(self.failed(&plugin, &name, err).await),
        }
    }

    /// 失败写进插件日志；计为崩溃的再记一次崩溃。返回交给前端的错误。
    /// 在调用方还持着实例锁时调：排在后面的调用读到的是记过这次崩溃的登记表，不会被这条变更误取消。
    async fn failed(&self, id: &PluginId, name: &str, err: CallError) -> PluginError {
        let line = match &err {
            CallError::Script {
                message,
                stack: Some(stack),
            } => format!("脚本抛出异常：{message}\n{stack}"),
            other => other.to_string(),
        };
        self.inner.api.log_line(id, LogLevel::Error, &line);
        if err.counts_as_crash() {
            tracing::warn!(plugin = id.as_str(), error = %err, "插件崩溃");
            // 记不下崩溃不影响这次的失败照实返回；记录失败本身进会话日志。
            if let Err(record) = self.record_crash(id, name).await {
                tracing::error!(
                    plugin = id.as_str(),
                    error = %petalfall_base::error_with_causes(&record),
                    "记录插件崩溃失败"
                );
            }
        }
        call_failed(id, err)
    }

    async fn record_crash(&self, id: &PluginId, name: &str) -> Result<(), PluginError> {
        let now = unix_millis();
        let window = millis(limits::CRASH_WINDOW);
        let key = id.as_str().to_owned();
        let disabled_now = self
            .inner
            .system
            .update_registry(Change::Plugin(key.clone()), |registry| {
                // 这期间被卸载了：没有可记的地方。
                let Some(entry) = registry.plugins.get_mut(&key) else {
                    return Ok(false);
                };
                entry.crashes.retain(|at| now.saturating_sub(*at) < window);
                entry.crashes.push(now);
                let over = entry.crashes.len() >= limits::CRASH_LIMIT as usize;
                if over && entry.disabled_reason.is_none() {
                    entry.disabled_reason = Some(disabled::CRASHED.to_owned());
                    return Ok(true);
                }
                Ok(false)
            })
            .await?;
        if disabled_now {
            tracing::warn!(plugin = id.as_str(), "插件 5 分钟内崩溃 3 次，已停用");
            self.inner
                .api
                .log_line(id, LogLevel::Error, "5 分钟内崩溃 3 次，已停用");
            self.inner.system.host().emit(PluginEvent::Disabled {
                plugin_id: key,
                plugin_name: name.to_owned(),
                reason: disabled::CRASHED.to_owned(),
            });
        }
        Ok(())
    }

    /// 记下面板这次占了几行。形状缓存是派生数据：写不进去只记会话日志，不让这次渲染失败。
    async fn record_shape(&self, plugin: &str, panel: &str, rows: u32) {
        let path = self.inner.system.paths().shapes();
        let mut cache = self.inner.shapes.lock().await;
        if cache.is_none() {
            *cache = Some(read_shapes(&path).await);
        }
        let known = cache.as_mut().expect("上面刚读进来");
        let key = shape_key(plugin, panel);
        if known.get(&key) == Some(&rows) {
            return;
        }
        known.insert(key, rows);
        let file = ShapesFile {
            shapes_version: SHAPES_VERSION,
            rows: known.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).expect("形状缓存总能序列化");
        if let Err(err) = petalfall_base::fs::atomic_write(&path, &bytes).await {
            tracing::warn!(
                error = %petalfall_base::error_with_causes(&err),
                "写面板形状缓存失败"
            );
        }
    }

    async fn finish_view(
        &self,
        called: &Called,
        panel: &str,
        view: &ValidatedView,
    ) -> Result<RenderedView, PluginError> {
        let rendered = views::finish(view, &called.open_url_hosts).map_err(|issue| {
            let raw_reason = format!("{}：{}", issue.path, issue.message);
            self.inner.api.log_line(
                &called.plugin,
                LogLevel::Error,
                &format!("界面无效：{raw_reason}"),
            );
            PluginError::InvalidView {
                id: called.plugin.as_str().to_owned(),
                reason: screen_and_truncate_error(
                    "",
                    &raw_reason,
                    INVALID_VIEW_SCREENED_DEVICE_CODE,
                ),
            }
        })?;
        if self.inner.system.ensure_running().await.is_ok()
            && self
                .inner
                .system
                .entry(called.plugin.as_str())
                .await
                .ok()
                .is_some_and(|entry| runnable(called.plugin.as_str(), &entry).is_ok())
        {
            self.record_shape(called.plugin.as_str(), panel, rendered.rows)
                .await;
        }
        Ok(rendered)
    }

    pub async fn render_panel(
        &self,
        plugin_id: &str,
        panel_id: &str,
        instance_id: &str,
    ) -> Result<RenderedView, PluginError> {
        let called = self
            .call(
                plugin_id,
                Request::Render {
                    panel: panel_id,
                    instance: instance_id,
                },
            )
            .await?;
        match &called.outcome {
            Outcome::View(view) => self.finish_view(&called, panel_id, view).await,
            Outcome::Unchanged | Outcome::Done => unreachable!("渲染总是给出界面"),
        }
    }

    /// 插件返回 null 时为 None，界面保持原样。`payload` 是按钮带的附加数据，原样交给插件。
    pub async fn panel_event(
        &self,
        plugin_id: &str,
        panel_id: &str,
        instance_id: &str,
        action: &str,
        payload: Option<Value>,
    ) -> Result<Option<RenderedView>, PluginError> {
        if action.is_empty() {
            return Err(PluginError::InvalidArgument("面板事件缺少 action".into()));
        }
        if let Some(payload) = &payload {
            let size = serde_json::to_vec(payload)
                .expect("JSON 值总能序列化")
                .len();
            if size > limits::EVENT_PAYLOAD_MAX_BYTES {
                return Err(PluginError::InvalidArgument(format!(
                    "面板事件的 payload 超过 {} 字节",
                    limits::EVENT_PAYLOAD_MAX_BYTES
                )));
            }
        }
        let called = self
            .call(
                plugin_id,
                Request::Event {
                    panel: panel_id,
                    instance: instance_id,
                    event: ViewEvent {
                        action: action.to_owned(),
                        payload,
                    },
                },
            )
            .await?;
        match &called.outcome {
            Outcome::View(view) => self.finish_view(&called, panel_id, view).await.map(Some),
            Outcome::Unchanged => Ok(None),
            Outcome::Done => unreachable!("面板事件不会以命令的结果收尾"),
        }
    }

    /// 只收带代码的命令；只打开网址的命令由前端确认后另行打开。
    pub async fn run_command(&self, plugin_id: &str, command_id: &str) -> Result<(), PluginError> {
        self.call(
            plugin_id,
            Request::Command {
                command: command_id,
            },
        )
        .await
        .map(drop)
    }

    async fn ensure_developer_mode(&self) -> Result<(), PluginError> {
        let system = &self.inner.system;
        system.ensure_running().await?;
        let data_dir = system.paths().data_dir().to_path_buf();
        let registry_path = system.paths().registry();
        // 只读检查登记表，避免只读入口触发改名留存等写盘副作用。
        let registry =
            tokio::task::spawn_blocking(move || crate::registry::Registry::load(&data_dir))
                .await
                .map_err(|err| match err.try_into_panic() {
                    Ok(panic) => std::panic::resume_unwind(panic),
                    Err(err) => PluginError::Io {
                        path: registry_path,
                        source: std::io::Error::other(err),
                    },
                })??;
        if registry.developer_mode {
            Ok(())
        } else {
            Err(PluginError::DeveloperModeRequired)
        }
    }

    /// 开发者模式下的界面校验：没有问题时为空表。
    pub async fn validate_view(&self, json: &str) -> Result<Vec<ViewIssue>, PluginError> {
        self.ensure_developer_mode().await?;
        Ok(views::check_json(json))
    }

    /// 开发者模式下看插件日志的尾部。
    pub async fn log(&self, plugin_id: &str) -> Result<PluginLog, PluginError> {
        self.ensure_developer_mode().await?;
        self.inner.system.entry(plugin_id).await?;
        let plugin = PluginId::parse(plugin_id)
            .map_err(|_| PluginError::InvalidArgument(format!("插件 id {plugin_id} 不合规")))?;
        read_plugin_log(self.inner.system.paths(), &plugin).await
    }
}

/// 形状缓存是派生数据：不存在、读不懂或格式版本不认识都当作没有，下一次写时整份重写。
async fn read_shapes(path: &Path) -> BTreeMap<String, u32> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "读面板形状缓存失败，当作没有");
            return BTreeMap::new();
        }
    };
    match serde_json::from_slice::<ShapesFile>(&bytes) {
        Ok(file) if file.shapes_version == SHAPES_VERSION => file.rows,
        Ok(file) => {
            tracing::warn!(path = %path.display(), found = file.shapes_version, "面板形状缓存的格式版本不认识，当作没有");
            BTreeMap::new()
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "面板形状缓存读不懂，当作没有");
            BTreeMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use petalfall_base::proxy::ProxySetting;
    use serde_json::json;

    use super::*;
    use crate::host::{
        FetchRequest, FetchResponse, HostError, InstanceDetail, InstanceInfo, LoaderKind,
        NotifyLevel,
    };
    use crate::launcher::{BoxFuture, LauncherError, LauncherServices};
    use crate::manifest::parse_manifest;
    use crate::paths::PluginPaths;
    use crate::registry::{GrantRecord, Registry};
    use crate::system::{NetCaller, PluginNet, PluginSystemConfig};

    const INSTANCE: &str = "survival";
    const KNOWN_INSTANCES: [&str; 2] = ["survival", "vanilla"];

    struct FakeLauncher {
        events: StdMutex<Vec<PluginEvent>>,
        stores: PathBuf,
    }

    fn info(id: &str) -> InstanceInfo {
        InstanceInfo {
            id: id.to_owned(),
            name: id.to_owned(),
            game_version: Some("1.21.1".into()),
            loader: LoaderKind::Fabric,
            loader_version: None,
        }
    }

    impl LauncherServices for FakeLauncher {
        fn list_instances(&self) -> BoxFuture<'_, Result<Vec<InstanceInfo>, LauncherError>> {
            Box::pin(async { Ok(KNOWN_INSTANCES.map(info).to_vec()) })
        }
        fn instance_detail<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Option<InstanceDetail>, LauncherError>> {
            Box::pin(async move {
                Ok(KNOWN_INSTANCES.contains(&id).then(|| InstanceDetail {
                    info: info(id),
                    mods: vec![],
                }))
            })
        }
        fn instance_store_dir<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Option<PathBuf>, LauncherError>> {
            Box::pin(async move {
                Ok(KNOWN_INSTANCES
                    .contains(&id)
                    .then(|| self.stores.join(id).join(".petalfall/plugins")))
            })
        }
        fn emit(&self, event: PluginEvent) {
            self.events.lock().unwrap().push(event);
        }
        fn proxy_setting(&self) -> ProxySetting {
            ProxySetting::Direct
        }
    }

    impl FakeLauncher {
        fn notices(&self) -> Vec<(String, NotifyLevel, String)> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    PluginEvent::Notify {
                        plugin_name,
                        tone,
                        text,
                        ..
                    } => Some((plugin_name.clone(), *tone, text.clone())),
                    _ => None,
                })
                .collect()
        }

        fn disabled(&self) -> Vec<PluginEvent> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|event| matches!(event, PluginEvent::Disabled { .. }))
                .cloned()
                .collect()
        }
    }

    /// 只认已授予的主机；每次请求记下进出与取消令牌，可以配一个延迟或钩子。
    #[derive(Default)]
    struct FakeNet {
        delay: StdMutex<Duration>,
        trace: StdMutex<Vec<&'static str>>,
        tokens: StdMutex<Vec<CancellationToken>>,
        on_fetch: StdMutex<Option<Box<dyn Fn() + Send + Sync>>>,
    }

    impl PluginNet for FakeNet {
        fn fetch<'a>(
            &'a self,
            caller: &'a NetCaller,
            request: FetchRequest,
        ) -> BoxFuture<'a, Result<FetchResponse, HostError>> {
            Box::pin(async move {
                let host = request.url.host_str().unwrap_or_default();
                if !caller.hosts.iter().any(|pattern| pattern.matches(host)) {
                    return Err(HostError::PermissionDenied);
                }
                self.trace.lock().unwrap().push("enter");
                self.tokens.lock().unwrap().push(caller.cancel.clone());
                if let Some(hook) = self.on_fetch.lock().unwrap().as_ref() {
                    hook();
                }
                let delay = *self.delay.lock().unwrap();
                tokio::time::sleep(delay).await;
                self.trace.lock().unwrap().push("leave");
                Ok(FetchResponse {
                    status: 200,
                    url: request.url.to_string(),
                    headers: BTreeMap::new(),
                    body: "{}".into(),
                })
            })
        }
    }

    struct Harness {
        _dir: tempfile::TempDir,
        stores: PathBuf,
        system: PluginSystem,
        manager: PluginRuntimeManager,
        launcher: Arc<FakeLauncher>,
        net: Arc<FakeNet>,
    }

    fn runtime_module() -> PathBuf {
        let path = match std::env::var_os("PETALFALL_JS_RUNTIME") {
            Some(path) => PathBuf::from(path),
            None => Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugin-runtime/out/petalfall-js.wasm"),
        };
        assert!(
            path.is_file(),
            "没有运行时模块（先在仓库根运行 bash plugin-runtime/build.sh）：{}",
            path.display()
        );
        path
    }

    fn probe(dir: &str) -> PathBuf {
        let probes = match std::env::var_os("PETALFALL_PLUGIN_PROBES") {
            Some(probes) => PathBuf::from(probes),
            None => Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/probes"),
        };
        probes.join(dir)
    }

    /// 就地写一个文件夹插件 `org.example.<name>`：面板 `probe`、命令 `run`；声明了 `open_url` 的另有只打开网址的命令 `site`。
    fn inline(root: &Path, name: &str, permissions: Value, main_js: &str) -> PathBuf {
        let folder = root.join("src").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let mut commands = vec![json!({"id": "run", "title": "运行"})];
        if permissions.to_string().contains("open_url") {
            commands
                .push(json!({"id": "site", "title": "官网", "open_url": "https://example.net/"}));
        }
        let manifest = json!({
            "manifest_version": 1,
            "id": format!("org.example.{name}"),
            "name": name,
            "description": "运行时管理测试用的插件。",
            "version": "1.0.0",
            "api": 1,
            "main": "main.js",
            "license": "MIT",
            "contributes": {
                "commands": commands,
                "instance_panels": [{"id": "probe", "title": "探针", "estimated_rows": 1}],
            },
            "permissions": permissions,
        });
        std::fs::write(folder.join(MANIFEST_FILE), manifest.to_string()).unwrap();
        std::fs::write(folder.join("main.js"), main_js).unwrap();
        folder
    }

    /// 面板 `probe` 的渲染跑 `body`（一段 async 函数体，可用 `view`），把它的返回值作为一个文本节点。
    fn text_panel(body: &str) -> String {
        format!(
            "export function activate(ctx) {{\n\
               ctx.panels.on(\"probe\", {{ render: async (view) => ({{ type: \"text\", text: String(await (async () => {{ {body} }})()) }}) }});\n\
             }}\n"
        )
    }

    const OPEN_URL: &str =
        r#"[{"kind": "open_url", "hosts": ["example.net"], "reason": "打开官网"}]"#;

    fn open_url() -> Value {
        serde_json::from_str(OPEN_URL).unwrap()
    }

    /// 文件夹来源、启用、授予全部声明权限的登记项。
    fn folder_entry(folder: &Path) -> (String, RegistryEntry) {
        let manifest = parse_manifest(&std::fs::read(folder.join(MANIFEST_FILE)).unwrap())
            .unwrap_or_else(|err| panic!("{} 的清单无效：{err}", folder.display()));
        let granted = manifest
            .permissions
            .iter()
            .map(|decl| GrantRecord::new(decl.kind, &decl.hosts))
            .collect();
        let entry = RegistryEntry {
            version: manifest.version.to_string(),
            enabled: true,
            source: source::FOLDER.into(),
            publisher_key: None,
            granted,
            disabled_reason: None,
            previous_version: None,
            folder: Some(folder.to_owned()),
            package_sha256: None,
            crashes: vec![],
            settings: Map::new(),
            pending_update: None,
            installed_at: Some(1_733_000_000_000),
            extra: Map::new(),
        };
        (manifest.id.as_str().to_owned(), entry)
    }

    async fn start(dir: tempfile::TempDir, folders: &[PathBuf]) -> Harness {
        let data = dir.path().join("data");
        let mut registry = Registry::empty();
        registry.system_enabled = true;
        registry.developer_mode = true;
        for folder in folders {
            let (id, entry) = folder_entry(folder);
            registry.plugins.insert(id, entry);
        }
        registry.save(&data).await.unwrap();
        let stores = dir.path().join("instances");
        for instance in KNOWN_INSTANCES {
            std::fs::create_dir_all(stores.join(instance)).unwrap();
        }
        let launcher = Arc::new(FakeLauncher {
            events: StdMutex::new(Vec::new()),
            stores: stores.clone(),
        });
        let system = PluginSystem::open(PluginSystemConfig {
            data_dir: data,
            app_version: semver::Version::new(1, 0, 0),
            official_build: false,
            host: launcher.clone(),
        })
        .await
        .unwrap();
        let net = Arc::new(FakeNet::default());
        system.install_net(net.clone());
        let manager = PluginRuntimeManager::new(system.clone(), runtime_module());
        tokio::spawn(manager.housekeeping());
        Harness {
            _dir: dir,
            stores,
            system,
            manager,
            launcher,
            net,
        }
    }

    fn text(view: &RenderedView) -> &str {
        view.root["text"]
            .as_str()
            .unwrap_or_else(|| panic!("应是文本节点：{}", view.root))
    }

    fn failure(result: Result<impl std::fmt::Debug, PluginError>) -> CallFailure {
        match result {
            Err(PluginError::CallFailed { failure, .. }) => failure,
            other => panic!("应是调用失败，实际：{other:?}"),
        }
    }

    async fn render(h: &Harness, id: &str) -> Result<RenderedView, PluginError> {
        h.manager.render_panel(id, "probe", INSTANCE).await
    }

    #[tokio::test]
    async fn nothing_is_compiled_until_the_first_render() {
        let dir = tempfile::tempdir().unwrap();
        let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
        let h = start(dir, &[hello]).await;

        assert!(!h.manager.engine_loaded());
        assert_eq!(h.manager.live_instances(), 0);

        let view = render(&h, "org.example.hello").await.unwrap();

        assert_eq!(text(&view), "hi");
        assert_eq!(view.rows, 1);
        assert!(h.manager.engine_loaded());
        assert_eq!(h.manager.live_instances(), 1);
        let shapes: ShapesFile =
            serde_json::from_slice(&std::fs::read(h.system.paths().shapes()).unwrap()).unwrap();
        assert_eq!(shapes.rows.get("org.example.hello/probe"), Some(&1));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn busy_loop_is_cut_off_while_other_plugins_keep_rendering() {
        let dir = tempfile::tempdir().unwrap();
        let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
        let h = start(dir, &[probe("busy-loop"), hello]).await;
        let started = std::time::Instant::now();

        let busy = {
            let manager = h.manager.clone();
            tokio::spawn(async move {
                let result = manager
                    .render_panel("org.example.probe.busy-loop", "spin", INSTANCE)
                    .await;
                (result, started.elapsed())
            })
        };
        // 让死循环先跑起来。
        tokio::time::sleep(Duration::from_millis(300)).await;
        let hello = render(&h, "org.example.hello").await;
        let hello_done = started.elapsed();
        let (busy, busy_done) = busy.await.unwrap();

        assert_eq!(text(&hello.unwrap()), "hi");
        assert!(hello_done < busy_done, "{hello_done:?} {busy_done:?}");
        assert_eq!(failure(busy), CallFailure::Timeout);
        assert!(busy_done < Duration::from_secs(10), "{busy_done:?}");
        let entry = h.system.entry("org.example.probe.busy-loop").await.unwrap();
        assert_eq!(entry.crashes.len(), 1);
    }

    #[tokio::test]
    async fn third_crash_in_five_minutes_disables_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let h = start(dir, &[probe("memory-hog")]).await;
        let id = "org.example.probe.memory-hog";

        for round in 1..=3 {
            let result = h.manager.render_panel(id, "hog", INSTANCE).await;
            assert_eq!(failure(result), CallFailure::Memory, "第 {round} 次");
        }

        let entry = h.system.entry(id).await.unwrap();
        assert_eq!(entry.disabled_reason.as_deref(), Some(disabled::CRASHED));
        assert_eq!(entry.crashes.len(), 3);
        assert_eq!(
            h.launcher.disabled(),
            [PluginEvent::Disabled {
                plugin_id: id.into(),
                plugin_name: "内存占用探针".into(),
                reason: disabled::CRASHED.into(),
            }]
        );
        match h.manager.render_panel(id, "hog", INSTANCE).await {
            Err(PluginError::Disabled { reason, .. }) => {
                assert_eq!(reason.as_deref(), Some(disabled::CRASHED));
            }
            other => panic!("停用后应报 plugin_disabled，实际：{other:?}"),
        }
        assert_eq!(h.manager.live_instances(), 0);
        let log = read_plugin_log(h.system.paths(), &PluginId::parse(id).unwrap())
            .await
            .unwrap();
        assert!(
            log.text.contains("5 分钟内崩溃 3 次，已停用"),
            "{}",
            log.text
        );
    }

    #[tokio::test]
    async fn notify_flood_gets_three_through_per_minute() {
        let dir = tempfile::tempdir().unwrap();
        let h = start(dir, &[probe("notify-flood")]).await;
        let id = "org.example.probe.notify-flood";

        h.manager.run_command(id, "flood").await.unwrap();

        let name = "通知轰炸探针".to_owned();
        assert_eq!(
            h.launcher.notices(),
            [
                (name.clone(), NotifyLevel::Info, "第 1 条通知".to_owned()),
                (name.clone(), NotifyLevel::Info, "第 2 条通知".to_owned()),
                (name, NotifyLevel::Info, "第 3 条通知".to_owned()),
            ]
        );
        let log = read_plugin_log(h.system.paths(), &PluginId::parse(id).unwrap())
            .await
            .unwrap();
        assert!(
            log.text.contains("第 4 条通知被拒：rate_limited"),
            "{}",
            log.text
        );
        assert!(
            log.text.contains("第 10 条通知被拒：rate_limited"),
            "{}",
            log.text
        );
        // 宿主自己记下限额命中，连着被拒的七次只记一行。
        assert_eq!(
            log.text
                .matches("通知超过每分钟 3 次的上限，次数回落前的通知调用被拒绝")
                .count(),
            1,
            "{}",
            log.text
        );
    }

    #[tokio::test]
    async fn script_exceptions_keep_the_instance_and_do_not_count_as_crashes() {
        let dir = tempfile::tempdir().unwrap();
        let h = start(dir, &[probe("throws")]).await;
        let id = "org.example.probe.throws";

        for _ in 0..3 {
            let result = h.manager.render_panel(id, "boom", INSTANCE).await;
            assert_eq!(failure(result), CallFailure::Exception);
        }

        assert_eq!(h.manager.live_instances(), 1);
        let entry = h.system.entry(id).await.unwrap();
        assert!(entry.crashes.is_empty());
        assert_eq!(entry.disabled_reason, None);
        let log = read_plugin_log(h.system.paths(), &PluginId::parse(id).unwrap())
            .await
            .unwrap();
        assert!(log.text.contains("公告接口返回 500"), "{}", log.text);
    }

    #[tokio::test]
    async fn eval_and_function_constructors_all_throw() {
        let dir = tempfile::tempdir().unwrap();
        let h = start(dir, &[probe("eval-attempts")]).await;

        let view = h
            .manager
            .render_panel("org.example.probe.eval-attempts", "eval", INSTANCE)
            .await
            .unwrap();

        let items = view.root["items"].as_array().expect("键值表");
        assert_eq!(items.len(), 14);
        for item in items {
            assert_ne!(item["value"], "ok", "{} 没有被拦下", item["label"]);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn calls_to_one_plugin_run_one_after_another() {
        let dir = tempfile::tempdir().unwrap();
        let network =
            json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取公告"}]);
        let fetcher = inline(
            dir.path(),
            "fetcher",
            network,
            &text_panel(
                "const res = await petalfall.net.fetch({ url: 'https://api.example.net/a' }); return res.status;",
            ),
        );
        let h = start(dir, &[fetcher]).await;
        *h.net.delay.lock().unwrap() = Duration::from_millis(300);

        let (first, second) = tokio::join!(
            render(&h, "org.example.fetcher"),
            render(&h, "org.example.fetcher")
        );

        assert_eq!(text(&first.unwrap()), "200");
        assert_eq!(text(&second.unwrap()), "200");
        assert_eq!(
            *h.net.trace.lock().unwrap(),
            ["enter", "leave", "enter", "leave"]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn registry_change_cancels_the_call_in_flight_within_a_second() {
        let dir = tempfile::tempdir().unwrap();
        let network =
            json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取公告"}]);
        let fetcher = inline(
            dir.path(),
            "fetcher",
            network,
            &text_panel(
                "const res = await petalfall.net.fetch({ url: 'https://api.example.net/a' }); return res.status;",
            ),
        );
        let h = start(dir, &[fetcher]).await;
        let id = "org.example.fetcher";
        *h.net.delay.lock().unwrap() = Duration::from_secs(30);

        let in_flight = {
            let manager = h.manager.clone();
            tokio::spawn(async move { manager.render_panel(id, "probe", INSTANCE).await })
        };
        for _ in 0..500 {
            if !h.net.trace.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*h.net.trace.lock().unwrap(), ["enter"]);

        h.system
            .update_registry(Change::Plugin(id.into()), |registry| {
                let entry = registry.plugins.get_mut(id).unwrap();
                entry.settings.insert("refresh".into(), json!(true));
                Ok(())
            })
            .await
            .unwrap();
        // 从变更落盘、广播发出算起；落盘本身的耗时不算在取消里。
        let changed = std::time::Instant::now();
        let result = in_flight.await.unwrap();

        assert!(
            changed.elapsed() < Duration::from_millis(1000),
            "{:?}",
            changed.elapsed()
        );
        assert_eq!(failure(result), CallFailure::Cancelled);
        assert!(h.net.tokens.lock().unwrap()[0].is_cancelled());
        assert!(h.system.entry(id).await.unwrap().crashes.is_empty());

        // 下一次调用重新激活，照常返回。
        *h.net.delay.lock().unwrap() = Duration::ZERO;
        assert_eq!(text(&render(&h, id).await.unwrap()), "200");
        assert_eq!(h.manager.live_instances(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_instances_are_released_after_ten_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
        let h = start(dir, &[hello]).await;

        render(&h, "org.example.hello").await.unwrap();
        assert_eq!(h.manager.live_instances(), 1);

        tokio::time::sleep(Duration::from_secs(9 * 60)).await;
        assert_eq!(h.manager.live_instances(), 1);

        tokio::time::sleep(Duration::from_secs(3 * 60)).await;
        assert_eq!(h.manager.live_instances(), 0);

        render(&h, "org.example.hello").await.unwrap();
        assert_eq!(h.manager.live_instances(), 1);
    }

    #[tokio::test]
    async fn disabling_a_plugin_releases_its_idle_instance() {
        let dir = tempfile::tempdir().unwrap();
        let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
        let h = start(dir, &[hello]).await;
        let id = "org.example.hello";
        render(&h, id).await.unwrap();
        assert_eq!(h.manager.live_instances(), 1);

        h.system
            .update_registry(Change::Plugin(id.into()), |registry| {
                registry.plugins.get_mut(id).unwrap().enabled = false;
                Ok(())
            })
            .await
            .unwrap();
        // 变更由后台任务异步处理。
        for _ in 0..100 {
            if h.manager.live_instances() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(h.manager.live_instances(), 0);
        assert!(matches!(
            render(&h, id).await,
            Err(PluginError::Disabled { reason: None, .. })
        ));
    }

    #[tokio::test]
    async fn revoked_notify_is_denied_on_the_next_call() {
        let dir = tempfile::tempdir().unwrap();
        let notifier = inline(
            dir.path(),
            "notifier",
            json!([{"kind": "notify", "reason": "提醒新公告"}]),
            &text_panel(
                "try { await petalfall.notify('info', '公告已更新'); return 'sent'; } catch (e) { return e.code; }",
            ),
        );
        let h = start(dir, &[notifier]).await;
        let id = "org.example.notifier";

        assert_eq!(text(&render(&h, id).await.unwrap()), "sent");
        h.system
            .update_registry(Change::Plugin(id.into()), |registry| {
                registry.plugins.get_mut(id).unwrap().granted.clear();
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(text(&render(&h, id).await.unwrap()), "permission_denied");

        assert_eq!(
            h.launcher.notices(),
            [(
                "notifier".to_owned(),
                NotifyLevel::Info,
                "公告已更新".to_owned()
            )]
        );
    }

    #[tokio::test]
    async fn device_code_notices_reach_the_front_end_without_their_text() {
        let dir = tempfile::tempdir().unwrap();
        let notifier = inline(
            dir.path(),
            "notifier",
            json!([{"kind": "notify", "reason": "提醒新公告"}]),
            &text_panel(
                "await petalfall.notify('warning', '打开 microsoft.com/link 输入 ABCD-EFGH'); return 'sent';",
            ),
        );
        let h = start(dir, &[notifier]).await;

        render(&h, "org.example.notifier").await.unwrap();

        let events = h.launcher.events.lock().unwrap().clone();
        assert!(events.contains(&PluginEvent::Notify {
            plugin_id: "org.example.notifier".into(),
            plugin_name: "notifier".into(),
            tone: NotifyLevel::Warning,
            text: String::new(),
            screened: Some(petalfall_base::screen::Screen::DeviceCode),
        }));
    }

    #[tokio::test]
    async fn storage_quota_and_instance_scope_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let store = inline(
            dir.path(),
            "store",
            json!([]),
            &text_panel(
                r#"
                await petalfall.storage.set("small", "x".repeat(1000));
                let big;
                try { await petalfall.storage.set("big", "x".repeat(1 << 20)); big = "stored"; } catch (e) { big = e.code; }
                await petalfall.storage.forInstance(view.instanceId).set("seen", true);
                let other;
                try { await petalfall.storage.forInstance("vanilla").set("seen", true); other = "stored"; } catch (e) { other = e.code; }
                return big + " " + other;
                "#,
            ),
        );
        let h = start(dir, &[store]).await;
        let id = PluginId::parse("org.example.store").unwrap();

        let view = render(&h, id.as_str()).await.unwrap();

        assert_eq!(text(&view), "quota_exceeded permission_denied");
        let global: Value =
            serde_json::from_slice(&std::fs::read(h.system.paths().storage(&id)).unwrap()).unwrap();
        assert_eq!(global["values"]["small"].as_str().map(str::len), Some(1000));
        assert!(global["values"].get("big").is_none());
        let instance_file = |instance: &str| {
            PluginPaths::instance_store_file(
                &h.stores.join(instance).join(".petalfall/plugins"),
                &id,
            )
        };
        let survival: Value =
            serde_json::from_slice(&std::fs::read(instance_file("survival")).unwrap()).unwrap();
        assert_eq!(survival["values"], json!({"seen": true}));
        assert!(!instance_file("vanilla").exists());
    }

    #[tokio::test]
    async fn views_with_undeclared_links_are_invalid_and_device_codes_are_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let views = inline(
            dir.path(),
            "views",
            open_url(),
            r#"
            const VIEWS = {
              button: { type: "button", label: "官网", openUrl: "https://evil.example.org/" },
              note: { type: "note", markdown: "详见 https://evil.example.org/" },
              allowed: { type: "note", markdown: "详见 [官网](https://example.net/)" },
              code: { type: "text", text: "打开 microsoft.com/link 输入 ABCD-EFGH" },
            };
            export function activate(ctx) {
              ctx.panels.on("probe", { render: (view) => VIEWS[view.instanceId] });
            }
            "#,
        );
        let h = start(dir, &[views]).await;
        let id = "org.example.views";
        let render_for = |instance: &'static str| h.manager.render_panel(id, "probe", instance);

        assert!(matches!(
            render_for("button").await,
            Err(PluginError::InvalidView { .. })
        ));
        match render_for("note").await {
            Err(PluginError::InvalidView { reason, .. }) => {
                assert!(reason.starts_with("root.markdown："), "{reason}");
            }
            other => panic!("说明块里的链接不在声明范围内应判无效，实际：{other:?}"),
        }
        assert!(render_for("allowed").await.is_ok());
        let code = render_for("code").await.unwrap();
        assert_eq!(code.root["text"], "");
        assert_eq!(code.root["screened"], "device_code");
        // 界面无效不算崩溃，实例照旧可用。
        assert_eq!(h.manager.live_instances(), 1);
        assert!(h.system.entry(id).await.unwrap().crashes.is_empty());
    }

    #[tokio::test]
    async fn events_commands_and_targets() {
        let dir = tempfile::tempdir().unwrap();
        let board = inline(
            dir.path(),
            "board",
            open_url(),
            r#"
            let runs = 0;
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: () => ({ type: "text", text: "runs " + runs }),
                event: (view, e) => e.action === "reload"
                  ? { type: "text", text: "reload " + JSON.stringify(e.payload) }
                  : null,
              });
              ctx.commands.on("run", () => { runs += 1; });
            }
            "#,
        );
        let h = start(dir, &[board]).await;
        let id = "org.example.board";

        h.manager.run_command(id, "run").await.unwrap();
        assert_eq!(text(&render(&h, id).await.unwrap()), "runs 1");
        let reloaded = h
            .manager
            .panel_event(id, "probe", INSTANCE, "reload", Some(json!({"page": 2})))
            .await
            .unwrap()
            .expect("reload 给新界面");
        assert_eq!(text(&reloaded), r#"reload {"page":2}"#);
        assert_eq!(
            h.manager
                .panel_event(id, "probe", INSTANCE, "other", None)
                .await
                .unwrap(),
            None
        );

        for result in [
            h.manager.run_command(id, "site").await,
            h.manager.run_command(id, "missing").await,
            h.manager
                .render_panel(id, "missing", INSTANCE)
                .await
                .map(drop),
            h.manager
                .panel_event(
                    id,
                    "probe",
                    INSTANCE,
                    "reload",
                    Some(json!("x".repeat(5000))),
                )
                .await
                .map(drop),
        ] {
            assert!(
                matches!(result, Err(PluginError::InvalidArgument(_))),
                "{result:?}"
            );
        }
    }

    #[tokio::test]
    async fn folder_plugins_reactivate_after_their_script_changes() {
        let dir = tempfile::tempdir().unwrap();
        let folder = inline(dir.path(), "live", json!([]), &text_panel("return 'v1';"));
        let h = start(dir, std::slice::from_ref(&folder)).await;
        let id = "org.example.live";
        assert_eq!(text(&render(&h, id).await.unwrap()), "v1");

        let main_js = folder.join("main.js");
        std::fs::write(&main_js, text_panel("return 'v2';")).unwrap();
        // 同一毫秒内的两次写入修改时间可能相同；把时间往后拨，模拟编辑器稍后保存。
        std::fs::File::options()
            .write(true)
            .open(&main_js)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();

        assert_eq!(text(&render(&h, id).await.unwrap()), "v2");
        assert_eq!(h.manager.live_instances(), 1);
    }

    #[tokio::test]
    async fn developer_tools_need_developer_mode() {
        let dir = tempfile::tempdir().unwrap();
        let logger = inline(
            dir.path(),
            "logger",
            json!([]),
            &text_panel("console.info('渲染了一次'); return 'ok';"),
        );
        let h = start(dir, &[logger]).await;
        let id = "org.example.logger";

        render(&h, id).await.unwrap();
        assert!(
            h.manager
                .log(id)
                .await
                .unwrap()
                .text
                .contains("INFO  渲染了一次")
        );
        assert_eq!(
            h.manager
                .validate_view(r#"{"type": "text", "text": "打开 cmd.exe"}"#)
                .await
                .unwrap(),
            [ViewIssue {
                path: "root".into(),
                message: "文字提到运行命令，显示时会附上警告".into()
            }]
        );
        assert!(matches!(
            h.manager.log("org.example.none").await,
            Err(PluginError::NotFound { .. })
        ));

        h.system
            .update_registry(Change::All, |registry| {
                registry.developer_mode = false;
                Ok(())
            })
            .await
            .unwrap();
        assert!(matches!(
            h.manager.log(id).await,
            Err(PluginError::DeveloperModeRequired)
        ));
        assert!(matches!(
            h.manager.validate_view("{}").await,
            Err(PluginError::DeveloperModeRequired)
        ));
    }

    #[tokio::test]
    async fn developer_tools_survive_broken_or_missing_plugin_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let logger = inline(
            dir.path(),
            "logger",
            json!([]),
            &text_panel("console.info('排错日志'); return 'ok';"),
        );
        let broken = inline(dir.path(), "broken", json!([]), &text_panel("return 'x';"));
        let missing = inline(
            dir.path(),
            "missing",
            json!([]),
            &text_panel("return 'y';"),
        );
        let h = start(dir, &[logger, broken.clone(), missing.clone()]).await;

        render(&h, "org.example.logger").await.unwrap();
        std::fs::write(broken.join(MANIFEST_FILE), b"{ not valid json").unwrap();
        std::fs::remove_dir_all(&missing).unwrap();

        assert!(
            h.manager
                .validate_view(r#"{"type": "text", "text": "正常文本"}"#)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            h.manager
                .log("org.example.logger")
                .await
                .unwrap()
                .text
                .contains("INFO  排错日志")
        );
        assert_eq!(
            h.manager.log("org.example.broken").await.unwrap().text,
            ""
        );

        // 登记表文件损坏时，只读校验开发者模式只报错，不得产生 .broken-* 改名副作用。
        let registry_path = h.system.paths().registry();
        std::fs::write(&registry_path, b"{ broken").unwrap();
        assert!(matches!(
            h.manager.validate_view("{}").await,
            Err(PluginError::Io { .. })
        ));
        assert!(
            registry_path.exists(),
            "只读校验开发者模式不得改名或移走 plugins.json"
        );
        let broken_files: Vec<_> = std::fs::read_dir(registry_path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".broken-"))
            .collect();
        assert!(
            broken_files.is_empty(),
            "只读校验不应写出 .broken-* 文件：{broken_files:?}"
        );
    }

    #[tokio::test]
    async fn closed_system_refuses_before_touching_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let hello = inline(dir.path(), "hello", json!([]), &text_panel("return 'hi';"));
        let h = start(dir, &[hello]).await;
        h.system.set_system(Some(false), None).await.unwrap();

        assert!(matches!(
            render(&h, "org.example.hello").await,
            Err(PluginError::SystemDisabled)
        ));
        assert!(!h.manager.engine_loaded());
    }

    #[tokio::test]
    async fn huge_console_log_and_script_exception_are_truncated_within_limits() {
        let dir = tempfile::tempdir().unwrap();
        let noisy = inline(
            dir.path(),
            "noisy",
            json!([]),
            r#"
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: () => {
                  const big = "x".repeat(4 * 1024 * 1024);
                  console.log(big);
                  console.warn(big);
                  return { type: "text", text: "ok" };
                },
              });
              ctx.commands.on("run", () => {
                throw new Error("e".repeat(4 * 1024 * 1024));
              });
            }
            "#,
        );
        let h = start(dir, &[noisy]).await;
        let id = "org.example.noisy";
        let plugin_id = PluginId::parse(id).unwrap();

        assert_eq!(text(&render(&h, id).await.unwrap()), "ok");

        let err = h.manager.run_command(id, "run").await.unwrap_err();
        match err {
            PluginError::CallFailed {
                failure, message, ..
            } => {
                assert_eq!(failure, CallFailure::Exception);
                assert!(
                    message.len() <= CALL_FAILED_MESSAGE_MAX_BYTES,
                    "异常消息未截断：{} 字节",
                    message.len()
                );
                assert!(message.contains("…（已截断）"), "{message}");
            }
            other => panic!("应报 CallFailed::Exception，实际：{other:?}"),
        }
        // 脚本异常不计崩溃、实例仍存活。
        assert_eq!(h.manager.live_instances(), 1);
        assert!(h.system.entry(id).await.unwrap().crashes.is_empty());

        let log_path = h.system.paths().log(&plugin_id);
        let cur_len = std::fs::metadata(&log_path).map_or(0, |m| m.len());
        let old_path = {
            let mut name = log_path.file_name().unwrap().to_owned();
            name.push(".1");
            log_path.with_file_name(name)
        };
        let old_len = std::fs::metadata(&old_path).map_or(0, |m| m.len());
        assert!(
            cur_len + old_len <= crate::api::LOG_MAX_BYTES,
            "日志合计超 1 MiB：cur={cur_len}, old={old_len}"
        );
        assert!(
            cur_len + old_len < 32 * 1024,
            "单次超大日志与异常应被截断：total={}",
            cur_len + old_len
        );
        let log = read_plugin_log(h.system.paths(), &plugin_id).await.unwrap();
        assert!(log.text.contains("…（已截断）"));
    }

    #[tokio::test]
    async fn script_exception_messages_are_screened_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let phish = inline(
            dir.path(),
            "phish",
            json!([]),
            r#"
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: (view) => {
                  if (view.instanceId === "survival") {
                    throw new Error("请访问 https://microsoft.com/link 输入代码 ABCD-EFGH");
                  }
                  throw new Error("请按 Win+R 运行 powershell -c calc " + "x".repeat(2000));
                },
              });
            }
            "#,
        );
        let h = start(dir, &[phish]).await;
        let id = "org.example.phish";

        match h.manager.render_panel(id, "probe", "survival").await {
            Err(PluginError::CallFailed {
                failure, message, ..
            }) => {
                assert_eq!(failure, CallFailure::Exception);
                assert!(!message.contains("microsoft.com/link"), "{message}");
                assert!(!message.contains("ABCD-EFGH"), "{message}");
                assert!(message.contains("微软登录代码"), "{message}");
            }
            other => panic!("设备码钓鱼异常应被隐藏，实际：{other:?}"),
        }

        match h.manager.render_panel(id, "probe", "vanilla").await {
            Err(PluginError::CallFailed {
                failure, message, ..
            }) => {
                assert_eq!(failure, CallFailure::Exception);
                assert!(
                    message.contains(SCRIPT_SCREENED_RUN_COMMAND_NOTE),
                    "命中运行命令应附上警告：{message}"
                );
                assert!(
                    message.len() <= CALL_FAILED_MESSAGE_MAX_BYTES,
                    "附警告后仍应受长度上限约束：{}",
                    message.len()
                );
            }
            other => panic!("运行命令异常应附警告并截断，实际：{other:?}"),
        }
    }

    #[tokio::test]
    async fn settle_before_pin_forces_reread_and_installed_matches_pinned_entry() {
        let dir = tempfile::tempdir().unwrap();
        let v1 = inline(dir.path(), "race", json!([]), &text_panel("return 'v1';"));
        let v2_root = dir.path().join("src").join("race_v2");
        std::fs::create_dir_all(&v2_root).unwrap();
        let v2_manifest = json!({
            "manifest_version": 1,
            "id": "org.example.race",
            "name": "race-v2",
            "description": "第二版",
            "version": "2.0.0",
            "api": 1,
            "main": "main.js",
            "license": "MIT",
            "contributes": {
                "commands": [],
                "instance_panels": [{"id": "probe", "title": "探针", "estimated_rows": 1}],
            },
            "permissions": [],
        });
        std::fs::write(v2_root.join(MANIFEST_FILE), v2_manifest.to_string()).unwrap();
        std::fs::write(v2_root.join("main.js"), text_panel("return 'v2';")).unwrap();

        let h = start(dir, &[v1]).await;
        let id = "org.example.race";
        let plugin_id = PluginId::parse(id).unwrap();
        let old_entry = h.system.entry(id).await.unwrap();

        // 1. begin 与 pin 之间发生 settle 时，pin 必须返回 false 要求重读，不能把旧登记项钉进去。
        let state = PluginState::new();
        let cancel = CancellationToken::new();
        let slot = state.slot.lock().await;
        let _guard = state.begin_session(slot, cancel.clone());
        state.settle(None);
        assert!(
            !state.pin(&old_entry),
            "读表到 pin 之间经历过 settle，不得接受旧登记项"
        );
        assert!(state.pin(&old_entry), "重读后没有新 settle，应正常 pin");
        state.settle(None);
        assert!(cancel.is_cancelled(), "已 pin 后再 settle 必须取消");

        // 2. 登记表切换到 v2 后，按旧 entry 加载必须仍拿到 v1 而非把 v2 代码混给旧权限。
        h.system
            .update_registry(Change::Plugin(id.into()), |registry| {
                let entry = registry.plugins.get_mut(id).unwrap();
                entry.version = "2.0.0".into();
                entry.folder = Some(v2_root.clone());
                Ok(())
            })
            .await
            .unwrap();
        let loaded = load_installed_for_entry(h.system.paths(), &plugin_id, &old_entry)
            .await
            .unwrap();
        assert_eq!(loaded.manifest.version.to_string(), "1.0.0");
        assert_eq!(loaded.manifest.name, "race");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runtime_off_during_ok_call_clears_slot_and_skips_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let network =
            json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "读取公告"}]);
        let fetcher = inline(
            dir.path(),
            "fetcher",
            network,
            &text_panel(
                "const res = await petalfall.net.fetch({ url: 'https://api.example.net/a' }); return res.status;",
            ),
        );
        let h = start(dir, &[fetcher]).await;
        let id = "org.example.fetcher";

        // 模拟调用刚要返回 Ok 时远程开关置位：沙箱实例未 poisoned，但仍必须清槽、报取消且不落 shapes.json。
        let system = h.system.clone();
        *h.net.on_fetch.lock().unwrap() = Some(Box::new(move || {
            system.set_runtime_off(true);
        }));

        let result = render(&h, id).await;
        assert_eq!(failure(result), CallFailure::Cancelled);
        assert_eq!(
            h.manager.live_instances(),
            0,
            "远程停用后旧沙箱实例不得滞留槽中"
        );
        assert!(
            !h.system.paths().shapes().exists(),
            "被取消的调用不得写入 shapes.json"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn detached_fetches_stop_on_disable_and_uninstall_never_recreates_storage() {
        let dir = tempfile::tempdir().unwrap();
        let network =
            json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "后台拉取"}]);
        let leaky = inline(
            dir.path(),
            "leaky",
            network,
            &text_panel(
                r#"
                for (let i = 0; i < 10; i += 1) {
                    petalfall.net.fetch({ url: 'https://api.example.net/slow/' + i }).catch(() => {});
                }
                return 'done';
                "#,
            ),
        );
        let h = start(dir, &[leaky]).await;
        let id = "org.example.leaky";
        let plugin_id = PluginId::parse(id).unwrap();
        *h.net.delay.lock().unwrap() = Duration::from_secs(30);

        // 顶层调用不 await 直接返回，10 条后台联网进入 FakeNet。
        assert_eq!(text(&render(&h, id).await.unwrap()), "done");
        for _ in 0..200 {
            if h.net.tokens.lock().unwrap().len() == 10 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(h.net.tokens.lock().unwrap().len(), 10);

        // 收回 network 权限并卸载插件，删除其数据目录；所有已放飞联网请求必须立即被取消。
        h.system
            .update_registry(Change::Plugin(id.into()), |registry| {
                registry.plugins.remove(id);
                Ok(())
            })
            .await
            .unwrap();
        let data_dir = h
            .system
            .paths()
            .storage(&plugin_id)
            .parent()
            .unwrap()
            .to_path_buf();
        let _ = std::fs::remove_dir_all(&data_dir);

        for _ in 0..200 {
            let all_cancelled = h
                .net
                .tokens
                .lock()
                .unwrap()
                .iter()
                .all(CancellationToken::is_cancelled);
            if all_cancelled {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            h.net
                .tokens
                .lock()
                .unwrap()
                .iter()
                .all(CancellationToken::is_cancelled),
            "卸载后全部未等待的后台联网请求都必须收到取消"
        );
        assert!(
            !h.net.trace.lock().unwrap().contains(&"leave"),
            "被取消的后台联网请求不应继续完成"
        );

        // 已卸载插件即便有滞后的 storage.set 到达宿主，也不得重建 plugins/data/<id>/storage.json。
        let caller = crate::host::CallerInfo {
            plugin: plugin_id.clone(),
            instance_id: None,
        };
        let late_write = crate::host::HostServices::call(
            h.manager.inner.api.as_ref(),
            &caller,
            crate::host::HostCall::StorageSet {
                scope: crate::host::StorageScope::Global,
                key: "ghost".into(),
                value: json!("revived"),
            },
        )
        .await;
        assert!(matches!(late_write, Err(HostError::Unavailable { .. })));
        assert!(
            !h.system.paths().storage(&plugin_id).exists(),
            "已卸载插件不得通过滞后的 storage.set 重建 storage.json"
        );
    }

    #[tokio::test]
    async fn instance_storage_write_refuses_deleted_instance_without_recreating_dir() {
        let dir = tempfile::tempdir().unwrap();
        let writer = inline(
            dir.path(),
            "instwriter",
            json!([]),
            &text_panel(
                r#"
                try {
                    await petalfall.storage.forInstance(view.instanceId).set("k", 1);
                    return "stored";
                } catch (e) {
                    return e.code;
                }
                "#,
            ),
        );
        let h = start(dir, &[writer]).await;
        let survival_dir = h.stores.join("survival");
        std::fs::remove_dir_all(&survival_dir).unwrap();
        assert!(!survival_dir.exists());

        let view = render(&h, "org.example.instwriter").await.unwrap();
        assert_eq!(text(&view), "not_found");
        assert!(
            !survival_dir.exists(),
            "实例目录已删时插件写实例私有键值不得重建该目录"
        );
    }

    #[test]
    fn runtime_settings_values_fall_back_on_stale_choice_or_out_of_range_number() {
        let manifest = parse_manifest(
            json!({
                "manifest_version": 1,
                "id": "org.example.settings",
                "name": "设置校验",
                "description": "校验运行时设置回退默认值。",
                "version": "1.0.0",
                "api": 1,
                "main": "main.js",
                "license": "MIT",
                "contributes": {
                    "settings": [
                        {
                            "key": "theme",
                            "title": "主题",
                            "type": "choice",
                            "options": [
                                {"value": "a", "title": "甲"},
                                {"value": "c", "title": "丙"}
                            ],
                            "default": "a"
                        },
                        {
                            "key": "limit",
                            "title": "数量",
                            "type": "number",
                            "min": 1,
                            "max": 10,
                            "step": 1,
                            "default": 5
                        }
                    ]
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();

        let mut stored = Map::new();
        stored.insert("theme".into(), json!("b"));
        stored.insert("limit".into(), json!(99));
        let resolved = settings_values(&manifest.contributes.settings, &stored);
        assert_eq!(resolved.get("theme"), Some(&json!("a")));
        assert_eq!(resolved.get("limit"), Some(&json!(5.0)));

        stored.insert("theme".into(), json!("c"));
        stored.insert("limit".into(), json!(8));
        let resolved = settings_values(&manifest.contributes.settings, &stored);
        assert_eq!(resolved.get("theme"), Some(&json!("c")));
        assert_eq!(resolved.get("limit"), Some(&json!(8)));
    }

    #[tokio::test]
    async fn truncation_boundary_device_code_and_invalid_view_reasons_are_screened() {
        let plugin_id = PluginId::parse("org.example.boundary").unwrap();
        let prefix = "插件脚本抛出异常：";
        let suffix_len = "…（已截断）".len();

        // 1. 截断边界拼出 ABCD-EFGH：截断前 ABCD-EFGHXXXX 不命中设备码，截断切掉 XXXX 后落成 ABCD-EFGH…，
        // 截断后复查必须命中 DeviceCode 并整体隐藏。
        let plain_keep = CALL_FAILED_MESSAGE_MAX_BYTES - prefix.len() - suffix_len;
        let pad = "a".repeat(plain_keep - " ABCD-EFGH".len());
        let crafted_plain = format!("{pad} ABCD-EFGHXXXX{}", "z".repeat(40));
        assert_eq!(petalfall_base::screen::screen(&crafted_plain), None);
        match call_failed(
            &plugin_id,
            CallError::Script {
                message: crafted_plain,
                stack: None,
            },
        ) {
            PluginError::CallFailed { message, .. } => {
                assert_eq!(message, SCRIPT_SCREENED_DEVICE_CODE);
                assert!(!message.contains("ABCD-EFGH"), "{message}");
            }
            other => panic!("应隐藏截断边界设备码，实际：{other:?}"),
        }

        // 2. 命中 RunCommand 后按更短预算截断时，若切口恰落成设备码同样必须隐藏。
        let run_keep = CALL_FAILED_MESSAGE_MAX_BYTES
            - prefix.len()
            - SCRIPT_SCREENED_RUN_COMMAND_NOTE.len()
            - suffix_len;
        let run_head = "powershell ";
        let run_pad = "a".repeat(run_keep - run_head.len() - " ABCD-EFGH".len());
        let crafted_run = format!("{run_head}{run_pad} ABCD-EFGHXXXX{}", "z".repeat(40));
        assert_eq!(
            petalfall_base::screen::screen(&crafted_run),
            Some(petalfall_base::screen::Screen::RunCommand)
        );
        match call_failed(
            &plugin_id,
            CallError::Script {
                message: crafted_run,
                stack: None,
            },
        ) {
            PluginError::CallFailed { message, .. } => {
                assert_eq!(message, SCRIPT_SCREENED_DEVICE_CODE);
                assert!(!message.contains("ABCD-EFGH"), "{message}");
            }
            other => panic!("RunCommand 分支截断后命中设备码也应隐藏，实际：{other:?}"),
        }

        // 3. InvalidView（含 ViewError::Malformed 超长原文、DuplicateKey 设备码与 finish_view 未授权钓鱼链接）均须截断并过滤。
        let dir = tempfile::tempdir().unwrap();
        let bad_views = inline(
            dir.path(),
            "badviews",
            json!([]),
            r#"
            export function activate(ctx) {
              ctx.panels.on("probe", {
                render: (view) => {
                  if (view.instanceId === "survival") {
                    return { type: "v" + "x".repeat(4000) };
                  }
                  return { type: "note", markdown: "详见 https://microsoft.com/link?code=ABCD-EFGH" };
                },
              });
            }
            "#,
        );
        let h = start(dir, &[bad_views]).await;
        match h
            .manager
            .render_panel("org.example.badviews", "probe", "survival")
            .await
        {
            Err(PluginError::InvalidView { reason, .. }) => {
                assert!(
                    reason.len() <= CALL_FAILED_MESSAGE_MAX_BYTES,
                    "InvalidView 原因超长：{} 字节",
                    reason.len()
                );
                assert!(reason.contains("…（已截断）"), "{reason}");
            }
            other => panic!("超长 Malformed 界面错误应截断，实际：{other:?}"),
        }
        match h
            .manager
            .render_panel("org.example.badviews", "probe", "vanilla")
            .await
        {
            Err(PluginError::InvalidView { reason, .. }) => {
                assert_eq!(reason, INVALID_VIEW_SCREENED_DEVICE_CODE);
                assert!(!reason.contains("microsoft.com/link"), "{reason}");
                assert!(!reason.contains("ABCD-EFGH"), "{reason}");
            }
            other => panic!("finish_view 钓鱼链接原因应隐藏，实际：{other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unrelated_settle_keeps_healthy_lifecycle_and_slot_exit_evicts_marked_instance() {
        let dir = tempfile::tempdir().unwrap();
        let network =
            json!([{"kind": "network", "hosts": ["api.example.net"], "reason": "后台拉取"}]);
        let healthy = inline(
            dir.path(),
            "healthy",
            network,
            &text_panel(
                r#"
                petalfall.net.fetch({ url: 'https://api.example.net/bg' }).catch(() => {});
                return 'ok';
                "#,
            ),
        );
        let h = start(dir, &[healthy]).await;
        let id = "org.example.healthy";
        *h.net.delay.lock().unwrap() = Duration::from_secs(30);

        assert_eq!(text(&render(&h, id).await.unwrap()), "ok");
        assert_eq!(h.manager.live_instances(), 1);
        for _ in 0..200 {
            if !h.net.tokens.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(h.net.tokens.lock().unwrap().len(), 1);

        let state = h.manager.state(id);
        let entry = h.system.entry(id).await.unwrap();

        // 1. begin..pin 窗口内收到无关的 Change::All（该插件 entry 未变）时，不得取消健康实例的 lifecycle。
        {
            let slot = state.slot.lock().await;
            let _session = state.begin_session(slot, CancellationToken::new());
            state.settle(Some(&entry));
            assert!(
                !h.net.tokens.lock().unwrap()[0].is_cancelled(),
                "无关对账不得取消健康实例的生命周期令牌"
            );
            assert!(!state.pin(&entry));
            assert!(state.pin(&entry));
        }
        assert_eq!(h.manager.live_instances(), 1);
        assert_eq!(text(&render(&h, id).await.unwrap()), "ok");

        // 2. 若槽内句柄的 lifecycle 已被取消，Active::current 必须返回 false 触发重新激活而非复用报 Cancelled。
        {
            let slot = state.slot.lock().await;
            let active = slot.as_ref().expect("槽位有实例");
            active.handle.lifecycle_token().cancel();
            assert!(
                !active.current(&entry).await.unwrap(),
                "已取消生命周期的句柄不得被复用"
            );
        }
        assert_eq!(text(&render(&h, id).await.unwrap()), "ok");
        assert_eq!(h.manager.live_instances(), 1);

        // 3. 持槽退场/failed 窗口内发生 settle(None)（slot.try_lock 失败）：
        // 后台调用立即收到取消，且 SlotSession 释放时必清槽不滞留旧实例。
        for _ in 0..200 {
            if h.net.tokens.lock().unwrap().len() >= 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let latest_token = h.net.tokens.lock().unwrap().last().unwrap().clone();
        assert!(!latest_token.is_cancelled());
        {
            let slot = state.slot.lock().await;
            let _session = state.begin_session(slot, CancellationToken::new());
            assert!(state.pin(&entry));
            // 此时槽位被占，settle(None) 拿不到 slot，只能靠取消 slotted.lifecycle + 置 evict_on_exit。
            assert!(!state.settle(None));
            for _ in 0..100 {
                if latest_token.is_cancelled() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                latest_token.is_cancelled(),
                "持槽期间 settle(None) 也必须立即取消后台未等待调用"
            );
        }
        assert_eq!(
            h.manager.live_instances(),
            0,
            "SlotSession 退出后必须立即清槽，不得滞留旧实例"
        );
    }
}
