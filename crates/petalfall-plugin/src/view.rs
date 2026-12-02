//! 界面描述：插件交出的界面树与它的校验。宿主照树代绘，插件写不出任意标记与颜色。
//!
//! 界面规则（冻结）：先查字节数（[`crate::limits::VIEW_MAX_BYTES`]）再解析；节点数（列表项、键值项各算一个节点）
//! 不超过 [`crate::limits::VIEW_MAX_NODES`]，深度不超过 [`crate::limits::VIEW_MAX_DEPTH`]；任何字符串不超过
//! [`crate::limits::VIEW_MAX_STRING_BYTES`]；`text` 与 `markdown` 允许 `\n`，其余字符串不许换行；所有字符串不许含
//! C0（`\n`、`\t` 除外）、C1 控制字符与双向文字控制符；`action` 形如 `^[a-z0-9][a-z0-9_.-]{0,63}$`，`payload`
//! 序列化后不超过 [`crate::limits::EVENT_PAYLOAD_MAX_BYTES`]；`openUrl` 只收 https 且主机被 `open_url_hosts` 覆盖；
//! `progress.value` 在 `[0, 1]` 或为 null；同一父节点下的 `key` 不重复（列表项的 `key` 必填且在列表内唯一）。
//! 错误里的 `path` 写成 `root.children[3].items[1]` 这种形式，供插件日志定位。
//!
//! 上面几条在实现里的口径：
//!
//! - 深度只数界面节点的嵌套：根是第 1 层，容器的子节点与列表项的 `trailing` 比所在节点深一层；
//!   列表项、键值项计入节点数，但不另占一层。
//! - 先量节点数与深度再查内容，超限的界面不再逐个看字符串。
//! - 允许 `\n` 的是名为 `text` 的属性（文本、徽标、横幅、空态）与 `markdown`；`\r`、U+2028、U+2029
//!   在哪都不收，渲染一侧只需按 `\n` 断行。
//! - 控制字符按 Unicode 的 Cc 类判（C0、DEL、C1），`\t` 与上一条的 `\n` 除外。
//! - 字符串规则针对要显示的文字；`payload` 不显示、只回传给插件，只限它序列化后的总长。
//! - 解析不了的 `openUrl` 同样判 `OpenUrlNotAllowed`；网址规则与 `net.fetch` 共用
//!   [`crate::permission::check_url`]。
//! - 错误定位到具体属性时路径带上属性名，例如 `root.children[0].label`。

use std::collections::HashSet;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::limits::{
    EVENT_PAYLOAD_MAX_BYTES, VIEW_MAX_BYTES, VIEW_MAX_DEPTH, VIEW_MAX_NODES, VIEW_MAX_STRING_BYTES,
};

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
    /// value 缺省或为 null 表示不确定进度。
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
    if bytes.len() > VIEW_MAX_BYTES {
        return Err(ViewError::TooLarge);
    }
    let root: ViewNode = serde_json::from_slice(bytes).map_err(|error| ViewError::Malformed {
        reason: error.to_string(),
    })?;
    let node_count = measure(&root)?;
    check_node(&root, &mut Path::root(), ctx)?;
    Ok(ValidatedView { root, node_count })
}

/// 数节点并量深度，任一超限即停，不必走完一棵过大的树。
fn measure(root: &ViewNode) -> Result<usize, ViewError> {
    let mut count = 0usize;
    let mut pending = vec![(root, 1usize)];
    while let Some((node, depth)) = pending.pop() {
        if depth > VIEW_MAX_DEPTH {
            return Err(ViewError::TooDeep);
        }
        count += 1;
        match node {
            ViewNode::Column { children, .. } | ViewNode::Row { children, .. } => {
                pending.extend(children.iter().map(|child| (child, depth + 1)));
            }
            ViewNode::Kv { items, .. } => count += items.len(),
            ViewNode::List { items, .. } => {
                count += items.len();
                pending.extend(
                    items
                        .iter()
                        .filter_map(|item| item.trailing.as_deref())
                        .map(|trailing| (trailing, depth + 1)),
                );
            }
            ViewNode::Text { .. }
            | ViewNode::Button { .. }
            | ViewNode::Badge { .. }
            | ViewNode::Banner { .. }
            | ViewNode::Progress { .. }
            | ViewNode::Empty { .. }
            | ViewNode::Divider { .. }
            | ViewNode::Note { .. } => {}
        }
        if count > VIEW_MAX_NODES {
            return Err(ViewError::TooManyNodes);
        }
    }
    Ok(count)
}

/// 错误定位用的路径。进子节点时追加一段、出来时截回，整棵树共用一块缓冲。
struct Path(String);

impl Path {
    fn root() -> Self {
        Self("root".to_owned())
    }

    fn within<R>(
        &mut self,
        segment: std::fmt::Arguments<'_>,
        check: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let len = self.0.len();
        self.0.write_fmt(segment).expect("写进 String 不会失败");
        let result = check(self);
        self.0.truncate(len);
        result
    }

    fn here(&self) -> String {
        self.0.clone()
    }

    fn field(&self, name: &str) -> String {
        format!("{}.{name}", self.0)
    }
}

fn check_node(node: &ViewNode, path: &mut Path, ctx: &ViewContext<'_>) -> Result<(), ViewError> {
    if let Some(key) = key_of(node) {
        single_line(key, path, "key")?;
    }
    match node {
        ViewNode::Column { children, .. } | ViewNode::Row { children, .. } => {
            for (index, child) in children.iter().enumerate() {
                path.within(format_args!(".children[{index}]"), |path| {
                    check_node(child, path, ctx)
                })?;
            }
            // 放在子节点之后：重复的 key 要写进错误，先确认它本身干净。
            unique_keys(children.iter().filter_map(key_of), path)?;
        }
        ViewNode::Text { text, .. } | ViewNode::Badge { text, .. } => {
            multi_line(text, path, "text")?;
        }
        ViewNode::Kv { items, .. } => {
            for (index, item) in items.iter().enumerate() {
                path.within(format_args!(".items[{index}]"), |path| {
                    single_line(&item.label, path, "label")?;
                    single_line(&item.value, path, "value")
                })?;
            }
        }
        ViewNode::Button {
            label,
            action,
            payload,
            open_url,
            ..
        } => {
            single_line(label, path, "label")?;
            match (action, open_url) {
                (Some(action), None) => {
                    // 这个格式只收 ASCII 小写字母、数字与 `_.-`，长度与字符的通用规则都被它涵盖。
                    if !is_valid_action(action) {
                        return Err(ViewError::InvalidAction { path: path.here() });
                    }
                }
                (None, Some(url)) => {
                    // 先按单行查：网址解析会悄悄去掉其中的换行与制表符，查晚了就看不见。
                    single_line(url, path, "openUrl")?;
                    if !is_open_url_allowed(url, ctx) {
                        return Err(ViewError::OpenUrlNotAllowed { path: path.here() });
                    }
                }
                _ => return Err(ViewError::ButtonTarget { path: path.here() }),
            }
            if let Some(payload) = payload {
                let size = serde_json::to_vec(payload)
                    .expect("JSON 值总能序列化")
                    .len();
                if size > EVENT_PAYLOAD_MAX_BYTES {
                    return Err(ViewError::PayloadTooLarge { path: path.here() });
                }
            }
        }
        ViewNode::Banner { title, text, .. } | ViewNode::Empty { title, text, .. } => {
            single_line(title, path, "title")?;
            if let Some(text) = text {
                multi_line(text, path, "text")?;
            }
        }
        ViewNode::Progress { value, label, .. } => {
            if let Some(label) = label {
                single_line(label, path, "label")?;
            }
            if let Some(value) = value
                && !(0.0..=1.0).contains(value)
            {
                return Err(ViewError::ProgressOutOfRange { path: path.here() });
            }
        }
        ViewNode::List { items, .. } => {
            for (index, item) in items.iter().enumerate() {
                path.within(format_args!(".items[{index}]"), |path| {
                    check_list_item(item, path, ctx)
                })?;
            }
            unique_keys(items.iter().map(|item| item.key.as_str()), path)?;
        }
        ViewNode::Divider { .. } => {}
        ViewNode::Note { markdown, .. } => multi_line(markdown, path, "markdown")?,
    }
    Ok(())
}

fn check_list_item(
    item: &ListItem,
    path: &mut Path,
    ctx: &ViewContext<'_>,
) -> Result<(), ViewError> {
    single_line(&item.key, path, "key")?;
    single_line(&item.title, path, "title")?;
    if let Some(subtitle) = &item.subtitle {
        single_line(subtitle, path, "subtitle")?;
    }
    if let Some(trailing) = &item.trailing {
        if !matches!(**trailing, ViewNode::Badge { .. } | ViewNode::Button { .. }) {
            return Err(ViewError::InvalidTrailing { path: path.here() });
        }
        path.within(format_args!(".trailing"), |path| {
            check_node(trailing, path, ctx)
        })?;
    }
    Ok(())
}

fn key_of(node: &ViewNode) -> Option<&str> {
    match node {
        ViewNode::Column { key, .. }
        | ViewNode::Row { key, .. }
        | ViewNode::Text { key, .. }
        | ViewNode::Kv { key, .. }
        | ViewNode::Button { key, .. }
        | ViewNode::Badge { key, .. }
        | ViewNode::Banner { key, .. }
        | ViewNode::Progress { key, .. }
        | ViewNode::List { key, .. }
        | ViewNode::Empty { key, .. }
        | ViewNode::Divider { key, .. }
        | ViewNode::Note { key, .. } => key.as_deref(),
    }
}

fn unique_keys<'a>(keys: impl Iterator<Item = &'a str>, path: &Path) -> Result<(), ViewError> {
    let mut seen = HashSet::new();
    for key in keys {
        if !seen.insert(key) {
            return Err(ViewError::DuplicateKey {
                path: path.here(),
                key: key.to_owned(),
            });
        }
    }
    Ok(())
}

fn single_line(value: &str, path: &Path, field: &str) -> Result<(), ViewError> {
    check_string(value, false, path, field)
}

fn multi_line(value: &str, path: &Path, field: &str) -> Result<(), ViewError> {
    check_string(value, true, path, field)
}

fn check_string(
    value: &str,
    allow_newline: bool,
    path: &Path,
    field: &str,
) -> Result<(), ViewError> {
    if value.len() > VIEW_MAX_STRING_BYTES {
        return Err(ViewError::StringTooLong {
            path: path.field(field),
        });
    }
    if value.chars().any(|c| is_forbidden_char(c, allow_newline)) {
        return Err(ViewError::ControlCharacter {
            path: path.field(field),
        });
    }
    Ok(())
}

fn is_forbidden_char(c: char, allow_newline: bool) -> bool {
    match c {
        '\t' => false,
        '\n' => !allow_newline,
        // 行、段分隔符不属于控制字符，但会断行；只留 `\n` 一种换行。
        '\u{2028}' | '\u{2029}' => true,
        // 双向文字控制符能改变显示顺序，让网址、数字看起来是另一回事。
        '\u{061C}'
        | '\u{200E}'
        | '\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2066}'..='\u{2069}' => true,
        c => c.is_control(),
    }
}

/// `^[a-z0-9][a-z0-9_.-]{0,63}$`
fn is_valid_action(action: &str) -> bool {
    let head = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    match action.as_bytes().split_first() {
        Some((&first, rest)) => {
            head(first)
                && rest.len() <= 63
                && rest
                    .iter()
                    .all(|&b| head(b) || matches!(b, b'_' | b'.' | b'-'))
        }
        None => false,
    }
}

fn is_open_url_allowed(raw: &str, ctx: &ViewContext<'_>) -> bool {
    url::Url::parse(raw)
        .is_ok_and(|url| crate::permission::check_url(&url, ctx.open_url_hosts).is_ok())
}
