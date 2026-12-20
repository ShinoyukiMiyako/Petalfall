//! 插件系统各模块共用的类型：键值文件、权限键、错误、事件、概览、安装预览与索引快照。
//! 登记表的类型在 [`crate::registry`]，宿主交给插件的实例概况在 [`crate::host`]。

use std::collections::BTreeMap;
use std::path::PathBuf;

use petalfall_base::screen::Screen;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::host::NotifyLevel;
use crate::manifest::{Author, SettingContrib};
use crate::permission::PermissionKind;
use crate::registry::RegistryError;

/// 键值文件（全局与每实例）的格式版本：恒为 1，永不升，只加可选字段。
pub const KV_VERSION: u64 = 1;
/// 面板形状缓存 `cache/shapes.json` 的格式版本。派生数据，读不出就当没有。
pub const SHAPES_VERSION: u64 = 1;

/// 权限键：`network:<主机模式>`、`open_url:<主机模式>`、`instances.read`、`notify`。主机模式是精确主机或 `*.后缀`。
/// 前端收回与重新授予权限、安装预览列新增权限都用它。
pub fn permission_key(kind: PermissionKind, host: Option<&str>) -> String {
    match host {
        Some(host) => format!("{}:{host}", kind.as_str()),
        None => kind.as_str().to_owned(),
    }
}

/// 全局与每实例键值文件：`<数据目录>/plugins/data/<id>/storage.json`、`<实例>/.petalfall/plugins/<id>.json`。
/// 与登记表一样用 `serde_json::to_vec_pretty` 写、经 `petalfall_base::fs::atomic_write` 落盘；不认识的键原样写回。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KvFile {
    pub kv_version: u64,
    #[serde(default)]
    pub values: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl KvFile {
    pub fn empty() -> Self {
        Self {
            kv_version: KV_VERSION,
            values: Map::new(),
            extra: Map::new(),
        }
    }
}

/// `cache/shapes.json`：`{ "shapes_version": 1, "rows": { "<插件 id>/<面板 id>": <行数> } }`。
/// 运行时每次渲染后写，概览读来给首帧占位。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapesFile {
    pub shapes_version: u64,
    #[serde(default)]
    pub rows: BTreeMap<String, u32>,
}

/// [`ShapesFile::rows`] 的键。
pub fn shape_key(plugin_id: &str, panel_id: &str) -> String {
    format!("{plugin_id}/{panel_id}")
}

/// 推给前端的事件，事件名 `petalfall://plugin`。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginEvent {
    Notify {
        plugin_id: String,
        plugin_name: String,
        tone: NotifyLevel,
        text: String,
        screened: Option<Screen>,
    },
    PanelChanged {
        plugin_id: String,
        panel_id: String,
        instance_id: Option<String>,
    },
    RegistryChanged,
    /// reason 取 [`crate::registry::disabled`] 里的值，或 `runtime_off`（远程开关）。
    Disabled {
        plugin_id: String,
        plugin_name: String,
        reason: String,
    },
}

/// [`PluginEvent::Disabled`] 与概览状态里远程开关的取值。
pub const RUNTIME_OFF: &str = "runtime_off";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallFailure {
    Timeout,
    Memory,
    Exception,
    Crashed,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("此构建不含插件系统")]
    Unavailable,
    #[error("插件系统未开启")]
    SystemDisabled,
    #[error("插件运行时已被远程停用")]
    RuntimeSwitchedOff,
    #[error("需要开启开发者模式")]
    DeveloperModeRequired,
    #[error("未安装插件 {id}")]
    NotFound { id: String },
    #[error("插件 {id} 已停用")]
    Disabled { id: String, reason: Option<String> },
    #[error("插件 {id} 未获得权限 {permission}")]
    PermissionDenied { id: String, permission: String },
    #[error("插件包无效：{reason}")]
    PackageInvalid { reason: String },
    #[error("插件签名无效：{0}")]
    SignatureInvalid(#[from] petalfall_base::sign::SignError),
    #[error("插件 {id} 的发布者密钥与已安装版本不一致")]
    PublisherChanged { id: String },
    #[error("插件需要更新版本的落樱：{reason}")]
    NeedsNewerLauncher { reason: String },
    #[error("插件 {id} 已被撤回")]
    Revoked { id: String, malicious: bool },
    #[error("插件调用失败：{message}")]
    CallFailed {
        id: String,
        failure: CallFailure,
        message: String,
    },
    #[error("插件给出的界面无效：{reason}")]
    InvalidView { id: String, reason: String },
    #[error("插件索引不可用：{reason}")]
    IndexUnavailable { reason: String },
    /// 安装预览超过保留时间，或换了一次启动：暂存的包已经不在。
    #[error("参数无效：安装预览已过期，请重新选择插件")]
    PreviewExpired,
    /// 动手之前登记表里的这个插件被别的操作改过。
    #[error("参数无效：插件 {id} 刚刚有变化，请重试")]
    Changed { id: String },
    #[error("参数无效：{0}")]
    InvalidArgument(String),
    #[error(transparent)]
    Base(#[from] petalfall_base::Error),
    #[error("读写 {path} 失败：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl From<RegistryError> for PluginError {
    fn from(err: RegistryError) -> Self {
        let invalid_data = |path, reason: String| Self::Io {
            path,
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, reason),
        };
        match err {
            RegistryError::Io { path, source } => Self::Io { path, source },
            RegistryError::Write(base) => Self::Base(base),
            // 只有读表会报这两种；启动时经 load_or_recover 改名留存，走到这里是别处直接读了坏表。
            RegistryError::Malformed { path, reason } => invalid_data(path, reason),
            RegistryError::UnsupportedVersion { path, found } => {
                invalid_data(path, format!("格式版本 {found} 不受支持"))
            }
        }
    }
}

/// 概览里每个插件的状态。`Disabled` 是用户自己关的；其余非 `Ok` 取值对应登记表的停用原因或远程开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStatus {
    Ok,
    Disabled,
    Crashed,
    RevokedMalicious,
    RevokedDefect,
    NeedsNewerLauncher,
    DeveloperModeOff,
    RuntimeOff,
}

/// 「插件」分区与命令面板、扩展标签读的全貌。不可用的构建 `available` 为假、列表为空。
#[derive(Debug, Clone, PartialEq)]
pub struct Overview {
    pub available: bool,
    pub system_enabled: bool,
    pub developer_mode: bool,
    pub api_level: u32,
    pub experimental: bool,
    /// plugins.json 无法解析，已改名留存、按空登记表继续。
    pub registry_recovered: bool,
    pub runtime_off: bool,
    /// Unix 毫秒；从没取到过索引为 None。
    pub index_updated_at: Option<u64>,
    pub plugins: Vec<PluginSummary>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    /// 读不出清单的原因。有它时名字用 id 顶替，简介为空，权限、贡献与设置项都是空的。
    pub manifest_error: Option<String>,
    pub version: String,
    pub previous_version: Option<String>,
    /// [`crate::registry::source`] 里的取值；来源不认识的插件不进概览。
    pub source: String,
    /// 128 位指纹，4 位一组；文件夹来源与未签名包为 None。
    pub publisher_fingerprint: Option<String>,
    pub license: String,
    pub repository: Option<String>,
    pub enabled: bool,
    pub status: PluginStatus,
    pub has_icon: bool,
    pub has_code: bool,
    pub permissions: Vec<PermissionView>,
    pub pending_update: Option<PendingUpdateView>,
    /// 索引里有本机够得着的更高版本；没有为 None。
    pub update_available: Option<String>,
    pub contributions: ContributionsView,
    /// 每个声明的设置项的当前值；没存过或存的类型对不上时取清单默认值。
    pub settings_values: Map<String, Value>,
}

/// 一项权限：network、open_url 每个主机一项，另外两种各一项。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionView {
    /// [`permission_key`] 的写法。
    pub key: String,
    pub kind: PermissionKind,
    /// network、open_url 的主机模式；其余为 None。
    pub host: Option<String>,
    /// 作者写的理由；过滤命中设备码时为空串。
    pub reason: String,
    pub granted: bool,
    /// 带通配的主机。
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingUpdateView {
    pub version: String,
    pub added_permissions: Vec<PermissionView>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContributionsView {
    pub commands: Vec<CommandView>,
    pub panels: Vec<PanelView>,
    pub settings: Vec<SettingContrib>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandView {
    pub id: String,
    pub title: String,
    pub keywords: Vec<String>,
    /// 纯声明的打开网址命令；带代码的为 None。
    pub open_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PanelView {
    pub id: String,
    pub title: String,
    pub estimated_rows: u8,
    /// 上次渲染记下的行数；没渲染过为 None。
    pub shape_rows: Option<u32>,
}

/// 安装前给用户看的预览。暂存 10 分钟，凭 `token` 安装。
#[derive(Debug, Clone, PartialEq)]
pub struct InstallPreview {
    pub token: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub authors: Vec<Author>,
    pub license: String,
    pub repository: Option<String>,
    pub source: String,
    pub signed: bool,
    pub publisher_fingerprint: Option<String>,
    /// 同 id 已装的版本；新装为 None。
    pub installed_version: Option<String>,
    pub permissions: Vec<PermissionView>,
    /// 相对已授予集合新增的权限键；新装时等于全部。
    pub added_permissions: Vec<String>,
    /// 读类权限与联网（含 open_url）同时出现。
    pub reads_and_sends: bool,
    pub has_code: bool,
}

/// 验过签的索引。缓存与网络取到的都是这一份形状。
#[derive(Debug, Clone, PartialEq)]
pub struct IndexSnapshot {
    /// 可信注释里的 `serial`，单调递增。
    pub serial: u64,
    /// 索引生成时刻（Unix 毫秒）。
    pub generated_at: u64,
    /// 这份索引是什么时候从网络取到的（Unix 毫秒）；从缓存重验得来的取缓存当初的取得时刻。
    pub fetched_at: u64,
    /// 这次没取到，用的是缓存。
    pub stale: bool,
    pub entries: Vec<IndexEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    /// minisign 公钥的 base64 行。
    pub publisher_key: String,
    pub repository: Option<String>,
    pub license: String,
    pub versions: Vec<IndexVersion>,
}

impl IndexEntry {
    /// 接口级别不超过 `api_level` 的版本里最高的一个。
    pub fn latest_reachable(&self, api_level: u32) -> Option<&IndexVersion> {
        self.versions
            .iter()
            .filter(|version| version.api <= api_level)
            .max_by(|a, b| a.version.cmp(&b.version))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexVersion {
    /// 所属插件的 id。
    pub id: String,
    pub version: semver::Version,
    pub api: u32,
    /// Unix 毫秒。
    pub published_at: u64,
    /// 包的 sha256，十六进制小写。
    pub sha256: String,
    pub size: u64,
    /// 下载地址，按顺序尝试；只会指向编进程序的白名单主机。
    pub urls: Vec<String>,
}

/// 插件索引浏览页的全貌。
#[derive(Debug, Clone, PartialEq)]
pub struct IndexView {
    /// Unix 毫秒；从没取到过为 None。
    pub updated_at: Option<u64>,
    pub stale: bool,
    pub entries: Vec<IndexEntryView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntryView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub license: String,
    pub repository: Option<String>,
    pub publisher_fingerprint: String,
    /// 本机接口级别够得着的最高版本；一个都够不着为 None。
    pub latest: Option<IndexLatest>,
    pub needs_newer_launcher: bool,
    pub installed_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexLatest {
    pub version: String,
    pub api: u32,
    pub published_at: u64,
    pub size: u64,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn permission_keys() {
        assert_eq!(
            permission_key(PermissionKind::Network, Some("api.example.org")),
            "network:api.example.org"
        );
        assert_eq!(
            permission_key(PermissionKind::OpenUrl, Some("*.example.org")),
            "open_url:*.example.org"
        );
        assert_eq!(
            permission_key(PermissionKind::InstancesRead, None),
            "instances.read"
        );
        assert_eq!(permission_key(PermissionKind::Notify, None), "notify");
    }

    #[test]
    fn events_serialize_with_a_kind_tag() {
        assert_eq!(
            serde_json::to_value(PluginEvent::Notify {
                plugin_id: "org.example.a".into(),
                plugin_name: "公告板".into(),
                tone: NotifyLevel::Warning,
                text: "x".into(),
                screened: Some(Screen::RunCommand),
            })
            .unwrap(),
            json!({"kind": "notify", "plugin_id": "org.example.a", "plugin_name": "公告板",
                   "tone": "warning", "text": "x", "screened": "run_command"})
        );
        assert_eq!(
            serde_json::to_value(PluginEvent::RegistryChanged).unwrap(),
            json!({"kind": "registry_changed"})
        );
        assert_eq!(
            serde_json::to_value(PluginEvent::PanelChanged {
                plugin_id: "org.example.a".into(),
                panel_id: "board".into(),
                instance_id: None,
            })
            .unwrap(),
            json!({"kind": "panel_changed", "plugin_id": "org.example.a", "panel_id": "board", "instance_id": null})
        );
        assert_eq!(
            serde_json::to_value(PluginEvent::Disabled {
                plugin_id: "org.example.a".into(),
                plugin_name: "公告板".into(),
                reason: RUNTIME_OFF.into(),
            })
            .unwrap(),
            json!({"kind": "disabled", "plugin_id": "org.example.a", "plugin_name": "公告板", "reason": "runtime_off"})
        );
    }

    #[test]
    fn latest_reachable_skips_versions_above_the_api_level() {
        let version = |v: &str, api: u32| IndexVersion {
            id: "org.example.a".into(),
            version: semver::Version::parse(v).unwrap(),
            api,
            published_at: 0,
            sha256: String::new(),
            size: 0,
            urls: vec![],
        };
        let entry = IndexEntry {
            id: "org.example.a".into(),
            name: "A".into(),
            description: String::new(),
            publisher_key: String::new(),
            repository: None,
            license: "MIT".into(),
            versions: vec![
                version("1.10.0", 1),
                version("1.9.0", 1),
                version("2.0.0", 2),
            ],
        };
        assert_eq!(
            entry.latest_reachable(1).map(|v| v.version.to_string()),
            Some("1.10.0".to_owned())
        );
        assert_eq!(
            entry.latest_reachable(2).map(|v| v.version.to_string()),
            Some("2.0.0".to_owned())
        );
        assert_eq!(entry.latest_reachable(0), None);
    }
}
