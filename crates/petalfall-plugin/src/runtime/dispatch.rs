//! 调用循环：一次顶层调用从派发进沙箱起，处理 JS 排进队列的宿主调用（解析、权限、限频、设置项、交给宿主），
//! 把结果落定回沙箱，直到顶层调用落定、出错或被打断。
//!
//! 宿主调用在异步一侧并发等待，受取消与整次调用的墙钟上限约束；沙箱内的执行在阻塞线程池里按步进行。

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::CallError;
use super::wasmi_engine::{Answer, CallLimits, Queued, Sandbox, StepOutcome, millis};
use crate::abi;
use crate::capability::{self, API_LEVEL, ApiSurface};
use crate::host::{CallerInfo, HostCall, HostError, HostServices, LogLevel};
use crate::limits;
use crate::manifest::PluginId;
use crate::permission::{Grants, HostPattern};
use crate::runtime::ViewEvent;

/// 限频的统计窗口。
const RATE_WINDOW: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Window {
    admitted: VecDeque<Instant>,
    /// 上一次判定是拒绝。连着被拒只有头一次记日志：狂发的插件不能把日志刷满。
    refusing: bool,
}

#[derive(Default)]
struct Windows {
    notify: Window,
    fetch: Window,
}

/// 被限频拒掉的一次调用。
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refused {
    /// 调用种类，写进日志。
    pub what: &'static str,
    pub limit: u32,
    /// 是连着被拒的头一次：只有这一次记日志。
    pub first: bool,
}

/// 一个插件的限频窗口。挂在运行时上按插件 id 共用，不随实例走：实例作废重建后次数照算，
/// 插件不能靠让自己崩溃来重置。
#[derive(Default)]
pub(super) struct RateLimits(Mutex<Windows>);

impl RateLimits {
    pub(super) fn admit(&self, call: &HostCall) -> Result<(), Refused> {
        let mut windows = self.0.lock().expect("限频窗口的锁不会在持锁时崩溃");
        let (window, what, limit) = match call {
            HostCall::Notify { .. } => (&mut windows.notify, "通知", limits::NOTIFY_PER_MINUTE),
            HostCall::Fetch(_) => (&mut windows.fetch, "联网", limits::FETCH_PER_MINUTE),
            _ => return Ok(()),
        };
        let now = Instant::now();
        while window
            .admitted
            .front()
            .is_some_and(|at| now.duration_since(*at) >= RATE_WINDOW)
        {
            window.admitted.pop_front();
        }
        if window.admitted.len() >= limit as usize {
            let first = !std::mem::replace(&mut window.refusing, true);
            return Err(Refused { what, limit, first });
        }
        window.refusing = false;
        window.admitted.push_back(now);
        Ok(())
    }
}

/// 一个已激活插件在调用循环里要用到的一切。
pub(super) struct Plugin<H> {
    pub host: Arc<H>,
    pub id: PluginId,
    pub grants: Grants,
    pub settings: Map<String, Value>,
    /// 清单里 open_url 权限声明的主机，校验界面里的按钮网址用。
    pub open_url_hosts: Vec<HostPattern>,
    pub rates: Arc<RateLimits>,
    /// 插件实例生命周期取消令牌：停用、撤回、收回权限、卸载、远程关停或实例释放时取消，立即中止全部未等待的后台调用。
    pub lifecycle: CancellationToken,
    /// 本插件当前仍在后台运行的未等待宿主调用计数，用于与沙箱内 `outstanding` 合并执行单插件 64 并发上限。
    pub detached: Arc<AtomicUsize>,
}

/// 占用一个后台未等待宿主调用名额；任务结束、超时或被取消时自动归还。
struct DetachedGuard(Arc<AtomicUsize>);

impl Drop for DetachedGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire_detached(counter: &Arc<AtomicUsize>) -> Option<DetachedGuard> {
    counter
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
            (current < limits::MAX_PENDING_HOST_CALLS).then_some(current + 1)
        })
        .ok()
        .map(|_| DetachedGuard(Arc::clone(counter)))
}

type HostTask = Pin<Box<dyn Future<Output = Result<Value, HostError>> + Send>>;

enum Admission {
    /// 不经宿主就有了结果：参数无效、权限被拒、限频、设置项。
    Ready(Result<Value, HostError>),
    Host(HostTask),
}

impl<H: HostServices> Plugin<H> {
    fn admit(&self, caller: &CallerInfo, request: &[u8]) -> Admission {
        let call = match HostCall::from_wire(request) {
            Ok(call) => call,
            Err(err) => return Admission::Ready(Err(err)),
        };
        // 先判权限再计次：没有权限的调用不占限频的名额。
        if let Err(err) = self.grants.check(caller, &call) {
            return Admission::Ready(Err(err));
        }
        if let Err(refused) = self.rates.admit(&call) {
            // 被拒的调用到不了宿主，限额命中只能在这里记：会话日志与插件日志各一行。
            if refused.first {
                tracing::warn!(
                    plugin = self.id.as_str(),
                    kind = refused.what,
                    limit = refused.limit,
                    "插件超过每分钟的调用上限，次数回落前的调用被拒绝"
                );
                self.host.log(
                    &self.id,
                    LogLevel::Warn,
                    &format!(
                        "{}超过每分钟 {} 次的上限，次数回落前的{}调用被拒绝",
                        refused.what, refused.limit, refused.what
                    ),
                );
            }
            return Admission::Ready(Err(HostError::RateLimited));
        }
        match call {
            HostCall::SettingsGet { key } => {
                Admission::Ready(self.settings.get(&key).cloned().ok_or_else(|| {
                    HostError::InvalidArgument {
                        reason: format!("设置项 {key} 未在清单中声明"),
                    }
                }))
            }
            HostCall::SettingsAll => Admission::Ready(Ok(Value::Object(self.settings.clone()))),
            call => {
                let host = Arc::clone(&self.host);
                let caller = caller.clone();
                Admission::Host(Box::pin(async move { host.call(&caller, call).await }))
            }
        }
    }

    /// 顶层调用已落定时还没被 JS 等到的宿主调用：在插件生命周期令牌、单插件 64 并发上限与源调用 60 秒墙钟上限约束下
    /// 继续完成，停用、撤回、收回权限、卸载或远程关停时立即中止。
    fn detach(
        &self,
        caller: &CallerInfo,
        queued: Vec<Queued>,
        in_flight: Vec<(i32, HostTask)>,
        deadline: Instant,
    ) {
        if self.lifecycle.is_cancelled() || Instant::now() >= deadline {
            return;
        }
        let mut tasks: Vec<HostTask> = in_flight.into_iter().map(|(_, task)| task).collect();
        for queued in queued {
            if self.lifecycle.is_cancelled() || Instant::now() >= deadline {
                return;
            }
            if let Admission::Host(task) = self.admit(caller, &queued.request) {
                tasks.push(task);
            }
        }
        for task in tasks {
            if self.lifecycle.is_cancelled() || Instant::now() >= deadline {
                break;
            }
            let Some(guard) = try_acquire_detached(&self.detached) else {
                tracing::debug!(
                    plugin = self.id.as_str(),
                    limit = limits::MAX_PENDING_HOST_CALLS,
                    "插件未等待的后台宿主调用已达并发上限，丢弃多余调用"
                );
                continue;
            };
            let plugin = self.id.clone();
            let lifecycle = self.lifecycle.clone();
            tokio::spawn(async move {
                let _guard = guard;
                tokio::select! {
                    biased;
                    _ = lifecycle.cancelled() => {
                        tracing::debug!(plugin = plugin.as_str(), "插件生命周期已结束，中止未等待的宿主调用");
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        tracing::debug!(plugin = plugin.as_str(), "插件未等待的宿主调用超过墙钟上限，已中止");
                    }
                    result = task => {
                        if let Err(err) = result {
                            tracing::debug!(plugin = plugin.as_str(), %err, "插件未等待的宿主调用失败");
                        }
                    }
                }
            });
        }
    }
}

/// 顶层调用的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Activate,
    Render,
    Event,
    Command,
}

impl Target {
    fn budget(self) -> Duration {
        match self {
            Self::Activate => limits::ACTIVATE_BUDGET,
            Self::Render | Self::Event => limits::RENDER_BUDGET,
            Self::Command => limits::COMMAND_BUDGET,
        }
    }

    /// `pf_dispatch` 请求里的 `kind`。
    fn wire_kind(self) -> &'static str {
        match self {
            Self::Activate => "activate",
            Self::Render => "render",
            Self::Event => "event",
            Self::Command => "command",
        }
    }

    /// `CallError::HandlerMissing` 里的种类：面板的渲染与事件都登记在 `ctx.panels.on` 下。
    fn handler_kind(self) -> &'static str {
        match self {
            Self::Activate => "activate",
            Self::Render | Self::Event => "panel",
            Self::Command => "command",
        }
    }
}

/// 一次顶层调用的身份与约束。
pub(super) struct Call {
    pub caller: CallerInfo,
    pub target: Target,
    /// 面板或命令的局部 id；激活时是插件 id。
    pub id: String,
    /// 这次调用自己的取消令牌：调用方的令牌的子令牌，调用的 future 被丢弃时也会取消，好让沙箱里的那一步尽快停下。
    pub cancel: CancellationToken,
    deadline: Instant,
    wall_deadline: std::time::Instant,
}

impl Call {
    pub fn new(caller: CallerInfo, target: Target, id: &str, cancel: CancellationToken) -> Self {
        Self {
            caller,
            target,
            id: id.to_owned(),
            cancel,
            deadline: Instant::now() + limits::CALL_WALL_LIMIT,
            wall_deadline: std::time::Instant::now() + limits::CALL_WALL_LIMIT,
        }
    }

    pub fn limits(&self) -> CallLimits {
        CallLimits {
            budget: self.target.budget(),
            wall_deadline: self.wall_deadline,
            cancel: self.cancel.clone(),
        }
    }

    /// `pf_dispatch` 的请求。
    pub fn request(&self, event: Option<&ViewEvent>) -> Vec<u8> {
        let event = event.map(|event| json!({"action": event.action, "payload": event.payload}));
        serde_json::to_vec(&json!({
            "kind": self.target.wire_kind(),
            "target": self.id,
            "instanceId": self.caller.instance_id,
            "event": event,
        }))
        .expect("派发请求总能序列化")
    }
}

/// `pf_boot` 的配置。
pub(super) fn boot_config(plugin: &PluginId, surface: ApiSurface) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "pluginId": plugin.as_str(),
        "apiLevel": API_LEVEL,
        "capabilities": capability::provided_names(surface),
        "experimental": surface == ApiSurface::WithExperimental,
        "randomSeed": random_seed(),
        "jsHeapLimit": limits::JS_HEAP_LIMIT_BYTES,
    }))
    .expect("启动配置总能序列化")
}

/// 给 JS 的 `Math.random` 播种。不需要密码学强度，只要每个实例不同：标准库的 `RandomState`
/// 每个进程随机取键、每建一次换一个键。
fn random_seed() -> u32 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish() as u32
}

/// 把阻塞的一步放进阻塞线程池。步里的 panic 原样续抛；只有运行时关闭时才拿不回结果，按取消处理。
pub(super) async fn run_blocking<T: Send + 'static>(
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CallError> {
    match tokio::task::spawn_blocking(run).await {
        Ok(value) => Ok(value),
        Err(err) => match err.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => Err(CallError::Cancelled),
        },
    }
}

/// 沙箱交给阻塞线程池跑一步，再交回来。
pub(super) async fn step<R: Send + 'static>(
    sandbox: Sandbox,
    run: impl FnOnce(&mut Sandbox) -> R + Send + 'static,
) -> Result<(Sandbox, R), CallError> {
    run_blocking(move || {
        let mut sandbox = sandbox;
        let result = run(&mut sandbox);
        (sandbox, result)
    })
    .await
}

fn protocol(reason: impl Into<String>) -> CallError {
    CallError::Protocol {
        reason: reason.into(),
    }
}

#[derive(Deserialize)]
struct ScriptFailure {
    message: String,
    #[serde(default)]
    stack: Option<String>,
}

#[derive(Deserialize)]
struct ProtocolFailure {
    reason: String,
    #[serde(default)]
    id: Option<String>,
}

/// 脚本异常消息与堆栈在宿主侧保留的最大字节数。
const SCRIPT_MESSAGE_MAX_BYTES: usize = 2 << 10;
const SCRIPT_STACK_MAX_BYTES: usize = 4 << 10;
const PROTOCOL_REASON_MAX_BYTES: usize = 1 << 10;

/// 从被截断的 JSON 字节前缀里提取指定字符串字段的值（解码常见 JSON 转义），返回 `(值, 字段闭合位置)`。
/// 找不到字段或字段不是字符串时返回 None。
fn extract_json_string_field(
    bytes: &[u8],
    key: &str,
    max_bytes: usize,
) -> Option<(String, Option<usize>)> {
    let needle = format!("\"{key}\":");
    let pos = bytes
        .windows(needle.len())
        .position(|window| window == needle.as_bytes())?;
    let mut i = pos + needle.len();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    let mut out = String::new();
    let mut truncated = false;
    let mut closed_at = None;
    let collect_cap = max_bytes.saturating_add(16);
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'"' {
            closed_at = Some(i + 1);
            break;
        }
        if byte == b'\\' {
            i += 1;
            if i >= bytes.len() {
                truncated = true;
                break;
            }
            let ch = match bytes[i] {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{0008}',
                b'f' => '\u{000C}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    if i + 4 >= bytes.len() {
                        truncated = true;
                        break;
                    }
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 5]).ok()?;
                    let code = u16::from_str_radix(hex, 16).ok()?;
                    i += 4;
                    char::from_u32(u32::from(code)).unwrap_or('\u{FFFD}')
                }
                _ => '\u{FFFD}',
            };
            i += 1;
            if out.len() < collect_cap {
                out.push(ch);
            } else {
                truncated = true;
            }
            continue;
        }
        if byte < 0x80 {
            i += 1;
            if out.len() < collect_cap {
                out.push(byte as char);
            } else {
                truncated = true;
            }
            continue;
        }
        let width = match byte {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        if i + width > bytes.len() {
            truncated = true;
            break;
        }
        let piece = String::from_utf8_lossy(&bytes[i..i + width]);
        i += width;
        if out.len() < collect_cap {
            out.push_str(&piece);
        } else {
            truncated = true;
        }
    }
    if closed_at.is_none() {
        truncated = true;
    }
    let text = crate::api::truncate_utf8_marked(&out, max_bytes, truncated).into_owned();
    Some((text, closed_at))
}

fn script_error(output: &[u8], truncated: bool) -> CallError {
    if !truncated && let Ok(failure) = serde_json::from_slice::<ScriptFailure>(output) {
        return CallError::Script {
            message: crate::api::truncate_utf8(&failure.message, SCRIPT_MESSAGE_MAX_BYTES)
                .into_owned(),
            stack: failure
                .stack
                .map(|stack| crate::api::truncate_utf8(&stack, SCRIPT_STACK_MAX_BYTES).into_owned()),
        };
    }
    if truncated
        && let Some((message, closed_at)) =
            extract_json_string_field(output, "message", SCRIPT_MESSAGE_MAX_BYTES)
    {
        let stack = closed_at
            .and_then(|after| {
                extract_json_string_field(&output[after..], "stack", SCRIPT_STACK_MAX_BYTES)
            })
            .map(|(stack, _)| stack);
        return CallError::Script { message, stack };
    }
    match serde_json::from_slice::<ScriptFailure>(output) {
        Ok(failure) => CallError::Script {
            message: crate::api::truncate_utf8(&failure.message, SCRIPT_MESSAGE_MAX_BYTES)
                .into_owned(),
            stack: failure
                .stack
                .map(|stack| crate::api::truncate_utf8(&stack, SCRIPT_STACK_MAX_BYTES).into_owned()),
        },
        Err(err) => protocol(format!("脚本异常的描述无法解析：{err}")),
    }
}

fn protocol_error(output: &[u8], truncated: bool, call: &Call) -> CallError {
    if !truncated && let Ok(failure) = serde_json::from_slice::<ProtocolFailure>(output) {
        if failure.reason == abi::PROTOCOL_HANDLER_MISSING {
            return CallError::HandlerMissing {
                kind: call.target.handler_kind(),
                id: failure.id.unwrap_or_else(|| call.id.clone()),
            };
        }
        return protocol(
            crate::api::truncate_utf8(&failure.reason, PROTOCOL_REASON_MAX_BYTES).into_owned(),
        );
    }
    if truncated
        && let Some((reason, _)) =
            extract_json_string_field(output, "reason", PROTOCOL_REASON_MAX_BYTES)
    {
        return protocol(reason);
    }
    match serde_json::from_slice::<ProtocolFailure>(output) {
        Ok(failure) if failure.reason == abi::PROTOCOL_HANDLER_MISSING => {
            CallError::HandlerMissing {
                kind: call.target.handler_kind(),
                id: failure.id.unwrap_or_else(|| call.id.clone()),
            }
        }
        Ok(failure) => protocol(
            crate::api::truncate_utf8(&failure.reason, PROTOCOL_REASON_MAX_BYTES).into_owned(),
        ),
        Err(err) => protocol(format!("协议错误的描述无法解析：{err}")),
    }
}

fn interrupted(sandbox: &Sandbox) -> CallError {
    match sandbox.trip() {
        Some(trip) => trip.error(sandbox.budget()),
        None => protocol("运行时模块报告已中断，但宿主没有要求中断"),
    }
}

fn answer(call_id: i32, result: Result<Value, HostError>) -> Answer {
    let (ok, json) = match result {
        Ok(value) => (true, serde_json::to_vec(&value)),
        Err(err) => (false, serde_json::to_vec(&err)),
    };
    Answer {
        call_id,
        ok,
        json: json.expect("JSON 值与宿主错误总能序列化"),
    }
}

enum Wake {
    Cancelled,
    WallLimit,
    Done(Vec<(i32, Result<Value, HostError>)>),
}

/// 等到至少一个宿主调用完成（同一时刻完成的一并取走），或取消、或到墙钟上限。
async fn wait_any(
    in_flight: &mut Vec<(i32, HostTask)>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Wake {
    let mut cancelled = pin!(cancel.cancelled());
    let mut wall = pin!(tokio::time::sleep_until(deadline));
    poll_fn(|cx| {
        if cancelled.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Wake::Cancelled);
        }
        if wall.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Wake::WallLimit);
        }
        let mut done = Vec::new();
        in_flight.retain_mut(|(call_id, task)| match task.as_mut().poll(cx) {
            Poll::Ready(result) => {
                done.push((*call_id, result));
                false
            }
            Poll::Pending => true,
        });
        if done.is_empty() {
            Poll::Pending
        } else {
            Poll::Ready(Wake::Done(done))
        }
    })
    .await
}

fn check_limits(call: &Call, sandbox: &mut Sandbox) -> Option<CallError> {
    if call.cancel.is_cancelled() {
        return Some(CallError::Cancelled);
    }
    if Instant::now() >= call.deadline {
        return Some(CallError::Timeout {
            limit_ms: millis(limits::CALL_WALL_LIMIT),
        });
    }
    sandbox
        .check_clock()
        .map(|trip| trip.error(sandbox.budget()))
}

/// 从第一步的结果起跑完调用循环。返回的沙箱为 None 表示实例已作废、Store 已释放。
pub(super) async fn drive<H: HostServices>(
    plugin: &Plugin<H>,
    call: &Call,
    mut sandbox: Sandbox,
    first: Result<StepOutcome, CallError>,
) -> (Option<Sandbox>, Result<Vec<u8>, CallError>) {
    let mut in_flight: Vec<(i32, HostTask)> = Vec::new();
    let mut outcome = first;
    loop {
        let StepOutcome {
            status,
            output,
            output_truncated,
        } = match outcome {
            Ok(outcome) => outcome,
            Err(err) => return (None, Err(err)),
        };
        let queued = sandbox.take_queue();
        let settled = match status {
            abi::STATUS_PENDING => None,
            abi::STATUS_SETTLED_OK => Some(Ok(output)),
            abi::STATUS_SETTLED_ERR => Some(Err(script_error(&output, output_truncated))),
            abi::STATUS_PROTOCOL => Some(Err(protocol_error(&output, output_truncated, call))),
            abi::STATUS_INTERRUPTED => Some(Err(interrupted(&sandbox))),
            abi::STATUS_OUT_OF_MEMORY => Some(Err(CallError::OutOfMemory)),
            other => Some(Err(protocol(format!(
                "运行时模块返回了无法识别的状态 {other}"
            )))),
        };
        if let Some(result) = settled {
            return match result {
                // 作废时在途的宿主调用随 future 一起丢弃，排队的不再发出。
                Err(err) if err.poisons_instance() => (None, Err(err)),
                _ if call.cancel.is_cancelled() || plugin.lifecycle.is_cancelled() => {
                    (None, Err(CallError::Cancelled))
                }
                result => {
                    plugin.detach(&call.caller, queued, in_flight, call.deadline);
                    (Some(sandbox), result)
                }
            };
        }

        let mut answers = Vec::new();
        for Queued { call_id, request } in queued {
            if let Some(err) = check_limits(call, &mut sandbox) {
                return (None, Err(err));
            }
            let started = std::time::Instant::now();
            match plugin.admit(&call.caller, &request) {
                Admission::Ready(result) => answers.push(answer(call_id, result)),
                Admission::Host(task) => in_flight.push((call_id, task)),
            }
            sandbox.charge_host_work(started.elapsed());
            if let Some(err) = check_limits(call, &mut sandbox) {
                return (None, Err(err));
            }
        }
        if answers.is_empty() {
            if in_flight.is_empty() {
                return (
                    None,
                    Err(protocol("处理函数仍在等待，但没有在等的宿主调用")),
                );
            }
            match wait_any(&mut in_flight, &call.cancel, call.deadline).await {
                Wake::Cancelled => return (None, Err(CallError::Cancelled)),
                Wake::WallLimit => {
                    return (
                        None,
                        Err(CallError::Timeout {
                            limit_ms: millis(limits::CALL_WALL_LIMIT),
                        }),
                    );
                }
                Wake::Done(done) => answers.extend(
                    done.into_iter()
                        .map(|(call_id, result)| answer(call_id, result)),
                ),
            }
        } else if let Some(err) = check_limits(call, &mut sandbox) {
            return (None, Err(err));
        }
        match step(sandbox, move |sandbox| sandbox.resolve(answers)).await {
            Ok((next, result)) => {
                sandbox = next;
                outcome = result;
            }
            Err(err) => return (None, Err(err)),
        }
    }
}
