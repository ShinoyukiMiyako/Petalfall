//! 界面描述：插件交出的界面树与它的校验。宿主照树代绘，插件写不出任意标记与颜色。
//!
//! 界面规则（冻结）：先查字节数（[`crate::limits::VIEW_MAX_BYTES`]）再解析；节点数（列表项、键值项各算一个节点）
//! 不超过 [`crate::limits::VIEW_MAX_NODES`]，深度不超过 [`crate::limits::VIEW_MAX_DEPTH`]；任何字符串不超过
//! [`crate::limits::VIEW_MAX_STRING_BYTES`]；`text` 与 `markdown` 允许 `\n`，其余字符串不许换行；所有字符串不许含
//! C0（`\n`、`\t` 除外）、C1 控制字符与双向文字控制符；`action` 形如 `^[a-z0-9][a-z0-9_.-]{0,63}$`，`payload`
//! 序列化后不超过 [`crate::limits::EVENT_PAYLOAD_MAX_BYTES`]；`openUrl` 只收 https 且主机被 `open_url_hosts` 覆盖；
//! `progress.value` 在 `[0, 1]` 或为 null；同一父节点下的 `key` 不重复（列表项的 `key` 必填且在列表内唯一）。
//! 错误里的 `path` 写成 `root.children[3].items[1]` 这种形式，供插件日志定位。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gap {
    Tight,
    #[default]
    Normal,
    Loose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RowAlign {
    #[default]
    Start,
    Center,
    End,
    Between,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextRole {
    #[default]
    Body,
    Secondary,
    Heading,
}

/// 语义语气，渲染时映射到落樱自己的组件；插件写不出颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Info,
    Positive,
    Caution,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ButtonVariant {
    Primary,
    #[default]
    Secondary,
    Quiet,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KvItem {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItem {
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// 只能是 badge 或 button。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailing: Option<Box<ViewNode>>,
}

/// 插件交出的界面树。不认识的属性忽略（序列化回去时就没了），不认识的节点类型整份无效。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum ViewNode {
    Column {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default)]
        gap: Gap,
        children: Vec<ViewNode>,
    },
    Row {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default)]
        gap: Gap,
        #[serde(default)]
        align: RowAlign,
        #[serde(default)]
        wrap: bool,
        children: Vec<ViewNode>,
    },
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        text: String,
        #[serde(default)]
        role: TextRole,
        #[serde(default)]
        tone: Tone,
        #[serde(default)]
        emphasis: bool,
    },
    Kv {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        items: Vec<KvItem>,
    },
    /// action 与 openUrl 恰好一个。
    Button {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        #[serde(default)]
        variant: ButtonVariant,
        #[serde(default)]
        disabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        open_url: Option<String>,
    },
    Badge {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    Banner {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        tone: Tone,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// value 为 null 表示不确定进度。
    Progress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default)]
        value: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default)]
        tone: Tone,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        items: Vec<ListItem>,
    },
    Empty {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Divider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    /// 受限 Markdown；不显示图片，链接一律经宿主确认框。
    Note {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        markdown: String,
    },
}

pub struct ViewContext<'a> {
    /// 清单里 open_url 权限声明的主机（不是授予值：收回后点击时由宿主拒绝）。
    pub open_url_hosts: &'a [crate::permission::HostPattern],
}

/// 校验过的界面。`to_json` 是去掉了未知属性的规范 JSON，原样交给前端。
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedView {
    root: ViewNode,
    node_count: usize,
}

impl ValidatedView {
    pub fn root(&self) -> &ViewNode {
        &self.root
    }

    pub fn node_count(&self) -> usize {
        self.node_count
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(&self.root).expect("界面节点总能序列化")
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ViewError {
    #[error("界面描述超过 {max} 字节", max = crate::limits::VIEW_MAX_BYTES)]
    TooLarge,
    #[error("界面描述无法解析：{reason}")]
    Malformed { reason: String },
    #[error("界面节点超过 {max} 个", max = crate::limits::VIEW_MAX_NODES)]
    TooManyNodes,
    #[error("界面嵌套超过 {max} 层", max = crate::limits::VIEW_MAX_DEPTH)]
    TooDeep,
    #[error("{path} 的文字过长")]
    StringTooLong { path: String },
    #[error("{path} 含有不允许的控制字符")]
    ControlCharacter { path: String },
    #[error("{path} 的 action 不合规")]
    InvalidAction { path: String },
    #[error("{path} 的 payload 过大")]
    PayloadTooLarge { path: String },
    #[error("{path} 的按钮必须恰好有 action 与 openUrl 之一")]
    ButtonTarget { path: String },
    #[error("{path} 打开的网址不在声明的范围内")]
    OpenUrlNotAllowed { path: String },
    #[error("{path} 的进度不在 0 到 1 之间")]
    ProgressOutOfRange { path: String },
    #[error("{path} 的列表尾部只能是徽标或按钮")]
    InvalidTrailing { path: String },
    #[error("{path} 下的 key 重复：{key}")]
    DuplicateKey { path: String, key: String },
}

/// 先查字节数，再反序列化成 [`ViewNode`]，再遍历查节点数、深度、字符串、按钮目标、网址主机、进度范围、
/// 列表尾部与 key 重复。
pub fn validate_view(bytes: &[u8], ctx: &ViewContext<'_>) -> Result<ValidatedView, ViewError> {
    // 占位：校验尚未实现，任何界面都判无效。
    let _ = (bytes, ctx);
    Err(ViewError::Malformed {
        reason: "界面校验尚未实现".to_owned(),
    })
}
