//! 界面描述的校验：样本目录里的合法与非法界面、各条限额的边界、未知属性的去除。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use petalfall_plugin::{
    HostPattern, ValidatedView, ViewContext, ViewError, ViewNode, validate_view,
};
use serde_json::{Value, json};

fn declared_hosts() -> Vec<HostPattern> {
    vec![
        HostPattern::Exact("example.org".to_owned()),
        HostPattern::Suffix("example.com".to_owned()),
    ]
}

fn validate_bytes(bytes: &[u8]) -> Result<ValidatedView, ViewError> {
    let hosts = declared_hosts();
    validate_view(
        bytes,
        &ViewContext {
            open_url_hosts: &hosts,
        },
    )
}

fn validate(value: &Value) -> Result<ValidatedView, ViewError> {
    validate_bytes(value.to_string().as_bytes())
}

fn sample_files(kind: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/views")
        .join(kind);
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("读不了 {}：{e}", dir.display()))
        .map(|entry| entry.expect("目录项可读").path())
        .collect();
    files.sort();
    files
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .expect("样本文件名是 UTF-8")
}

fn validate_file(path: &Path) -> Result<ValidatedView, ViewError> {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("读不了 {}：{e}", path.display()));
    validate_bytes(&bytes)
}

/// 穷举匹配：新增变体时这里编译不过，提醒给它补非法样本。
fn variant_name(error: &ViewError) -> &'static str {
    match error {
        ViewError::TooLarge => "TooLarge",
        ViewError::Malformed { .. } => "Malformed",
        ViewError::TooManyNodes => "TooManyNodes",
        ViewError::TooDeep => "TooDeep",
        ViewError::StringTooLong { .. } => "StringTooLong",
        ViewError::ControlCharacter { .. } => "ControlCharacter",
        ViewError::InvalidAction { .. } => "InvalidAction",
        ViewError::PayloadTooLarge { .. } => "PayloadTooLarge",
        ViewError::ButtonTarget { .. } => "ButtonTarget",
        ViewError::OpenUrlNotAllowed { .. } => "OpenUrlNotAllowed",
        ViewError::ProgressOutOfRange { .. } => "ProgressOutOfRange",
        ViewError::InvalidTrailing { .. } => "InvalidTrailing",
        ViewError::DuplicateKey { .. } => "DuplicateKey",
    }
}

fn collect_types(node: &ViewNode, seen: &mut BTreeSet<&'static str>) {
    let name = match node {
        ViewNode::Column { children, .. } => {
            children.iter().for_each(|child| collect_types(child, seen));
            "column"
        }
        ViewNode::Row { children, .. } => {
            children.iter().for_each(|child| collect_types(child, seen));
            "row"
        }
        ViewNode::List { items, .. } => {
            for trailing in items.iter().filter_map(|item| item.trailing.as_deref()) {
                collect_types(trailing, seen);
            }
            "list"
        }
        ViewNode::Text { .. } => "text",
        ViewNode::Kv { .. } => "kv",
        ViewNode::Button { .. } => "button",
        ViewNode::Badge { .. } => "badge",
        ViewNode::Banner { .. } => "banner",
        ViewNode::Progress { .. } => "progress",
        ViewNode::Empty { .. } => "empty",
        ViewNode::Divider { .. } => "divider",
        ViewNode::Note { .. } => "note",
    };
    seen.insert(name);
}

fn string_too_long(path: &str) -> ViewError {
    ViewError::StringTooLong {
        path: path.to_owned(),
    }
}

fn control_character(path: &str) -> ViewError {
    ViewError::ControlCharacter {
        path: path.to_owned(),
    }
}

#[test]
fn valid_samples_pass_and_cover_every_node_type() {
    let mut seen = BTreeSet::new();
    for file in sample_files("valid") {
        let view =
            validate_file(&file).unwrap_or_else(|e| panic!("{} 应当合法：{e}", file_name(&file)));
        // 交给前端的是规范 JSON，它自己必须仍是同一份合法界面。
        let again = validate(&view.to_json())
            .unwrap_or_else(|e| panic!("{} 的规范 JSON 应当合法：{e}", file_name(&file)));
        assert_eq!(again, view, "{}", file_name(&file));
        collect_types(view.root(), &mut seen);
    }
    let all: BTreeSet<&str> = [
        "column", "row", "text", "kv", "button", "badge", "banner", "progress", "list", "empty",
        "divider", "note",
    ]
    .into_iter()
    .collect();
    assert_eq!(seen, all);
}

#[test]
fn notice_board_sample_has_exactly_200_nodes() {
    let file = sample_files("valid")
        .into_iter()
        .find(|f| file_name(f) == "notice-board.json")
        .expect("有公告板样本");
    let view = validate_file(&file).expect("公告板合法");
    assert_eq!(view.node_count(), 200);
}

#[test]
fn invalid_samples_fail_with_the_variant_in_their_name() {
    let malformed = || ViewError::Malformed {
        reason: String::new(),
    };
    let expected: Vec<(&str, ViewError)> = vec![
        (
            "ButtonTarget.both.json",
            ViewError::ButtonTarget {
                path: "root".into(),
            },
        ),
        (
            "ButtonTarget.neither.json",
            ViewError::ButtonTarget {
                path: "root".into(),
            },
        ),
        (
            "ControlCharacter.bidi.json",
            control_character("root.children[1].label"),
        ),
        (
            "ControlCharacter.c1.json",
            control_character("root.items[0].value"),
        ),
        (
            "ControlCharacter.carriage-return.json",
            control_character("root.text"),
        ),
        (
            "ControlCharacter.newline-in-title.json",
            control_character("root.title"),
        ),
        (
            "DuplicateKey.children.json",
            ViewError::DuplicateKey {
                path: "root".into(),
                key: "a".into(),
            },
        ),
        (
            "DuplicateKey.list-items.json",
            ViewError::DuplicateKey {
                path: "root.children[0]".into(),
                key: "x".into(),
            },
        ),
        (
            "InvalidAction.json",
            ViewError::InvalidAction {
                path: "root.children[0]".into(),
            },
        ),
        (
            "InvalidTrailing.json",
            ViewError::InvalidTrailing {
                path: "root.children[1].items[1]".into(),
            },
        ),
        ("Malformed.missing-children.json", malformed()),
        ("Malformed.unknown-tone.json", malformed()),
        ("Malformed.unknown-type.json", malformed()),
        (
            "OpenUrlNotAllowed.host.json",
            ViewError::OpenUrlNotAllowed {
                path: "root".into(),
            },
        ),
        (
            "OpenUrlNotAllowed.http.json",
            ViewError::OpenUrlNotAllowed {
                path: "root".into(),
            },
        ),
        (
            "OpenUrlNotAllowed.unparsable.json",
            ViewError::OpenUrlNotAllowed {
                path: "root".into(),
            },
        ),
        (
            "PayloadTooLarge.json",
            ViewError::PayloadTooLarge {
                path: "root".into(),
            },
        ),
        (
            "ProgressOutOfRange.json",
            ViewError::ProgressOutOfRange {
                path: "root".into(),
            },
        ),
        (
            "StringTooLong.json",
            string_too_long("root.children[0].text"),
        ),
        ("TooDeep.json", ViewError::TooDeep),
        ("TooLarge.json", ViewError::TooLarge),
        ("TooManyNodes.json", ViewError::TooManyNodes),
    ];

    let files = sample_files("invalid");
    let on_disk: Vec<&str> = files.iter().map(|f| file_name(f)).collect();
    let listed: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
    assert_eq!(on_disk, listed, "样本目录与这张表要一一对应");

    for (file, (name, want)) in files.iter().zip(&expected) {
        let got = validate_file(file).expect_err(name);
        let prefix = name.split('.').next().expect("文件名非空");
        assert_eq!(variant_name(&got), prefix, "{name}：文件名要写变体名");
        match (&got, want) {
            // serde 的报错原文随版本变，只钉变体。
            (ViewError::Malformed { .. }, ViewError::Malformed { .. }) => {}
            _ => assert_eq!(&got, want, "{name}"),
        }
    }

    let covered: BTreeSet<&str> = expected.iter().map(|(_, e)| variant_name(e)).collect();
    assert_eq!(covered.len(), 13, "每个变体至少一个样本：{covered:?}");
}

#[test]
fn to_json_drops_unknown_properties_and_keeps_the_rest() {
    let input = json!({
        "type": "column", "key": "board", "gap": "loose", "style": "color: red",
        "children": [
            {"type": "text", "key": "t", "text": "标题", "role": "heading", "tone": "neutral",
             "emphasis": false, "html": "<b>标题</b>"},
            {"type": "button", "key": "b", "label": "打开", "variant": "secondary", "disabled": false,
             "action": "open", "payload": {"style": "插件自己的数据原样保留", "n": [1, 2]},
             "onClick": "alert(1)"},
            {"type": "kv", "items": [{"label": "地址", "value": "play.example.org", "color": "red"}]},
            {"type": "list", "items": [
                {"key": "i", "title": "条目", "icon": "x.png",
                 "trailing": {"type": "badge", "text": "新", "tone": "info", "color": "#f00"}}
            ]},
            {"type": "progress", "value": 0.5, "tone": "neutral", "animated": true}
        ]
    });
    let expected = json!({
        "type": "column", "key": "board", "gap": "loose",
        "children": [
            {"type": "text", "key": "t", "text": "标题", "role": "heading", "tone": "neutral",
             "emphasis": false},
            {"type": "button", "key": "b", "label": "打开", "variant": "secondary", "disabled": false,
             "action": "open", "payload": {"style": "插件自己的数据原样保留", "n": [1, 2]}},
            {"type": "kv", "items": [{"label": "地址", "value": "play.example.org"}]},
            {"type": "list", "items": [
                {"key": "i", "title": "条目",
                 "trailing": {"type": "badge", "text": "新", "tone": "info"}}
            ]},
            {"type": "progress", "value": 0.5, "tone": "neutral"}
        ]
    });
    let view = validate(&input).expect("带未知属性的界面仍合法");
    assert_eq!(view.to_json(), expected);
}

#[test]
fn byte_limit_is_checked_before_parsing() {
    let mut at_limit = br#"{"type":"divider"}"#.to_vec();
    at_limit.resize(512 * 1024, b' ');
    assert_eq!(
        validate_bytes(&at_limit)
            .expect("恰好 512 KiB 通过")
            .node_count(),
        1
    );

    at_limit.push(b' ');
    assert_eq!(validate_bytes(&at_limit), Err(ViewError::TooLarge));

    // 没解析就拒了：超长的乱码也是 TooLarge 而不是 Malformed。
    assert_eq!(
        validate_bytes(&vec![b'{'; 512 * 1024 + 1]),
        Err(ViewError::TooLarge)
    );
}

#[test]
fn node_limit_counts_list_and_kv_items() {
    // 根、列表、键值各算一个节点，再加上每个条目。
    let board = |list_items: usize, kv_items: usize| {
        json!({"type": "column", "children": [
            {"type": "list", "items": (0..list_items)
                .map(|i| json!({"key": format!("i{i}"), "title": "条目"}))
                .collect::<Vec<_>>()},
            {"type": "kv", "items": (0..kv_items)
                .map(|_| json!({"label": "名", "value": "值"}))
                .collect::<Vec<_>>()},
        ]})
    };
    assert_eq!(
        validate(&board(998, 999))
            .expect("恰好 2000 个节点通过")
            .node_count(),
        2000
    );
    assert_eq!(validate(&board(999, 999)), Err(ViewError::TooManyNodes));
    assert_eq!(validate(&board(998, 1000)), Err(ViewError::TooManyNodes));

    let dividers =
        |n: usize| json!({"type": "column", "children": vec![json!({"type": "divider"}); n]});
    assert_eq!(
        validate(&dividers(1999))
            .expect("恰好 2000 个节点通过")
            .node_count(),
        2000
    );
    assert_eq!(validate(&dividers(2000)), Err(ViewError::TooManyNodes));
}

fn wrapped(mut node: Value, columns: usize) -> Value {
    for _ in 0..columns {
        node = json!({"type": "column", "children": [node]});
    }
    node
}

#[test]
fn depth_limit_is_twelve_levels() {
    let divider = json!({"type": "divider"});
    assert!(validate(&wrapped(divider.clone(), 11)).is_ok(), "12 层通过");
    assert_eq!(validate(&wrapped(divider, 12)), Err(ViewError::TooDeep));

    // 列表项不另占一层，尾部比列表深一层。
    let list = |trailing: bool| {
        let mut item = json!({"key": "a", "title": "条目"});
        if trailing {
            item["trailing"] = json!({"type": "badge", "text": "新"});
        }
        json!({"type": "list", "items": [item]})
    };
    assert!(
        validate(&wrapped(list(false), 11)).is_ok(),
        "第 12 层的列表"
    );
    assert!(validate(&wrapped(list(true), 10)).is_ok(), "尾部在第 12 层");
    assert_eq!(validate(&wrapped(list(true), 11)), Err(ViewError::TooDeep));
}

#[test]
fn nesting_far_past_the_limit_is_rejected_without_exhausting_the_stack() {
    // 校验跑在启动器进程里，插件交来的深嵌套不能撑爆它的栈：解析器自带的递归上限先拒。
    let levels = 10_000;
    let columns = format!(
        "{}{}{}",
        r#"{"type":"column","children":["#.repeat(levels),
        r#"{"type":"divider"}"#,
        "]}".repeat(levels)
    );
    let payload = format!(
        r#"{{"type":"button","label":"按钮","action":"go","payload":{}{}}}"#,
        "[".repeat(levels),
        "]".repeat(levels)
    );
    for view in [columns, payload] {
        assert!(matches!(
            validate_bytes(view.as_bytes()),
            Err(ViewError::Malformed { .. })
        ));
    }
}

#[test]
fn string_limit_is_4096_bytes_not_characters() {
    let at_limit = "樱".repeat(1365) + "a";
    assert_eq!(at_limit.len(), 4096);
    assert!(validate(&json!({"type": "text", "text": at_limit})).is_ok());

    let over = at_limit + "a";
    assert_eq!(
        validate(&json!({"type": "text", "text": over})),
        Err(string_too_long("root.text"))
    );
    assert_eq!(
        validate(&json!({"type": "divider", "key": "k".repeat(4097)})),
        Err(string_too_long("root.key"))
    );
    assert_eq!(
        validate(
            &json!({"type": "list", "items": [{"key": "a", "title": "条目", "subtitle": over}]})
        ),
        Err(string_too_long("root.items[0].subtitle"))
    );
}

#[test]
fn newline_is_allowed_only_in_text_and_markdown() {
    for allowed in [
        json!({"type": "text", "text": "一\n二"}),
        json!({"type": "badge", "text": "一\n二"}),
        json!({"type": "banner", "tone": "info", "title": "标题", "text": "一\n二"}),
        json!({"type": "empty", "title": "标题", "text": "一\n二"}),
        json!({"type": "note", "markdown": "# 一\n\n二"}),
        json!({"type": "button", "label": "制表\t可以", "action": "a"}),
    ] {
        assert!(validate(&allowed).is_ok(), "{allowed}");
    }

    let rejected = [
        (
            json!({"type": "button", "label": "一\n二", "action": "a"}),
            "root.label",
        ),
        (
            json!({"type": "banner", "tone": "info", "title": "一\n二"}),
            "root.title",
        ),
        (json!({"type": "empty", "title": "一\n二"}), "root.title"),
        (
            json!({"type": "progress", "value": null, "label": "一\n二"}),
            "root.label",
        ),
        (
            json!({"type": "kv", "items": [{"label": "名", "value": "一\n二"}]}),
            "root.items[0].value",
        ),
        (
            json!({"type": "list", "items": [{"key": "a", "title": "一\n二"}]}),
            "root.items[0].title",
        ),
        (json!({"type": "divider", "key": "一\n二"}), "root.key"),
    ];
    for (view, path) in rejected {
        assert_eq!(validate(&view), Err(control_character(path)), "{view}");
    }
}

#[test]
fn control_and_bidi_characters_are_rejected_even_in_text() {
    for c in [
        '\r', '\u{0}', '\u{1b}', '\u{7f}', '\u{85}', '\u{9f}', '\u{61c}', '\u{200e}', '\u{200f}',
        '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}', '\u{2028}', '\u{2029}',
    ] {
        let text = format!("前{c}后");
        assert_eq!(
            validate(&json!({"type": "text", "text": text})),
            Err(control_character("root.text")),
            "U+{:04X}",
            c as u32
        );
        assert_eq!(
            validate(&json!({"type": "note", "markdown": text})),
            Err(control_character("root.markdown")),
            "U+{:04X}",
            c as u32
        );
    }
    // 零宽连接符、带变音的字母不是控制字符。
    assert!(validate(&json!({"type": "text", "text": "樱花 é \u{200d}"})).is_ok());
}

#[test]
fn action_must_match_its_format() {
    let button = |action: &str| json!({"type": "button", "label": "按钮", "action": action});
    for ok in [
        "a",
        "0",
        "vote.cast",
        "open-detail_2",
        &format!("a{}", "b".repeat(63)),
    ] {
        assert!(validate(&button(ok)).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "Reload",
        "_x",
        ".x",
        "-x",
        "a b",
        "a/b",
        "樱",
        &format!("a{}", "b".repeat(64)),
    ] {
        assert_eq!(
            validate(&button(bad)),
            Err(ViewError::InvalidAction {
                path: "root".into()
            }),
            "{bad}"
        );
    }
}

#[test]
fn payload_is_limited_by_serialized_size_only() {
    let button = |payload: Value| json!({"type": "button", "label": "按钮", "action": "go", "payload": payload});
    // 字符串序列化后多两个引号。
    assert!(validate(&button(json!("a".repeat(4094)))).is_ok());
    assert_eq!(
        validate(&button(json!("a".repeat(4095)))),
        Err(ViewError::PayloadTooLarge {
            path: "root".into()
        })
    );
    // payload 不显示，其中的换行与控制字符照样回传给插件。
    assert!(validate(&button(json!({"text": "一\n二\u{202e}"}))).is_ok());
}

#[test]
fn progress_value_is_within_zero_and_one_or_null() {
    for value in [json!(0.0), json!(1.0), json!(0), json!(1), json!(null)] {
        assert!(
            validate(&json!({"type": "progress", "value": value})).is_ok(),
            "{value}"
        );
    }
    assert!(
        validate(&json!({"type": "progress"})).is_ok(),
        "不写 value 即不确定进度"
    );
    for value in [json!(-0.01), json!(1.01), json!(1e300)] {
        assert_eq!(
            validate(&json!({"type": "progress", "value": value})),
            Err(ViewError::ProgressOutOfRange {
                path: "root".into()
            }),
            "{value}"
        );
    }
}

#[test]
fn keys_only_need_to_be_unique_among_siblings() {
    let view = json!({"type": "column", "key": "a", "children": [
        {"type": "column", "key": "a", "children": [{"type": "text", "key": "a", "text": "一"}]},
        {"type": "row", "key": "b", "children": [{"type": "text", "key": "a", "text": "二"}]},
        {"type": "list", "key": "c", "items": [
            {"key": "a", "title": "条目", "trailing": {"type": "badge", "key": "a", "text": "新"}}
        ]},
        {"type": "list", "key": "d", "items": [{"key": "a", "title": "条目"}]},
        {"type": "divider"},
        {"type": "divider"},
    ]});
    assert!(validate(&view).is_ok());
}

#[test]
fn open_url_outside_declared_hosts_is_rejected() {
    let button = |url: &str| json!({"type": "button", "label": "打开", "openUrl": url});
    for url in [
        "http://example.org/rules",
        "https://example.net/",
        "https://example.com/",
        "https://user:pass@example.org/",
        "https://93.184.216.34/",
        "not a url",
    ] {
        assert_eq!(
            validate(&button(url)),
            Err(ViewError::OpenUrlNotAllowed {
                path: "root".into()
            }),
            "{url}"
        );
    }
    // 网址解析会悄悄去掉换行，必须在那之前拦下。
    assert_eq!(
        validate(&button("https://exa\nmple.org/")),
        Err(control_character("root.openUrl"))
    );
}

#[test]
fn open_url_inside_declared_hosts_is_accepted() {
    let button = |url: &str| json!({"type": "button", "label": "打开", "openUrl": url});
    for url in [
        "https://example.org/rules",
        "https://wiki.example.com/page?id=1",
    ] {
        let view = validate(&button(url)).unwrap_or_else(|e| panic!("{url}：{e}"));
        assert_eq!(view.to_json()["openUrl"], url);
    }
}
