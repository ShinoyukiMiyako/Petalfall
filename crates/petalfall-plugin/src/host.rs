//! 宿主能力的接口：插件经 JS 运行时发出的调用、调用的线上格式，以及交还给 JS 的数据形状。
//!
//! 凡是 JS 看得到或 JS 直接给出的 JSON 一律 camelCase；清单文件与登记表用 snake_case。
//!
//! 线上方法表（[`HostCall::from_wire`] 的输入与宿主返回值）：
//!
//! | 方法 | args | 返回给 JS 的 JSON |
//! | --- | --- | --- |
//! | `notify` | `{level, text}`，`text` 不超过 200 字、不含控制字符 | `null` |
//! | `open_url` | `{url}` | `true` 已交给浏览器；`false` 用户在确认框里取消 |
//! | `net.fetch` | `{url, method?, headers?, body?, timeoutMs?}`，`timeoutMs` 缺省 15000、不超过 30000 | [`FetchResponse`] |
//! | `storage.get` | `{instance: string \| null, key}` | `{found: bool, value: any}` |
//! | `storage.set` | `{instance, key, value}` | `null` |
//! | `storage.delete` | `{instance, key}` | `null` |
//! | `storage.keys` | `{instance}` | `string[]` |
//! | `instances.list` | `{}` | [`InstanceInfo`]`[]` |
//! | `instances.get` | `{id}` | [`InstanceDetail`] 或 `null` |
//! | `settings.get` | `{key}`，必须是清单声明过的键 | 该设置的当前值 |
//! | `settings.all` | `{}` | `{键: 值}` |
//!
//! `instance` 为 `null` 时是全局存储。键 1 至 128 字节。

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::limits;
use crate::manifest::PluginId;

/// 是谁在调。面板的渲染与事件带面板所在的实例；命令与激活不带。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerInfo {
    pub plugin: PluginId,
    pub instance_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageScope {
    Global,
    Instance(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FetchRequest {
    pub url: url::Url,
    pub method: HttpMethod,
    /// 已按禁用名单过滤：Host、Cookie、Cookie2、Content-Length、Connection、Keep-Alive、Transfer-Encoding、
    /// TE、Trailer、Upgrade、User-Agent、Accept-Encoding，以及 Proxy-、Sec- 开头的头，出现即判参数无效。
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout: Duration,
}

/// 过了参数校验的一次宿主调用。权限由运行时在交给宿主之前判定（[`crate::permission::Grants::check`]）。
#[derive(Debug, Clone, PartialEq)]
pub enum HostCall {
    Notify {
        level: NotifyLevel,
        text: String,
    },
    OpenUrl {
        url: url::Url,
    },
    Fetch(FetchRequest),
    StorageGet {
        scope: StorageScope,
        key: String,
    },
    StorageSet {
        scope: StorageScope,
        key: String,
        value: Value,
    },
    StorageDelete {
        scope: StorageScope,
        key: String,
    },
    StorageKeys {
        scope: StorageScope,
    },
    InstancesList,
    InstanceGet {
        id: String,
    },
    /// 运行时用已加载插件的设置值直接回答，不会走到 [`HostServices::call`]；
    /// 留着这个变体是为了线上解析与权限判定对所有方法一视同仁。
    SettingsGet {
        key: String,
    },
    /// 同 [`HostCall::SettingsGet`]：由运行时直接回答，不交给宿主。
    SettingsAll,
}

/// 由运行时自己挡下、不交给宿主的请求头。凭据、连接管理与浏览器专用的头由宿主的联网出口决定，
/// 插件改了它们就能冒充别的客户端或绕过出口的设置。
const FORBIDDEN_HEADERS: &[&str] = &[
    "host",
    "cookie",
    "cookie2",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "te",
    "trailer",
    "upgrade",
    "user-agent",
    "accept-encoding",
];
const FORBIDDEN_HEADER_PREFIXES: &[&str] = &["proxy-", "sec-"];

fn header_forbidden(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    FORBIDDEN_HEADERS.contains(&lower.as_str())
        || FORBIDDEN_HEADER_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRequest {
    method: String,
    args: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotifyArgs {
    level: NotifyLevel,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UrlArgs {
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FetchArgs {
    url: String,
    method: Option<HttpMethod>,
    headers: Option<BTreeMap<String, String>>,
    body: Option<String>,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StorageKeyArgs {
    instance: Option<String>,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StorageSetArgs {
    instance: Option<String>,
    key: String,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StorageScopeArgs {
    instance: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyArgs {
    key: String,
}

fn invalid(reason: impl Into<String>) -> HostError {
    HostError::InvalidArgument {
        reason: reason.into(),
    }
}

fn args<T: DeserializeOwned>(method: &str, args: Map<String, Value>) -> Result<T, HostError> {
    serde_json::from_value(Value::Object(args))
        .map_err(|err| invalid(format!("{method} 的参数无效：{err}")))
}

fn parse_url(raw: &str) -> Result<url::Url, HostError> {
    url::Url::parse(raw).map_err(|err| invalid(format!("网址无法解析：{err}")))
}

fn scope(instance: Option<String>) -> StorageScope {
    match instance {
        None => StorageScope::Global,
        Some(id) => StorageScope::Instance(id),
    }
}

fn storage_key(key: String) -> Result<String, HostError> {
    if key.is_empty() || key.len() > limits::STORAGE_KEY_MAX_BYTES {
        return Err(invalid(format!(
            "存储键的长度需要在 1 至 {} 字节之间",
            limits::STORAGE_KEY_MAX_BYTES
        )));
    }
    Ok(key)
}

fn notify_text(text: String) -> Result<String, HostError> {
    if text.chars().count() > limits::NOTIFY_MAX_CHARS {
        return Err(invalid(format!(
            "通知文字超过 {} 个字符",
            limits::NOTIFY_MAX_CHARS
        )));
    }
    if text.chars().any(char::is_control) {
        return Err(invalid("通知文字含有控制字符"));
    }
    Ok(text)
}

fn fetch_request(args: FetchArgs) -> Result<FetchRequest, HostError> {
    let url = parse_url(&args.url)?;
    let mut headers = Vec::new();
    for (name, value) in args.headers.unwrap_or_default() {
        if header_forbidden(&name) {
            return Err(invalid(format!("不允许设置请求头 {name}")));
        }
        headers.push((name, value));
    }
    if let Some(body) = &args.body
        && body.len() > limits::FETCH_MAX_BODY_BYTES
    {
        return Err(invalid(format!(
            "请求体超过 {} 字节",
            limits::FETCH_MAX_BODY_BYTES
        )));
    }
    let timeout = match args.timeout_ms {
        None => limits::FETCH_DEFAULT_TIMEOUT,
        Some(ms) => {
            let timeout = Duration::from_millis(ms);
            if timeout > limits::FETCH_MAX_TIMEOUT {
                return Err(invalid(format!(
                    "超时不得超过 {} 毫秒",
                    limits::FETCH_MAX_TIMEOUT.as_millis()
                )));
            }
            timeout
        }
    };
    Ok(FetchRequest {
        url,
        method: args.method.unwrap_or(HttpMethod::Get),
        headers,
        body: args.body,
        timeout,
    })
}

impl HostCall {
    /// 线上的方法名，见模块文档的方法表。
    pub fn method(&self) -> &'static str {
        match self {
            Self::Notify { .. } => "notify",
            Self::OpenUrl { .. } => "open_url",
            Self::Fetch(_) => "net.fetch",
            Self::StorageGet { .. } => "storage.get",
            Self::StorageSet { .. } => "storage.set",
            Self::StorageDelete { .. } => "storage.delete",
            Self::StorageKeys { .. } => "storage.keys",
            Self::InstancesList => "instances.list",
            Self::InstanceGet { .. } => "instances.get",
            Self::SettingsGet { .. } => "settings.get",
            Self::SettingsAll => "settings.all",
        }
    }

    /// 从 JS 运行时排进队列的请求解析：`{"method": "...", "args": {...}}`。只查形状与长度上限，不判权限，
    /// 不判 URL 的 https 与主机（那是 permission::check_url 的事）。不认识的方法名判 InvalidArgument。
    pub fn from_wire(request: &[u8]) -> Result<Self, HostError> {
        if request.len() > limits::HOST_CALL_MAX_BYTES {
            return Err(invalid(format!(
                "请求超过 {} 字节",
                limits::HOST_CALL_MAX_BYTES
            )));
        }
        let WireRequest { method, args: raw } = serde_json::from_slice(request)
            .map_err(|err| invalid(format!("请求无法解析：{err}")))?;
        let method = method.as_str();
        let call = match method {
            "notify" => {
                let NotifyArgs { level, text } = args(method, raw)?;
                Self::Notify {
                    level,
                    text: notify_text(text)?,
                }
            }
            "open_url" => {
                let UrlArgs { url } = args(method, raw)?;
                Self::OpenUrl {
                    url: parse_url(&url)?,
                }
            }
            "net.fetch" => Self::Fetch(fetch_request(args(method, raw)?)?),
            "storage.get" => {
                let StorageKeyArgs { instance, key } = args(method, raw)?;
                Self::StorageGet {
                    scope: scope(instance),
                    key: storage_key(key)?,
                }
            }
            "storage.set" => {
                let StorageSetArgs {
                    instance,
                    key,
                    value,
                } = args(method, raw)?;
                Self::StorageSet {
                    scope: scope(instance),
                    key: storage_key(key)?,
                    value,
                }
            }
            "storage.delete" => {
                let StorageKeyArgs { instance, key } = args(method, raw)?;
                Self::StorageDelete {
                    scope: scope(instance),
                    key: storage_key(key)?,
                }
            }
            "storage.keys" => {
                let StorageScopeArgs { instance } = args(method, raw)?;
                Self::StorageKeys {
                    scope: scope(instance),
                }
            }
            "instances.list" => {
                let NoArgs {} = args(method, raw)?;
                Self::InstancesList
            }
            "instances.get" => {
                let IdArgs { id } = args(method, raw)?;
                Self::InstanceGet { id }
            }
            "settings.get" => {
                let KeyArgs { key } = args(method, raw)?;
                Self::SettingsGet { key }
            }
            "settings.all" => {
                let NoArgs {} = args(method, raw)?;
                Self::SettingsAll
            }
            other => return Err(invalid(format!("无法识别的方法 {other}"))),
        };
        Ok(call)
    }
}

/// 交给 JS 的实例概况。不含任何路径、Java、内存、启动参数与账户信息。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInfo {
    pub id: String,
    pub name: String,
    pub game_version: Option<String>,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
}

/// 以后可能出现新取值，插件要容忍不认识的值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderKind {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    Neoforge,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceDetail {
    #[serde(flatten)]
    pub info: InstanceInfo,
    pub mods: Vec<ModInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModInfo {
    pub file_name: String,
    pub enabled: bool,
    pub name: Option<String>,
    pub version: Option<String>,
    pub source: Option<ModSourceInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModSourceInfo {
    pub platform: ModPlatform,
    pub project_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModPlatform {
    Modrinth,
    Curseforge,
}

/// net.fetch 的结果。响应体按 UTF-8 解码，非法字节换成替换字符。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResponse {
    pub status: u16,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// 宿主调用失败。序列化后交给 JS，Promise 以带 `code` 的错误拒绝。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum HostError {
    #[error("权限被拒绝")]
    PermissionDenied,
    #[error("超出存储配额")]
    QuotaExceeded,
    #[error("调用过于频繁")]
    RateLimited,
    #[error("参数无效：{reason}")]
    InvalidArgument { reason: String },
    #[error("联网失败：{kind}")]
    Network { kind: String },
    #[error("未找到对象")]
    NotFound,
    #[error("宿主暂时无法完成：{reason}")]
    Unavailable { reason: String },
}

pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, HostError>> + Send + 'a>>;

/// 宿主能力，由上层实现，测试用假实现。
pub trait HostServices: Send + Sync + 'static {
    /// 已过参数校验与权限判定的调用；返回值序列化后原样交给 JS，形状见模块文档的方法表。
    /// 存储配额由宿主执行（它知道现有大小）。
    fn call<'a>(&'a self, caller: &'a CallerInfo, call: HostCall) -> HostFuture<'a, Value>;
    /// 插件的 console 输出。落盘与限量由宿主负责。
    fn log(&self, plugin: &PluginId, level: LogLevel, line: &str);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn wire(value: Value) -> Result<HostCall, HostError> {
        HostCall::from_wire(value.to_string().as_bytes())
    }

    fn assert_invalid(result: Result<HostCall, HostError>) {
        match result {
            Err(HostError::InvalidArgument { .. }) => {}
            other => panic!("应判参数无效，实际是 {other:?}"),
        }
    }

    fn url(raw: &str) -> url::Url {
        url::Url::parse(raw).expect("测试网址合法")
    }

    #[test]
    fn every_method_parses_a_valid_sample_and_reports_its_name() {
        let samples = [
            (
                json!({"method": "notify", "args": {"level": "warning", "text": "公告已更新"}}),
                HostCall::Notify {
                    level: NotifyLevel::Warning,
                    text: "公告已更新".into(),
                },
            ),
            (
                json!({"method": "open_url", "args": {"url": "https://example.org/a"}}),
                HostCall::OpenUrl {
                    url: url("https://example.org/a"),
                },
            ),
            (
                json!({"method": "net.fetch", "args": {"url": "https://api.example.org/notices"}}),
                HostCall::Fetch(FetchRequest {
                    url: url("https://api.example.org/notices"),
                    method: HttpMethod::Get,
                    headers: vec![],
                    body: None,
                    timeout: Duration::from_millis(15_000),
                }),
            ),
            (
                json!({"method": "storage.get", "args": {"instance": null, "key": "last_seen"}}),
                HostCall::StorageGet {
                    scope: StorageScope::Global,
                    key: "last_seen".into(),
                },
            ),
            (
                json!({"method": "storage.set", "args": {"instance": "atm10", "key": "k", "value": {"n": 1}}}),
                HostCall::StorageSet {
                    scope: StorageScope::Instance("atm10".into()),
                    key: "k".into(),
                    value: json!({"n": 1}),
                },
            ),
            (
                json!({"method": "storage.delete", "args": {"instance": null, "key": "k"}}),
                HostCall::StorageDelete {
                    scope: StorageScope::Global,
                    key: "k".into(),
                },
            ),
            (
                json!({"method": "storage.keys", "args": {"instance": "atm10"}}),
                HostCall::StorageKeys {
                    scope: StorageScope::Instance("atm10".into()),
                },
            ),
            (
                json!({"method": "instances.list", "args": {}}),
                HostCall::InstancesList,
            ),
            (
                json!({"method": "instances.get", "args": {"id": "atm10"}}),
                HostCall::InstanceGet { id: "atm10".into() },
            ),
            (
                json!({"method": "settings.get", "args": {"key": "show_closed"}}),
                HostCall::SettingsGet {
                    key: "show_closed".into(),
                },
            ),
            (
                json!({"method": "settings.all", "args": {}}),
                HostCall::SettingsAll,
            ),
        ];
        for (request, expected) in samples {
            let method = request["method"].as_str().expect("样本带方法名").to_owned();
            let call = wire(request).expect("合法样本应能解析");
            assert_eq!(call, expected);
            assert_eq!(call.method(), method);
        }
    }

    #[test]
    fn fetch_carries_method_headers_body_and_timeout() {
        let call = wire(json!({"method": "net.fetch", "args": {
            "url": "https://api.example.org/notices",
            "method": "POST",
            "headers": {"Accept": "application/json", "X-Board": "main"},
            "body": "{}",
            "timeoutMs": 30_000,
        }}))
        .expect("合法请求");
        assert_eq!(
            call,
            HostCall::Fetch(FetchRequest {
                url: url("https://api.example.org/notices"),
                method: HttpMethod::Post,
                headers: vec![
                    ("Accept".into(), "application/json".into()),
                    ("X-Board".into(), "main".into()),
                ],
                body: Some("{}".into()),
                timeout: Duration::from_secs(30),
            })
        );
    }

    #[test]
    fn fetch_rejects_forbidden_headers_long_timeouts_and_large_bodies() {
        for header in [
            "Cookie",
            "user-agent",
            "HOST",
            "Te",
            "Proxy-Authorization",
            "sec-fetch-mode",
        ] {
            assert_invalid(wire(json!({"method": "net.fetch", "args": {
                "url": "https://example.org/", "headers": {header: "x"},
            }})));
        }
        assert_invalid(wire(json!({"method": "net.fetch", "args": {
            "url": "https://example.org/", "timeoutMs": 30_001,
        }})));
        assert_invalid(wire(json!({"method": "net.fetch", "args": {
            "url": "https://example.org/", "body": "a".repeat(limits::FETCH_MAX_BODY_BYTES + 1),
        }})));
        assert_invalid(wire(
            json!({"method": "net.fetch", "args": {"url": "https://example.org/", "method": "get"}}),
        ));
        assert_invalid(wire(
            json!({"method": "net.fetch", "args": {"url": "不是网址"}}),
        ));
    }

    #[test]
    fn notify_text_is_limited_and_plain() {
        let at_limit = "字".repeat(limits::NOTIFY_MAX_CHARS);
        assert!(
            wire(json!({"method": "notify", "args": {"level": "info", "text": at_limit}})).is_ok()
        );
        let over = "字".repeat(limits::NOTIFY_MAX_CHARS + 1);
        assert_invalid(wire(
            json!({"method": "notify", "args": {"level": "info", "text": over}}),
        ));
        assert_invalid(wire(
            json!({"method": "notify", "args": {"level": "info", "text": "两行\n文字"}}),
        ));
        assert_invalid(wire(
            json!({"method": "notify", "args": {"level": "loud", "text": "x"}}),
        ));
    }

    #[test]
    fn storage_keys_are_one_to_128_bytes_and_set_needs_a_value() {
        let at_limit = "k".repeat(limits::STORAGE_KEY_MAX_BYTES);
        assert!(
            wire(json!({"method": "storage.get", "args": {"instance": null, "key": at_limit}}))
                .is_ok()
        );
        let over = "k".repeat(limits::STORAGE_KEY_MAX_BYTES + 1);
        assert_invalid(wire(
            json!({"method": "storage.get", "args": {"instance": null, "key": over}}),
        ));
        assert_invalid(wire(
            json!({"method": "storage.delete", "args": {"instance": null, "key": ""}}),
        ));
        assert_invalid(wire(
            json!({"method": "storage.set", "args": {"instance": null, "key": "k"}}),
        ));
        let null_value = wire(
            json!({"method": "storage.set", "args": {"instance": null, "key": "k", "value": null}}),
        );
        assert_eq!(
            null_value,
            Ok(HostCall::StorageSet {
                scope: StorageScope::Global,
                key: "k".into(),
                value: Value::Null
            })
        );
    }

    #[test]
    fn malformed_unknown_and_oversized_requests_are_invalid() {
        assert_invalid(wire(json!({"method": "files.write", "args": {}})));
        assert_invalid(wire(json!({"method": "instances.list"})));
        assert_invalid(wire(json!({"method": "instances.list", "args": []})));
        assert_invalid(wire(
            json!({"method": "instances.list", "args": {"extra": 1}}),
        ));
        assert_invalid(wire(
            json!({"method": "instances.get", "args": {"id": "a", "path": "C:/"}}),
        ));
        assert_invalid(HostCall::from_wire(b"not json"));
        assert_invalid(HostCall::from_wire(&[0xff, 0xfe]));

        let padding = "a".repeat(limits::HOST_CALL_MAX_BYTES);
        let oversized = json!({"method": "storage.set", "args": {"instance": null, "key": "k", "value": padding}});
        assert_invalid(wire(oversized));
    }

    #[test]
    fn host_errors_serialize_with_a_code_tag() {
        assert_eq!(
            serde_json::to_value(HostError::PermissionDenied).unwrap(),
            json!({"code": "permission_denied"})
        );
        assert_eq!(
            serde_json::to_value(HostError::InvalidArgument { reason: "x".into() }).unwrap(),
            json!({"code": "invalid_argument", "reason": "x"})
        );
        assert_eq!(
            serde_json::to_value(HostError::Network {
                kind: "timeout".into()
            })
            .unwrap(),
            json!({"code": "network", "kind": "timeout"})
        );
    }

    #[test]
    fn instance_detail_flattens_into_camel_case() {
        let detail = InstanceDetail {
            info: InstanceInfo {
                id: "atm10".into(),
                name: "ATM10".into(),
                game_version: Some("1.21.1".into()),
                loader: LoaderKind::Neoforge,
                loader_version: None,
            },
            mods: vec![ModInfo {
                file_name: "jei.jar".into(),
                enabled: true,
                name: Some("JEI".into()),
                version: None,
                source: Some(ModSourceInfo {
                    platform: ModPlatform::Curseforge,
                    project_id: "238222".into(),
                }),
            }],
        };
        assert_eq!(
            serde_json::to_value(detail).unwrap(),
            json!({
                "id": "atm10", "name": "ATM10", "gameVersion": "1.21.1", "loader": "neoforge", "loaderVersion": null,
                "mods": [{"fileName": "jei.jar", "enabled": true, "name": "JEI", "version": null,
                          "source": {"platform": "curseforge", "projectId": "238222"}}],
            })
        );
    }
}
