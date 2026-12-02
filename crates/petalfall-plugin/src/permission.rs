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

use crate::host::{CallerInfo, HostCall, HostError};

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
        // 占位：校验尚未实现，一律拒绝。
        let _ = s;
        Err("主机模式的校验尚未实现".to_owned())
    }

    pub fn matches(&self, host: &str) -> bool {
        // 占位：匹配尚未实现，一律不匹配，宁可少放行。
        let _ = host;
        false
    }

    pub fn is_wildcard(&self) -> bool {
        matches!(self, Self::Suffix(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDecl {
    pub kind: PermissionKind,
    pub hosts: Vec<HostPattern>,
    /// 作者写的理由，必填，1 至 100 字。
    pub reason: String,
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
        // 占位：尚未实现，什么都不授予，宁可少给。
        let _ = decls;
        Self::default()
    }

    /// 用户在详情页收回一项。
    pub fn revoke(&mut self, kind: PermissionKind) {
        // 占位：尚未实现，收回全部授权，宁可少给。
        let _ = kind;
        *self = Self::default();
    }

    /// 判一次宿主调用，规则见模块文档。
    pub fn check(&self, caller: &CallerInfo, call: &HostCall) -> Result<(), HostError> {
        // 占位：判定尚未实现，一律拒绝。
        let _ = (caller, call);
        Err(HostError::PermissionDenied)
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
    // 占位：判定尚未实现，一律拒绝。
    let _ = allowed;
    match url.host_str() {
        Some(host) => Err(UrlDenied::HostNotAllowed {
            host: host.to_owned(),
        }),
        None => Err(UrlDenied::Malformed),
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
