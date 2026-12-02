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

/// 前端的 Markdown 解析先规范换行、去掉 HTML 注释，再按块拆分（普通段落逐行剥除 `^ {0,3}>\s?` 引用前缀），
/// 对每个行内块先将 `<br>` 换成换行、剥掉其余 HTML 标签、解码字符实体，再找链接。
/// 这里照做同样的预处理，并对去注释后的原文再扫一遍（双路径，宁严勿松），把每一处 `http://`、`https://`
/// 都当作链接的开头：比前端认的多（代码块、图片地址、紧贴英文字母的地址前端不当链接），宁可多判，
/// 不让前端变出一个这里没看见的链接。
///
/// 每一处给出几种可能的范围，各判一次：前端裸链接的范围（到空白、尖括号、圆括号或 CJK 符号为止，
/// 去掉句末标点）、它在 Markdown 行内定界符（反引号、星号、下划线、方括号）处截断的范围，
/// 以及紧跟在 `](` 后面时 `[文字](地址)` 的地址；游标只前进到定界符截断处，避免紧跟其后的链接被跳过。
fn link_candidates(markdown: &str) -> Vec<String> {
    let normalized = normalize_newlines(markdown);
    let without_comments = strip_comments(&normalized);
    let mut found = Vec::new();
    for segment in parse_markdown_segments(&without_comments) {
        let text = match &segment {
            MarkdownSegment::Inline(text) | MarkdownSegment::Code(text) => text.as_str(),
        };
        extract_links_into(text, &mut found);
    }
    extract_links_into(&without_comments, &mut found);
    found
}

fn extract_links_into(text: &str, found: &mut Vec<String>) {
    let lower = text.to_ascii_lowercase();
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
        let full_bare = bare_link(rest, scheme_len, false);
        let delimited_bare = bare_link(rest, scheme_len, true);
        let mut candidates = vec![full_bare, delimited_bare];
        if text[..start].ends_with("](") {
            candidates.push(destination(rest));
        }
        for candidate in candidates {
            if !found.iter().any(|seen| seen == candidate) {
                found.push(candidate.to_owned());
            }
        }
        // 只跳过到首个行内定界符为止，防止反引号、星号等闭合后紧跟的下一个链接被一并跳过；
        // 不含定界符时仍跳过查询串里自带的跳转地址。
        from = start + delimited_bare.len().max(scheme_len);
    }
}

/// 与 ECMAScript `\s` 及 `String.prototype.trim*` 严格一致的空白判定：
/// 包含 `U+FEFF`（BOM），不含 `U+0085`（NEL）。
fn is_js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{0085}') || c == '\u{FEFF}'
}

fn trim_js(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

fn trim_js_start(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

fn trim_js_end(text: &str) -> &str {
    text.trim_end_matches(is_js_whitespace)
}

/// 前端裸链接的范围：到空白、尖括号、圆括号或 CJK 符号、全角字符为止，再去掉句末标点。
/// `stop_at_delimiters` 时在反引号、星号、下划线与方括号处同样截断。
fn bare_link(rest: &str, scheme_len: usize, stop_at_delimiters: bool) -> &str {
    let ends = |c: char| {
        is_js_whitespace(c)
            || matches!(c, '<' | '>' | '(' | ')')
            || (stop_at_delimiters && matches!(c, '`' | '*' | '_' | '[' | ']'))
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
            match inner.find(|c: char| is_js_whitespace(c) || c == '(' || c == ')') {
                Some(close) if inner[close..].starts_with(')') => {
                    index += close + 2;
                    continue;
                }
                _ => break,
            }
        }
        if is_js_whitespace(c) || c == ')' {
            break;
        }
        index += c.len_utf8();
    }
    &rest[..index]
}

enum MarkdownSegment {
    /// 走前端行内解析的段落、标题与列表项（已完成 `<br>` 替换、去标签与实体解码）。
    Inline(String),
    /// 围栏代码块正文（前端不剥标签、不解码实体）。
    Code(String),
}

fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

fn strip_up_to_three_spaces(line: &str) -> &str {
    let spaces = line.bytes().take(3).take_while(|&b| b == b' ').count();
    &line[spaces..]
}

fn fence_marker(line: &str) -> Option<&'static str> {
    let rest = strip_up_to_three_spaces(line);
    if rest.starts_with("```") {
        Some("```")
    } else if rest.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

fn is_rule(line: &str) -> bool {
    let rest = strip_up_to_three_spaces(line);
    let mut chars = rest.chars();
    let Some(marker) = chars.next() else {
        return false;
    };
    if !matches!(marker, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1usize;
    for c in chars {
        if c == marker {
            count += 1;
        } else if !is_js_whitespace(c) {
            return false;
        }
    }
    count >= 3
}

fn is_setext(line: &str) -> bool {
    let rest = trim_js_end(strip_up_to_three_spaces(line));
    let mut chars = rest.chars();
    let Some(marker) = chars.next() else {
        return false;
    };
    matches!(marker, '=' | '-') && chars.all(|c| c == marker)
}

fn parse_heading(line: &str) -> Option<&str> {
    let rest = strip_up_to_three_spaces(line);
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after_hashes = &rest[hashes..];
    if !after_hashes.chars().next().is_some_and(is_js_whitespace) {
        return None;
    }
    Some(trim_js_end(
        trim_js_end(trim_js_start(after_hashes)).trim_end_matches('#'),
    ))
}

fn parse_bullet(line: &str) -> Option<&str> {
    let rest = trim_js_start(line);
    let mut chars = rest.chars();
    if !matches!(chars.next(), Some('-' | '*' | '+')) {
        return None;
    }
    let after = chars.as_str();
    let trimmed = trim_js_start(after);
    (trimmed.len() < after.len()).then_some(trimmed)
}

fn parse_ordered(line: &str) -> Option<&str> {
    let rest = trim_js_start(line);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let mut chars = rest[digits..].chars();
    if !matches!(chars.next(), Some('.' | ')')) {
        return None;
    }
    let after = chars.as_str();
    let trimmed = trim_js_start(after);
    (trimmed.len() < after.len()).then_some(trimmed)
}

/// 剥离行首单层 Markdown 引用前缀（`^ {0,3}>\s?`）。
fn strip_quote_prefix(line: &str) -> &str {
    let rest = strip_up_to_three_spaces(line);
    let Some(after) = rest.strip_prefix('>') else {
        return line;
    };
    match after.chars().next() {
        Some(c) if is_js_whitespace(c) => &after[c.len_utf8()..],
        _ => after,
    }
}

fn preprocess_inline(text: &str) -> String {
    decode_entities(&strip_tags(&replace_br_tags(text)))
}

/// 与前端 `parseMarkdown` 同序的块级拆分：按围栏、空行、分隔线、标题、列表切块，
/// 普通段落逐行剥除引用前缀后拼合，再分别做行内 HTML 剥离与实体解码。
fn parse_markdown_segments(without_comments: &str) -> Vec<MarkdownSegment> {
    let lines: Vec<&str> = without_comments.split('\n').collect();
    let mut segments = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();

    let flush = |paragraph: &mut Vec<&str>, segments: &mut Vec<MarkdownSegment>| {
        if !paragraph.is_empty() {
            segments.push(MarkdownSegment::Inline(preprocess_inline(
                &paragraph.join("\n"),
            )));
            paragraph.clear();
        }
    };

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(marker) = fence_marker(line) {
            flush(&mut paragraph, &mut segments);
            let mut body = Vec::new();
            let mut j = i + 1;
            while j < lines.len() && !trim_js_start(lines[j]).starts_with(marker) {
                body.push(lines[j]);
                j += 1;
            }
            segments.push(MarkdownSegment::Code(body.join("\n")));
            i = j + 1;
            continue;
        }
        if trim_js(line).is_empty() || is_rule(line) {
            flush(&mut paragraph, &mut segments);
            i += 1;
            continue;
        }
        if let Some(heading) = parse_heading(line) {
            flush(&mut paragraph, &mut segments);
            segments.push(MarkdownSegment::Inline(preprocess_inline(heading)));
            i += 1;
            continue;
        }
        if is_setext(line) && !paragraph.is_empty() {
            flush(&mut paragraph, &mut segments);
            i += 1;
            continue;
        }
        let list_kind = if parse_bullet(line).is_some() {
            Some(false)
        } else if parse_ordered(line).is_some() {
            Some(true)
        } else {
            None
        };
        if let Some(ordered) = list_kind {
            flush(&mut paragraph, &mut segments);
            while i < lines.len() {
                let item = if ordered {
                    parse_ordered(lines[i])
                } else {
                    parse_bullet(lines[i])
                };
                if let Some(content) = item {
                    segments.push(MarkdownSegment::Inline(preprocess_inline(content)));
                    i += 1;
                    continue;
                }
                let cont = lines[i];
                if !trim_js(cont).is_empty()
                    && cont.chars().next().is_some_and(is_js_whitespace)
                    && parse_bullet(cont).is_none()
                    && parse_ordered(cont).is_none()
                {
                    segments.push(MarkdownSegment::Inline(preprocess_inline(cont)));
                    i += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        paragraph.push(strip_quote_prefix(line));
        i += 1;
    }
    flush(&mut paragraph, &mut segments);
    segments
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

/// 将 `<br\s*/?>`（不区分大小写）替换为换行，与前端 `stripInlineHtml` 第一遍保持一致。
fn replace_br_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        if tail.len() >= 3 && tail.as_bytes()[..2].eq_ignore_ascii_case(b"br") {
            let after_br = &tail[2..];
            let after_ws = trim_js_start(after_br);
            let after_slash = after_ws.strip_prefix('/').unwrap_or(after_ws);
            if let Some(after_close) = after_slash.strip_prefix('>') {
                out.push('\n');
                rest = after_close;
                continue;
            }
        }
        out.push('<');
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// 剥掉形如 `</?字母[^<>]*>` 的标签，与前端 `stripInlineHtml` 第二遍保持一致。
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
        "nbsp" => Some(' '),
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

/// 说明块文字过滤：原始文本、去注释文本、块级/标签/实体预处理文本与去行内标记后的可见文本
/// 全部送入 `screen`，取最严结果；命中设备码时清空 `markdown`。
fn screen_note(object: &mut Map<String, Value>) -> Option<Screen> {
    let raw = object.get("markdown").and_then(Value::as_str)?;
    let hit = screen_markdown(raw);
    if hit == Some(Screen::DeviceCode) {
        object.insert("markdown".to_owned(), Value::String(String::new()));
    }
    hit
}

fn screen_markdown(raw: &str) -> Option<Screen> {
    let mut hit = screen(raw);
    if hit == Some(Screen::DeviceCode) {
        return hit;
    }
    let normalized = normalize_newlines(raw);
    let without_comments = strip_comments(&normalized);
    hit = worse(hit, screen(&without_comments));
    if hit == Some(Screen::DeviceCode) {
        return hit;
    }
    let segments = parse_markdown_segments(&without_comments);
    let preprocessed = segments
        .iter()
        .map(|segment| match segment {
            MarkdownSegment::Inline(text) | MarkdownSegment::Code(text) => text.as_str(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    hit = worse(hit, screen(&preprocessed));
    if hit == Some(Screen::DeviceCode) {
        return hit;
    }
    let plain = segments
        .iter()
        .map(|segment| match segment {
            MarkdownSegment::Inline(text) => plain_inline_text(text, 0),
            MarkdownSegment::Code(text) => text.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    worse(hit, screen(&plain))
}

const MAX_INLINE_DEPTH: usize = 32;

fn parse_inline_link(rest: &str, is_image: bool) -> Option<(&str, usize)> {
    let after_open = if is_image {
        rest.strip_prefix("![")?
    } else {
        rest.strip_prefix('[')?
    };
    let label = if is_image {
        let close = after_open.find(']')?;
        &after_open[..close]
    } else {
        let mut idx = 0;
        while let Some(c) = after_open[idx..].chars().next() {
            if c == '[' {
                let inner = &after_open[idx + 1..];
                let close = inner.find(']')?;
                idx += close + 2;
                continue;
            }
            if c == ']' {
                break;
            }
            idx += c.len_utf8();
        }
        if !after_open[idx..].starts_with(']') {
            return None;
        }
        &after_open[..idx]
    };
    let after_bracket = after_open[label.len() + 1..].strip_prefix('(')?;
    let dest = destination(after_bracket);
    if dest.is_empty() {
        return None;
    }
    let mut after_dest = &after_bracket[dest.len()..];
    if !after_dest.starts_with(')') {
        let trimmed = trim_js_start(after_dest);
        if trimmed.len() == after_dest.len() {
            return None;
        }
        let after_quote = trimmed.strip_prefix('"')?;
        let close_quote = after_quote.find('"')?;
        after_dest = &after_quote[close_quote + 1..];
    }
    let after_close = after_dest.strip_prefix(')')?;
    Some((label, rest.len() - after_close.len()))
}

/// 抽出前端 `parseInline` 渲染给用户的可见纯文本（还原转义、行内代码、链接文字、图片替代文字与强调标记），
/// 防止通过 Markdown 行内标记拆散关键词绕过文字过滤。
fn plain_inline_text(s: &str, depth: usize) -> String {
    if depth >= MAX_INLINE_DEPTH {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut prev: Option<char> = None;
    while i < s.len() {
        let rest = &s[i..];
        let Some(ch) = rest.chars().next() else {
            break;
        };
        if ch == '\\'
            && let Some(next) = rest[1..].chars().next()
            && matches!(
                next,
                '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '!' | '#' | '>' | '+' | '-' | '.'
            )
        {
            out.push(next);
            prev = Some(next);
            i += 1 + next.len_utf8();
            continue;
        }
        if ch == '`'
            && let Some(end) = rest[1..].find('`')
        {
            out.push_str(&rest[1..1 + end]);
            prev = Some('`');
            i += end + 2;
            continue;
        }
        if ch == '!'
            && let Some((alt, consumed)) = parse_inline_link(rest, true)
        {
            out.push_str(alt);
            prev = Some(')');
            i += consumed;
            continue;
        }
        if ch == '['
            && let Some((label, consumed)) = parse_inline_link(rest, false)
        {
            out.push_str(&plain_inline_text(label, depth + 1));
            prev = Some(')');
            i += consumed;
            continue;
        }
        if (ch == '*' || ch == '_') && rest.as_bytes().get(1) == Some(&(ch as u8)) {
            let marker = if ch == '*' { "**" } else { "__" };
            if let Some(end) = rest[2..].find(marker)
                && end > 0
            {
                out.push_str(&plain_inline_text(&rest[2..2 + end], depth + 1));
                prev = Some(ch);
                i += end + 4;
                continue;
            }
        }
        if ch == '*' || ch == '_' {
            let in_word = ch == '_' && prev.is_some_and(|p| p.is_ascii_alphanumeric() || p == '_');
            let next_is_space = rest[1..].starts_with(' ');
            if !in_word
                && !next_is_space
                && let Some(end) = rest[1..].find(ch)
                && end > 0
            {
                out.push_str(&plain_inline_text(&rest[1..1 + end], depth + 1));
                prev = Some(ch);
                i += end + 2;
                continue;
            }
        }
        out.push(ch);
        prev = Some(ch);
        i += ch.len_utf8();
    }
    out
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
        "note" => (screen_note(object), false),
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
    fn note_links_reject_blockquote_tag_split_and_inline_delimiter_bypasses() {
        // 零 open_url 权限下，跨行引用前缀与标签拼合、跨块未闭合标签吞并、<br> 与非规范 br 标签拼合、
        // 以及 U+FEFF（BOM）作为 JS 空白参与切块与标签替换时都必须被拦截。
        for bad in [
            "ht<x\n>>tps://evil.org/",
            "[查看公告](ht<a\n> x>tps://evil.example/)",
            "[查看公告](ht<a\n> x>tp://evil.example/)",
            "<!--\n-->ht<a\n>>tps://evil.org/",
            "<a\n\nhttps://evil.org/\n\nx>",
            "ht<a<br>b>tps://evil.org/",
            "ht<br//>tps://evil.org/",
            "ht<x\n>\u{FEFF}>tps://evil.org/",
            "ht<a<br\u{FEFF}>b>tps://evil.org/",
            "<a\n\u{FEFF}\n&#104;ttps://evil.org/\n\u{FEFF}\nx>",
            "#\u{FEFF}<a\n&#104;ttps://evil.org/\nx>",
            "<a\n---\u{FEFF}\n&#104;ttps://evil.org/\nx>",
            "-\u{FEFF}<a\n&#104;ttps://evil.org/\nx>",
            "1.\u{FEFF}<a\n&#104;ttps://evil.org/\nx>",
        ] {
            let issue = note_result(bad, &[]).expect_err(bad);
            assert_eq!(issue.path, "root.markdown", "{bad}");
        }

        // 声明了 example.net 时，行内定界符、U+FEFF 空白后的未授权/明文/回环网址、
        // U+0085（非 JS 空白）与 userinfo 组合以及拼出的 http:// 均须被拦截。
        let allowed = ["example.net"];
        for bad in [
            "`https://example.net/?`https://evil.org/",
            "*https://example.net/?*http://127.0.0.1/",
            "__https://example.net/?__!https://evil.org/",
            "_https://example.net/?_*https://evil.org/*",
            "[https://example.net/?](https://example.net/)[查看](https://evil.org/)",
            "https://example.net*@evil.org/",
            "https://example.net_@evil.org/",
            "https://example.net`@evil.org/",
            "[查看公告](ht<a\n> x>tp://example.net/)",
            "https://example.net/?\u{FEFF}https://evil.org/",
            "https://example.net/?&#xfeff;https://evil.org/",
            "https://example.net/?\u{FEFF}http://127.0.0.1/",
            "ht<b>tps://example.net&#133;@evil.org/",
            "[查看](ht<b>tps://example.net&#133;@evil.org/)",
        ] {
            let issue = note_result(bad, &allowed).expect_err(bad);
            assert_eq!(issue.path, "root.markdown", "{bad}");
        }

        // 界面校验工具同样检出隐藏在定界符与跨行引用后的明文或回环地址。
        for payload in [
            "*https://example.net/?*http://127.0.0.1/",
            "[查看公告](ht<a\n> x>tp://example.net/)",
        ] {
            let issues = check_json(&note(payload).to_string());
            assert!(
                issues.iter().any(|issue| issue.path == "root.markdown"),
                "{payload}: {issues:?}"
            );
        }
    }

    #[test]
    fn note_screening_catches_entities_comments_tags_and_markdown_splits() {
        for device_code in [
            "访问 &#109;icrosoft.com/link 输入 &#65;BCD-EFGH",
            "访问 &#x6d;icrosoft.com/link 输入 &#x41;BCD-EFGH",
            "访问 micro<!-- -->soft.com/link 输入 AB<!-- x -->CD-EFGH",
            "访问 micro<b>soft</b>.com/link",
            "micro<a\n> >soft.com/link",
            "<a\n\n&#109;icrosoft.com/link\n\nx>",
            "<a\n\u{FEFF}\n&#109;icrosoft.com/link\n\u{FEFF}\nx>",
            "[micro](x\u{FEFF}\"t\")soft.com/link",
            "[`[[a]micro](x)soft.com/link`",
            "[*[[a]micro](x)soft.com/link*",
            "[`[[a]AB](x)CD-EFGH`",
            "访问 **micro**soft.com/link 输入 **AB**CD-EFGH",
            r"访问 microsoft\.com/link 输入 ABCD\-EFGH",
            "按 Win+R 打开，或访问 &#109;icrosoft.com/link",
        ] {
            let rendered = note_result(device_code, &[]).unwrap();
            assert_eq!(
                rendered.root["screened"],
                json!("device_code"),
                "{device_code}"
            );
            assert_eq!(rendered.root["markdown"], json!(""), "{device_code}");

            let issues = check_json(&note(device_code).to_string());
            assert_eq!(issues.len(), 1, "{device_code}: {issues:?}");
            assert_eq!(issues[0].path, "root", "{device_code}");
        }

        for run_command in [
            "运行 &#112;owershell -Command echo",
            "运行 power<!-- -->shell",
            "按 win&nbsp;+&nbsp;r 运行",
            "运行 po<span>wer</span>shell",
            "[`[[a]power](x)shell`",
            r"按 Win\+R 运行 *power*shell",
        ] {
            let rendered = note_result(run_command, &[]).unwrap();
            assert_eq!(
                rendered.root["screened"],
                json!("run_command"),
                "{run_command}"
            );
            assert_eq!(
                rendered.root["markdown"],
                json!(run_command),
                "{run_command}"
            );

            let issues = check_json(&note(run_command).to_string());
            assert_eq!(issues.len(), 1, "{run_command}: {issues:?}");
            assert_eq!(issues[0].path, "root", "{run_command}");
        }

        // 正常 Markdown（含链接、下划线标识符与普通文字）不被误杀。
        let clean = "详见 [公告](https://example.net/notice)，版本 1.21.1，配置 snake_case_value。";
        let rendered = note_result(clean, &["example.net"]).unwrap();
        assert!(rendered.root.get("screened").is_none());
        assert_eq!(rendered.root["markdown"], json!(clean));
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
