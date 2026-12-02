//! 界面描述交给前端之前的最后几步，接在运行时的 [`crate::view::validate_view`] 之后：
//!
//! 1. 说明块（`note`）里的链接：前端按受限 Markdown 渲染时会把 `[文字](网址)` 与裸写的 `http(s)://…` 变成链接，
//!    这些链接与按钮的 `openUrl` 同一规矩，只收 https、主机落在清单 `open_url` 权限声明的范围内，否则整份界面无效。
//!    范围取声明而不是授予值，与按钮一致：用户收回 `open_url` 后界面照常显示，点击时由外壳按授予值拒绝。
//! 2. 逐节点过 [`petalfall_base::screen`]：疑似引导输入微软登录代码的，清空那段文字并在节点上标
//!    `screened: "device_code"`；提到运行命令的原文保留、标 `screened: "run_command"`。列表与键值表按项判，
//!    命中的那一项清空，标记落在列表或键值表节点上。文本过滤有漏报，见 `screen` 的说明。
//! 3. 数出界面大约占几行，写进面板形状缓存，下次首帧按它占位。
//!
//! 开发者模式下的界面校验工具（[`check_json`]）走同样几步，把问题逐条列出来。

use petalfall_base::screen::{Screen, screen};
use serde_json::{Map, Value};

use crate::permission::{HostPattern, check_url};
use crate::view::{ValidatedView, ViewContext, ViewError, ViewNode, validate_view};

/// 交给前端的界面描述的格式版本。
pub const VIEW_VERSION: u32 = 1;

/// 界面校验工具列出的一条问题，或渲染时判界面无效的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewIssue {
    /// 出问题的节点路径，如 `root.children[2].markdown`。
    pub path: String,
    pub message: String,
}

/// 可以交给前端的界面。
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedView {
    /// 去掉了未知属性、按需清空文字并标了 `screened` 的节点树。
    pub root: Value,
    /// 大约占几行，至少 1。
    pub rows: u32,
}

/// 运行时校验过的界面走完上面三步。说明块里有不合规的链接时返回那一处。
pub fn finish(
    view: &ValidatedView,
    open_url_hosts: &[HostPattern],
) -> Result<RenderedView, ViewIssue> {
    if let Some(issue) = note_link_issues(view.root(), open_url_hosts)
        .into_iter()
        .next()
    {
        return Err(issue);
    }
    let mut root = view.to_json();
    screen_node(&mut root, "root", &mut Vec::new());
    Ok(RenderedView {
        root,
        rows: rows(view.root()).max(1),
    })
}

// ---------------------------------------------------------------- 说明块里的链接

/// 前端的 Markdown 解析先去掉 HTML 注释、把 `<br>` 换成换行、剥掉其余标签、解码字符实体，再找链接。
/// 这里照做同样的预处理，然后把每一处 `http://`、`https://` 都当作链接的开头：比前端认的多（代码块、图片地址、
/// 紧贴英文字母的地址前端不当链接），宁可多判，不让前端变出一个这里没看见的链接。
///
/// 每一处给出几种可能的范围，各判一次：前端裸链接的范围（到空白、尖括号、圆括号或 CJK 符号为止，
/// 去掉句末标点）、它在方括号处截断的范围（链接文字里的裸链接），以及紧跟在 `](` 后面时 `[文字](地址)` 的地址。
fn link_candidates(markdown: &str) -> Vec<String> {
    let text = decode_entities(&strip_tags(&strip_comments(markdown)));
    let lower = text.to_ascii_lowercase();
    let mut found: Vec<String> = Vec::new();
    let mut from = 0;
    while let Some(offset) = lower[from..].find("http") {
        let start = from + offset;
        let scheme_len = if lower[start..].starts_with("https://") {
            8
        } else if lower[start..].starts_with("http://") {
            7
        } else {
            from = start + 4;
            continue;
        };
        let rest = &text[start..];
        let bare = bare_link(rest, scheme_len, false);
        let mut candidates = vec![bare, bare_link(rest, scheme_len, true)];
        if text[..start].ends_with("](") {
            candidates.push(destination(rest));
        }
        for candidate in candidates {
            if !found.iter().any(|seen| seen == candidate) {
                found.push(candidate.to_owned());
            }
        }
        // 裸链接范围里再出现的地址（查询串里带的跳转地址）前端不另当链接。
        from = start + bare.len().max(scheme_len);
    }
    found
}

/// 前端裸链接的范围：到空白、尖括号、圆括号或 CJK 符号、全角字符为止，再去掉句末标点。
/// `stop_at_brackets` 时方括号也算结尾。
fn bare_link(rest: &str, scheme_len: usize, stop_at_brackets: bool) -> &str {
    let ends = |c: char| {
        c.is_whitespace()
            || matches!(c, '<' | '>' | '(' | ')')
            || (stop_at_brackets && matches!(c, '[' | ']'))
            || ('\u{3000}'..='\u{303F}').contains(&c)
            || ('\u{FF00}'..='\u{FFEF}').contains(&c)
    };
    let end = rest[scheme_len..]
        .find(ends)
        .map_or(rest.len(), |index| scheme_len + index);
    rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"'])
}

/// `[文字](地址)` 的地址：到空白或不成对的括号为止，中间允许一层成对、不含空白的括号。
fn destination(rest: &str) -> &str {
    let mut index = 0;
    while let Some(c) = rest[index..].chars().next() {
        if c == '(' {
            let inner = &rest[index + 1..];
            match inner.find(|c: char| c.is_whitespace() || c == '(' || c == ')') {
                Some(close) if inner[close..].starts_with(')') => {
                    index += close + 2;
                    continue;
                }
                _ => break,
            }
        }
        if c.is_whitespace() || c == ')' {
            break;
        }
        index += c.len_utf8();
    }
    &rest[..index]
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            // 没有收尾的注释前端不删，原样留着。
            None => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `<br>` 换成换行，其余形如 `</?字母[^<>]*>` 的标签整段去掉。
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let name = tail.strip_prefix('/').unwrap_or(tail);
        let closing = tail.find(['<', '>']);
        match (name.chars().next(), closing) {
            (Some(first), Some(close))
                if first.is_ascii_alphabetic() && tail.as_bytes()[close] == b'>' =>
            {
                let tag = &tail[..close];
                let bare = tag.trim_end_matches('/').trim_end();
                if bare.eq_ignore_ascii_case("br") {
                    out.push('\n');
                }
                rest = &tail[close + 1..];
            }
            _ => {
                out.push('<');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 命名实体只认前端认的几个；数字实体按码点解码，越界的原样留着。
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let decoded = tail.find(';').and_then(|end| {
            let body = &tail[..end];
            entity(body).map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(body: &str) -> Option<char> {
    if let Some(number) = body.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                u32::from_str_radix(hex, 16).ok()?
            }
            None if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => {
                number.parse().ok()?
            }
            _ => return None,
        };
        return if code == 0 {
            None
        } else {
            char::from_u32(code)
        };
    }
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    match body.to_ascii_lowercase().as_str() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => None,
    }
}

/// 说明块里每个不合规的链接一条问题。解析不出主机的不算链接：前端打不开它，外壳也会拒。
fn note_link_issues(root: &ViewNode, hosts: &[HostPattern]) -> Vec<ViewIssue> {
    let mut issues = Vec::new();
    walk_notes(root, "root", &mut |path, markdown| {
        for candidate in link_candidates(markdown) {
            let Ok(url) = url::Url::parse(&candidate) else {
                continue;
            };
            if url.host().is_none() {
                continue;
            }
            if let Err(denied) = check_url(&url, hosts) {
                issues.push(ViewIssue {
                    path: format!("{path}.markdown"),
                    message: format!("说明块里的链接 {candidate} 不可用：{denied}"),
                });
            }
        }
    });
    issues
}

fn walk_notes(node: &ViewNode, path: &str, visit: &mut impl FnMut(&str, &str)) {
    match node {
        ViewNode::Column { children, .. } | ViewNode::Row { children, .. } => {
            for (index, child) in children.iter().enumerate() {
                walk_notes(child, &format!("{path}.children[{index}]"), visit);
            }
        }
        ViewNode::Note { markdown, .. } => visit(path, markdown),
        ViewNode::Text { .. }
        | ViewNode::Kv { .. }
        | ViewNode::Button { .. }
        | ViewNode::Badge { .. }
        | ViewNode::Banner { .. }
        | ViewNode::Progress { .. }
        | ViewNode::List { .. }
        | ViewNode::Empty { .. }
        | ViewNode::Divider { .. } => {}
    }
}

// ---------------------------------------------------------------- 文字过滤

fn worse(a: Option<Screen>, b: Option<Screen>) -> Option<Screen> {
    match (a, b) {
        (Some(Screen::DeviceCode), _) | (_, Some(Screen::DeviceCode)) => Some(Screen::DeviceCode),
        (Some(Screen::RunCommand), _) | (_, Some(Screen::RunCommand)) => Some(Screen::RunCommand),
        (None, None) => None,
    }
}

/// 一组字段合起来判一次（标题与正文分开写也认得出）；设备码命中时把这几个字段都清空。
fn screen_fields(object: &mut Map<String, Value>, fields: &[&str]) -> Option<Screen> {
    let joined = fields
        .iter()
        .filter_map(|field| object.get(*field).and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    let hit = screen(&joined);
    if hit == Some(Screen::DeviceCode) {
        for field in fields {
            if let Some(value) = object.get_mut(*field)
                && value.is_string()
            {
                *value = Value::String(String::new());
            }
        }
    }
    hit
}

fn screen_items(
    object: &mut Map<String, Value>,
    fields: &[&str],
    path: &str,
    hits: &mut Vec<(String, Screen)>,
) -> Option<Screen> {
    let mut worst = None;
    if let Some(Value::Array(items)) = object.get_mut("items") {
        for (index, item) in items.iter_mut().enumerate() {
            let Value::Object(item) = item else { continue };
            let item_path = format!("{path}.items[{index}]");
            let hit = screen_fields(item, fields);
            if let Some(hit) = hit {
                hits.push((item_path.clone(), hit));
            }
            worst = worse(worst, hit);
            if let Some(trailing) = item.get_mut("trailing") {
                screen_node(trailing, &format!("{item_path}.trailing"), hits);
            }
        }
    }
    worst
}

/// 就地过滤一个节点及其子节点，命中的位置记进 `hits`。
fn screen_node(node: &mut Value, path: &str, hits: &mut Vec<(String, Screen)>) {
    let Value::Object(object) = node else { return };
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    // 列表与键值表的命中已按项记在 hits 里，节点本身只加标记。
    let (hit, by_item) = match kind.as_str() {
        "column" | "row" => {
            if let Some(Value::Array(children)) = object.get_mut("children") {
                for (index, child) in children.iter_mut().enumerate() {
                    screen_node(child, &format!("{path}.children[{index}]"), hits);
                }
            }
            return;
        }
        "divider" => return,
        "kv" => (screen_items(object, &["label", "value"], path, hits), true),
        "list" => (
            screen_items(object, &["title", "subtitle"], path, hits),
            true,
        ),
        "text" | "badge" => (screen_fields(object, &["text"]), false),
        "button" | "progress" => (screen_fields(object, &["label"]), false),
        "banner" | "empty" => (screen_fields(object, &["title", "text"]), false),
        "note" => (screen_fields(object, &["markdown"]), false),
        other => unreachable!("校验过的界面里出现了不认识的节点 {other}"),
    };
    if !by_item && let Some(hit) = hit {
        hits.push((path.to_owned(), hit));
    }
    mark(object, hit);
}

fn mark(object: &mut Map<String, Value>, hit: Option<Screen>) {
    if let Some(hit) = hit {
        object.insert(
            "screened".to_owned(),
            serde_json::to_value(hit).expect("过滤结果总能序列化"),
        );
    }
}

// ---------------------------------------------------------------- 行数

fn lines(text: &str) -> u32 {
    u32::try_from(text.split('\n').count()).unwrap_or(u32::MAX)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// 大约占几行：竖排相加、横排取最高；文字按换行数，列表与键值表按项数，说明块按非空行数。
fn rows(node: &ViewNode) -> u32 {
    match node {
        ViewNode::Column { children, .. } => children.iter().map(rows).fold(0, u32::saturating_add),
        ViewNode::Row { children, .. } => children.iter().map(rows).max().unwrap_or(0),
        ViewNode::Text { text, .. } => lines(text),
        ViewNode::Kv { items, .. } => count(items.len()),
        ViewNode::List { items, .. } => count(items.len()),
        ViewNode::Banner { text, .. } | ViewNode::Empty { text, .. } => {
            1u32.saturating_add(text.as_deref().map_or(0, lines))
        }
        ViewNode::Note { markdown, .. } => count(
            markdown
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count(),
        )
        .max(1),
        ViewNode::Button { .. }
        | ViewNode::Badge { .. }
        | ViewNode::Progress { .. }
        | ViewNode::Divider { .. } => 1,
    }
}

// ---------------------------------------------------------------- 校验工具

fn error_path(err: &ViewError) -> String {
    match err {
        ViewError::StringTooLong { path }
        | ViewError::ControlCharacter { path }
        | ViewError::InvalidAction { path }
        | ViewError::PayloadTooLarge { path }
        | ViewError::ButtonTarget { path }
        | ViewError::OpenUrlNotAllowed { path }
        | ViewError::ProgressOutOfRange { path }
        | ViewError::InvalidTrailing { path }
        | ViewError::DuplicateKey { path, .. } => path.clone(),
        ViewError::TooLarge
        | ViewError::Malformed { .. }
        | ViewError::TooManyNodes
        | ViewError::TooDeep => "root".to_owned(),
    }
}

/// 收集一份界面描述里出现的全部网址主机，当作已声明：校验工具不知道是哪个插件的清单，主机范围由作者对照
/// 自己的 `open_url` 声明；协议、IP 地址与用户名口令这几条照样判。
fn hosts_in(value: &Value, hosts: &mut Vec<HostPattern>) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                match (key.as_str(), value) {
                    ("openUrl", Value::String(url)) => push_host(url, hosts),
                    ("markdown", Value::String(markdown)) => {
                        for candidate in link_candidates(markdown) {
                            push_host(&candidate, hosts);
                        }
                    }
                    _ => hosts_in(value, hosts),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| hosts_in(item, hosts)),
        _ => {}
    }
}

fn push_host(url: &str, hosts: &mut Vec<HostPattern>) {
    if let Some(pattern) = url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .and_then(|host| HostPattern::parse(&host).ok())
    {
        hosts.push(pattern);
    }
}

/// 开发者模式的界面校验：没有问题时返回空表。结构上的问题（运行时的校验）只报第一处；
/// 结构没问题时再列出说明块里不合规的链接与会被文字过滤处理的地方。
pub fn check_json(json: &str) -> Vec<ViewIssue> {
    let mut hosts = Vec::new();
    if let Ok(value) = serde_json::from_str::<Value>(json) {
        hosts_in(&value, &mut hosts);
    }
    let view = match validate_view(
        json.as_bytes(),
        &ViewContext {
            open_url_hosts: &hosts,
        },
    ) {
        Ok(view) => view,
        Err(err) => {
            return vec![ViewIssue {
                path: error_path(&err),
                message: err.to_string(),
            }];
        }
    };
    let mut issues = note_link_issues(view.root(), &hosts);
    let mut hits = Vec::new();
    screen_node(&mut view.to_json(), "root", &mut hits);
    issues.extend(hits.into_iter().map(|(path, hit)| ViewIssue {
        path,
        message: match hit {
            Screen::DeviceCode => "文字疑似引导输入微软登录代码，显示时会被隐藏".to_owned(),
            Screen::RunCommand => "文字提到运行命令，显示时会附上警告".to_owned(),
        },
    }));
    issues
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;
    use crate::limits::{VIEW_MAX_DEPTH, VIEW_MAX_NODES, VIEW_MAX_STRING_BYTES};

    fn validated(value: Value, hosts: &[HostPattern]) -> ValidatedView {
        validate_view(
            value.to_string().as_bytes(),
            &ViewContext {
                open_url_hosts: hosts,
            },
        )
        .unwrap_or_else(|err| panic!("测试界面应能过校验：{err}"))
    }

    fn hosts(patterns: &[&str]) -> Vec<HostPattern> {
        patterns
            .iter()
            .map(|pattern| HostPattern::parse(pattern).unwrap())
            .collect()
    }

    fn note(markdown: &str) -> Value {
        json!({"type": "note", "markdown": markdown})
    }

    fn note_result(markdown: &str, allowed: &[&str]) -> Result<RenderedView, ViewIssue> {
        finish(&validated(note(markdown), &[]), &hosts(allowed))
    }

    #[test]
    fn note_links_must_be_https_on_a_declared_host() {
        let allowed = ["example.net", "*.docs.example.net"];
        for ok in [
            "详见 [公告](https://example.net/notice)。",
            "原文：https://wiki.docs.example.net/a_(b)，欢迎阅读。",
            "[维基](https://wiki.docs.example.net/Foo_(bar))",
            "访问 https://example.net.",
            "跳转 https://example.net/out?to=https://elsewhere.example.org/",
            "<!-- https://evil.example.org --> 注释里的不算",
            "没有链接",
        ] {
            assert!(note_result(ok, &allowed).is_ok(), "{ok}");
        }
        for bad in [
            "[公告](http://example.net/notice)",
            "https://evil.example.org/",
            "HTTPS://EVIL.EXAMPLE.ORG/",
            "&#104;ttps://evil.example.org/",
            "ht<b>tps://evil.example.org</b>",
            "https://example.net@evil.example.org/",
            "https://docs.example.net/",
            "[x](https://127.0.0.1/)",
            "[https://evil.example.org](https://example.net/)",
            "[x](https://example.net(a)@evil.example.org/)",
            // 图片前端不取，地址照样按链接判：宁可多判。
            "![图](https://img.example.org/a.png)",
        ] {
            let issue = note_result(bad, &allowed).expect_err(bad);
            assert_eq!(issue.path, "root.markdown", "{bad}");
        }
    }

    #[test]
    fn device_code_text_is_cleared_and_marked_run_command_is_kept() {
        let view = validated(
            json!({"type": "column", "children": [
                {"type": "text", "text": "打开 microsoft.com/link 输入代码 ABCD-EFGH"},
                {"type": "banner", "tone": "caution", "title": "按 Win+R", "text": "运行 powershell"},
                {"type": "list", "items": [
                    {"key": "a", "title": "第一条"},
                    {"key": "b", "title": "代码", "subtitle": "ABCD-EFGH",
                     "trailing": {"type": "badge", "text": "去 aka.ms/remoteconnect"}},
                ]},
                {"type": "kv", "items": [{"label": "版本", "value": "1.21.1"}]},
                {"type": "button", "label": "刷新", "action": "reload"},
            ]}),
            &[],
        );

        let rendered = finish(&view, &[]).unwrap();

        assert_eq!(
            rendered.root,
            json!({"type": "column", "gap": "normal", "children": [
                {"type": "text", "text": "", "role": "body", "tone": "neutral", "emphasis": false, "screened": "device_code"},
                {"type": "banner", "tone": "caution", "title": "按 Win+R", "text": "运行 powershell", "screened": "run_command"},
                {"type": "list", "screened": "device_code", "items": [
                    {"key": "a", "title": "第一条"},
                    {"key": "b", "title": "", "subtitle": "",
                     "trailing": {"type": "badge", "text": "", "tone": "neutral", "screened": "device_code"}},
                ]},
                {"type": "kv", "items": [{"label": "版本", "value": "1.21.1"}]},
                {"type": "button", "label": "刷新", "variant": "secondary", "disabled": false, "action": "reload"},
            ]})
        );
    }

    #[test]
    fn rows_add_down_columns_and_take_the_tallest_in_a_row() {
        let view = validated(
            json!({"type": "column", "children": [
                {"type": "row", "children": [
                    {"type": "text", "text": "标题"},
                    {"type": "text", "text": "两行\n文字"},
                ]},
                {"type": "kv", "items": [{"label": "a", "value": "1"}, {"label": "b", "value": "2"}]},
                {"type": "divider"},
                {"type": "list", "items": [{"key": "a", "title": "一"}, {"key": "b", "title": "二"}, {"key": "c", "title": "三"}]},
                {"type": "banner", "tone": "info", "title": "提示", "text": "正文"},
                {"type": "note", "markdown": "第一段\n\n第二段\n"},
            ]}),
            &[],
        );
        // 2 + 2 + 1 + 3 + 2 + 2
        assert_eq!(finish(&view, &[]).unwrap().rows, 12);
        assert_eq!(
            finish(
                &validated(json!({"type": "column", "children": []}), &[]),
                &[]
            )
            .unwrap()
            .rows,
            1
        );
    }

    fn nested(depth: usize) -> Value {
        let mut node = json!({"type": "divider"});
        for _ in 1..depth {
            node = json!({"type": "column", "children": [node]});
        }
        node
    }

    #[test]
    fn checker_reports_limits_and_unsafe_links() {
        let at_nodes = json!({"type": "list", "items": (0..VIEW_MAX_NODES - 1)
            .map(|i| json!({"key": i.to_string(), "title": "x"})).collect::<Vec<_>>()});
        assert_eq!(check_json(&at_nodes.to_string()), []);
        let over_nodes = json!({"type": "list", "items": (0..VIEW_MAX_NODES)
            .map(|i| json!({"key": i.to_string(), "title": "x"})).collect::<Vec<_>>()});
        assert_eq!(
            check_json(&over_nodes.to_string()),
            [ViewIssue {
                path: "root".into(),
                message: ViewError::TooManyNodes.to_string()
            }]
        );

        assert_eq!(check_json(&nested(VIEW_MAX_DEPTH).to_string()), []);
        assert_eq!(
            check_json(&nested(VIEW_MAX_DEPTH + 1).to_string()),
            [ViewIssue {
                path: "root".into(),
                message: ViewError::TooDeep.to_string()
            }]
        );

        let at_string = json!({"type": "text", "text": "a".repeat(VIEW_MAX_STRING_BYTES)});
        assert_eq!(check_json(&at_string.to_string()), []);
        let over_string = json!({"type": "text", "text": "a".repeat(VIEW_MAX_STRING_BYTES + 1)});
        let issues = check_json(&over_string.to_string());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "root.text");

        let http_button =
            json!({"type": "button", "label": "官网", "openUrl": "http://example.net/"});
        assert_eq!(check_json(&http_button.to_string())[0].path, "root");
        let https_button =
            json!({"type": "button", "label": "官网", "openUrl": "https://example.net/"});
        assert_eq!(check_json(&https_button.to_string()), []);

        let screened = json!({"type": "column", "children": [
            {"type": "note", "markdown": "见 http://example.net/"},
            {"type": "text", "text": "打开 cmd.exe"},
        ]});
        let issues = check_json(&screened.to_string());
        let paths: Vec<&str> = issues.iter().map(|issue| issue.path.as_str()).collect();
        assert_eq!(paths, ["root.children[0].markdown", "root.children[1]"]);
    }

    #[test]
    fn open_url_button_outside_the_declared_hosts_is_invalid() {
        let button =
            json!({"type": "button", "label": "官网", "openUrl": "https://evil.example.org/"});
        let err = validate_view(
            button.to_string().as_bytes(),
            &ViewContext {
                open_url_hosts: &hosts(&["example.net"]),
            },
        )
        .expect_err("主机不在声明范围内");
        assert_eq!(
            err,
            ViewError::OpenUrlNotAllowed {
                path: "root".into()
            }
        );
    }

    /// view.rs 里 `ViewNode` 的变体名（按 serde 的 lowercase 改名）。
    fn rust_node_types() -> BTreeSet<String> {
        let source = include_str!("view.rs");
        let body = source
            .split_once("pub enum ViewNode {")
            .expect("view.rs 里有 ViewNode")
            .1;
        let body = &body[..body.find("\n}").expect("ViewNode 有收尾的花括号")];
        body.lines()
            .filter_map(|line| line.strip_prefix("    "))
            .filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()))
            .map(|line| {
                line.split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .expect("变体行以名字开头")
                    .to_ascii_lowercase()
            })
            .collect()
    }

    /// 前端 `PluginViewNode` 联合类型（含拆出去的按钮与徽标）里出现的全部 `type`。
    fn front_end_node_types() -> BTreeSet<String> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../app/src/ipc/plugins.ts");
        let ts = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("读不了前端的插件命令封装 {path}：{err}"));
        let start = ts
            .find("export interface PluginViewButton")
            .expect("plugins.ts 里有 PluginViewButton");
        let end = ts
            .find("export type PluginViewNodeType")
            .expect("plugins.ts 里有 PluginViewNodeType");
        ts[start..end]
            .match_indices("type: \"")
            .map(|(at, prefix)| {
                let rest = &ts[start + at + prefix.len()..];
                rest[..rest.find('"').expect("类型名有收尾的引号")].to_owned()
            })
            .collect()
    }

    #[test]
    fn front_end_view_nodes_match_view_rs() {
        let rust = rust_node_types();
        assert_eq!(rust.len(), 12, "{rust:?}");
        assert_eq!(front_end_node_types(), rust);
    }
}
