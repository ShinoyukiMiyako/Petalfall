//! 权限模型：第一版的 4 种权限、主机名模式、用户的授权与每次宿主调用的判定，以及永远不给的名单。
//!
//! 清单 `permissions` 的规则：每项 `{kind, hosts?, reason}`；`kind` 落在 [`NEVER_GRANTED`] 判 `NeverGranted`
//! （先于「不认识」判），不认识判 `UnknownPermission`；对象里除 `kind`、`hosts`、`reason` 外的键判
//! `UnknownPermissionKey`；同一 `kind` 出现两次判 `DuplicatePermission`；`hosts` 至多 16 项。
//! 命令的 `open_url` 主机必须被 `open_url` 权限的 `hosts` 覆盖，否则 `UndeclaredOpenUrlHost`。
//!
//! [`Grants::check`] 的规则：
//!
//! | 调用 | 需要 |
//! | --- | --- |
//! | `Notify` | `notify` |
//! | `OpenUrl` | `open_url` 授予非空，且 `check_url(url, &open_url)` 通过 |
//! | `Fetch` | `network` 授予非空，且 `check_url(url, &network)` 通过 |
//! | `InstancesList`、`InstanceGet` | `instances_read` |
//! | 存储，`scope == Global` | 不需要 |
//! | 存储，`scope == Instance(id)` | `id` 等于 `caller.instance_id`，或有 `instances_read`（否则插件可以拿存储试探有哪些实例名） |
//! | `SettingsGet`、`SettingsAll` | 不需要 |
//!
//! 不满足的一律 `HostError::PermissionDenied`，宿主看不到这次调用。

use serde_json::Value;

use crate::host::{CallerInfo, HostCall, HostError, StorageScope};
use crate::manifest::{ManifestError, text_problem};

const HOSTS_MAX: usize = 16;
const REASON_MAX_CHARS: usize = 100;
const DECL_KEYS: &[&str] = &["kind", "hosts", "reason"];

/// DNS 名的总长与每段长度上限（RFC 1035）。
const DNS_NAME_MAX_BYTES: usize = 253;
const DNS_LABEL_MAX_BYTES: usize = 63;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PermissionKind {
    Network,
    InstancesRead,
    Notify,
    OpenUrl,
}

impl PermissionKind {
    pub const ALL: [Self; 4] = [
        Self::Network,
        Self::InstancesRead,
        Self::Notify,
        Self::OpenUrl,
    ];

    /// 清单里的写法：network、instances.read、notify、open_url。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::InstancesRead => "instances.read",
            Self::Notify => "notify",
            Self::OpenUrl => "open_url",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == s)
    }

    /// network 与 open_url 必须带非空的 hosts，另外两种不许带。
    pub fn takes_hosts(self) -> bool {
        matches!(self, Self::Network | Self::OpenUrl)
    }
}

/// 落樱永远不给的权限。清单里出现就以 NeverGranted 拒装，说明「不提供」而不是「需要更新」。
/// 任何以后新增的权限名与能力名都不得落在这里（测试钉住两者不相交）。
pub const NEVER_GRANTED: &[&str] = &[
    "account.token",
    "account.uuid",
    "account.credentials",
    "config.write",
    "java.path",
    "launch.args",
    "jvm.args",
    "process.spawn",
    "native.load",
    "files.write",
    "mods.install",
    "logs.read",
    "plugins.data",
    "ipc",
];

/// 主机模式。Exact 精确匹配；Suffix 存不带「*.」的后缀，匹配它的任意层子域、不匹配后缀本身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPattern {
    Exact(String),
    Suffix(String),
}

impl HostPattern {
    /// 只收小写 ASCII 的 DNS 名（作者自己写 punycode）；`*.` 只能出现在开头且后缀至少两段；
    /// 不收 IP 字面量、端口、`localhost`、裸 `*`。
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.strip_prefix("*.") {
            Some(suffix) => {
                dns_name(suffix)?;
                // 只有一段的后缀等于放行整个顶级域。
                if !suffix.contains('.') {
                    return Err("通配的后缀至少需要两段".to_owned());
                }
                Ok(Self::Suffix(suffix.to_owned()))
            }
            None => {
                dns_name(s)?;
                Ok(Self::Exact(s.to_owned()))
            }
        }
    }

    /// `host` 取自解析后的网址（[`url::Url::host_str`]），已是小写与 punycode；这里仍按 DNS 的规矩忽略大小写。
    pub fn matches(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        match self {
            Self::Exact(name) => host == *name,
            Self::Suffix(suffix) => host
                .strip_suffix(suffix.as_str())
                .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.')),
        }
    }

    pub fn is_wildcard(&self) -> bool {
        matches!(self, Self::Suffix(_))
    }
}

/// 不带通配的 DNS 名是否可以写进主机模式。
fn dns_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("主机名为空".to_owned());
    }
    if name.contains('*') {
        return Err("通配符只能以「*.」的形式出现在开头".to_owned());
    }
    if name.starts_with('[') {
        return Err("不允许 IP 地址".to_owned());
    }
    if name.contains(':') {
        return Err("不得带端口".to_owned());
    }
    if !name.is_ascii() {
        return Err("国际化域名需要写成 punycode".to_owned());
    }
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err("需要使用小写".to_owned());
    }
    if name.len() > DNS_NAME_MAX_BYTES {
        return Err(format!("长度不得超过 {DNS_NAME_MAX_BYTES} 字节"));
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > DNS_LABEL_MAX_BYTES {
            return Err(format!(
                "每段长度需要在 1 至 {DNS_LABEL_MAX_BYTES} 字节之间"
            ));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("只能包含小写字母、数字、连字符与点".to_owned());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("每段的首尾不得是连字符".to_owned());
        }
    }
    let last = name.rsplit('.').next().expect("split 至少产出一段");
    if is_numeric_label(last) {
        return Err("不允许 IP 地址".to_owned());
    }
    if last == "localhost" {
        return Err("不允许 localhost".to_owned());
    }
    Ok(())
}

/// 网址解析器把最后一段是数字（十进制或 0x 开头的十六进制）的主机当成 IPv4 地址，
/// 这样的模式永远匹配不到域名，只能是想写 IP。
fn is_numeric_label(label: &str) -> bool {
    match label.strip_prefix("0x") {
        Some(hex) => hex.bytes().all(|b| b.is_ascii_hexdigit()),
        None => label.bytes().all(|b| b.is_ascii_digit()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDecl {
    pub kind: PermissionKind,
    pub hosts: Vec<HostPattern>,
    /// 作者写的理由，必填，1 至 100 字。
    pub reason: String,
}

/// 解析清单的 `permissions`（键不在时为 `None`）。规则见模块文档。
pub(crate) fn parse_decls(value: Option<&Value>) -> Result<Vec<PermissionDecl>, ManifestError> {
    let items = match value {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => {
            return Err(ManifestError::WrongType {
                field: "permissions".to_owned(),
            });
        }
    };
    let mut decls: Vec<PermissionDecl> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let decl = parse_decl(index, item)?;
        if decls.iter().any(|seen| seen.kind == decl.kind) {
            return Err(ManifestError::DuplicatePermission {
                kind: decl.kind.as_str().to_owned(),
            });
        }
        decls.push(decl);
    }
    Ok(decls)
}

fn parse_decl(index: usize, item: &Value) -> Result<PermissionDecl, ManifestError> {
    let field = format!("permissions[{index}]");
    let obj = item.as_object().ok_or_else(|| ManifestError::WrongType {
        field: field.clone(),
    })?;
    let name = obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| ManifestError::WrongType {
            field: format!("{field}.kind"),
        })?;
    // 永远不给的名字先判：它们不是「这一版还不认识」，更新落樱也装不了。
    if NEVER_GRANTED.contains(&name) {
        return Err(ManifestError::NeverGranted {
            kind: name.to_owned(),
        });
    }
    let kind = PermissionKind::parse(name).ok_or_else(|| ManifestError::UnknownPermission {
        kind: name.to_owned(),
    })?;
    if let Some(key) = obj.keys().find(|key| !DECL_KEYS.contains(&key.as_str())) {
        return Err(ManifestError::UnknownPermissionKey {
            kind: name.to_owned(),
            key: key.clone(),
        });
    }
    let invalid = |reason: String| ManifestError::InvalidPermission {
        kind: name.to_owned(),
        reason,
    };

    let hosts = match (kind.takes_hosts(), obj.get("hosts")) {
        (true, Some(Value::Array(raw))) => {
            if raw.is_empty() || raw.len() > HOSTS_MAX {
                return Err(invalid(format!("hosts 需要有 1 至 {HOSTS_MAX} 项")));
            }
            raw.iter()
                .map(|host| {
                    let host = host
                        .as_str()
                        .ok_or_else(|| invalid("hosts 需要是字符串数组".to_owned()))?;
                    HostPattern::parse(host)
                        .map_err(|reason| invalid(format!("主机 {host} 无效：{reason}")))
                })
                .collect::<Result<Vec<_>, _>>()?
        }
        (true, Some(_)) => return Err(invalid("hosts 需要是字符串数组".to_owned())),
        (true, None) => return Err(invalid("缺少 hosts".to_owned())),
        (false, None) => Vec::new(),
        (false, Some(_)) => return Err(invalid("此权限不接受 hosts".to_owned())),
    };

    let reason = obj
        .get("reason")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("reason 需要是字符串".to_owned()))?;
    if let Some(problem) = text_problem(reason, REASON_MAX_CHARS) {
        return Err(invalid(format!("reason {problem}")));
    }

    Ok(PermissionDecl {
        kind,
        hosts,
        reason: reason.to_owned(),
    })
}

/// 用户实际授予的权限。清单声明是上限，这里是实际值；每个宿主调用在入口判。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grants {
    pub network: Vec<HostPattern>,
    pub open_url: Vec<HostPattern>,
    pub instances_read: bool,
    pub notify: bool,
}

impl Grants {
    /// 安装时用户同意了清单声明的全部权限。
    pub fn all_declared(decls: &[PermissionDecl]) -> Self {
        let mut grants = Self::default();
        for decl in decls {
            match decl.kind {
                PermissionKind::Network => grants.network = decl.hosts.clone(),
                PermissionKind::OpenUrl => grants.open_url = decl.hosts.clone(),
                PermissionKind::InstancesRead => grants.instances_read = true,
                PermissionKind::Notify => grants.notify = true,
            }
        }
        grants
    }

    /// 用户在详情页收回一项。
    pub fn revoke(&mut self, kind: PermissionKind) {
        match kind {
            PermissionKind::Network => self.network.clear(),
            PermissionKind::OpenUrl => self.open_url.clear(),
            PermissionKind::InstancesRead => self.instances_read = false,
            PermissionKind::Notify => self.notify = false,
        }
    }

    /// 判一次宿主调用，规则见模块文档。
    pub fn check(&self, caller: &CallerInfo, call: &HostCall) -> Result<(), HostError> {
        // 网址类的「授予非空」不单独判：主机列表为空时 check_url 必然拒绝。
        let allowed = match call {
            HostCall::Notify { .. } => self.notify,
            HostCall::OpenUrl { url } => check_url(url, &self.open_url).is_ok(),
            HostCall::Fetch(request) => check_url(&request.url, &self.network).is_ok(),
            HostCall::InstancesList | HostCall::InstanceGet { .. } => self.instances_read,
            HostCall::StorageGet { scope, .. }
            | HostCall::StorageSet { scope, .. }
            | HostCall::StorageDelete { scope, .. }
            | HostCall::StorageKeys { scope } => match scope {
                StorageScope::Global => true,
                StorageScope::Instance(id) => {
                    caller.instance_id.as_deref() == Some(id.as_str()) || self.instances_read
                }
            },
            HostCall::SettingsGet { .. } | HostCall::SettingsAll => true,
        };
        if allowed {
            Ok(())
        } else {
            Err(HostError::PermissionDenied)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UrlDenied {
    #[error("网址无法解析")]
    Malformed,
    #[error("只允许 https")]
    NotHttps,
    #[error("网址不得带用户名或口令")]
    HasCredentials,
    #[error("不允许 IP 地址")]
    IpLiteral,
    #[error("主机 {host} 不在允许范围内")]
    HostNotAllowed { host: String },
}

/// net.fetch 与 open_url 共用的网址判定。解析后的地址落在内网段的检查要等真实的联网出口。
pub fn check_url(url: &url::Url, allowed: &[HostPattern]) -> Result<(), UrlDenied> {
    if url.scheme() != "https" {
        return Err(UrlDenied::NotHttps);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlDenied::HasCredentials);
    }
    match url.host() {
        None => Err(UrlDenied::Malformed),
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => Err(UrlDenied::IpLiteral),
        Some(url::Host::Domain(host)) => {
            if allowed.iter().any(|pattern| pattern.matches(host)) {
                Ok(())
            } else {
                Err(UrlDenied::HostNotAllowed {
                    host: host.to_owned(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_kind_round_trips_through_its_manifest_name() {
        let names: Vec<&str> = PermissionKind::ALL
            .iter()
            .map(|kind| kind.as_str())
            .collect();
        assert_eq!(names, ["network", "instances.read", "notify", "open_url"]);
        for kind in PermissionKind::ALL {
            assert_eq!(PermissionKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(PermissionKind::parse("Network"), None);
        assert_eq!(PermissionKind::parse("instances"), None);
        assert_eq!(PermissionKind::parse("files.write"), None);
    }

    #[test]
    fn only_network_and_open_url_take_hosts() {
        let with_hosts: Vec<PermissionKind> = PermissionKind::ALL
            .into_iter()
            .filter(|k| k.takes_hosts())
            .collect();
        assert_eq!(
            with_hosts,
            [PermissionKind::Network, PermissionKind::OpenUrl]
        );
    }
}
