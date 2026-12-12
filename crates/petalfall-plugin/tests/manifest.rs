//! 清单的解析与拒装规则：`testdata/manifests/` 的样本逐个过一遍，再按字段钉住边界。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use petalfall_plugin::manifest::{
    Author, ChoiceOption, CommandContrib, Contributes, Incompatibility, LocalId, Manifest,
    ManifestError, PackagePath, PanelContrib, SettingContrib,
};
use petalfall_plugin::permission::{HostPattern, PermissionDecl, PermissionKind};
use petalfall_plugin::{API_LEVEL, ApiSurface, PluginId, check_compatible, limits, parse_manifest};
use serde_json::{Value, json};

fn samples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/manifests")
}

fn sample(relative: &str) -> Vec<u8> {
    let path = samples_dir().join(relative);
    std::fs::read(&path).unwrap_or_else(|err| panic!("无法读取样本 {}：{err}", path.display()))
}

fn parse(value: &Value) -> Result<Manifest, ManifestError> {
    parse_manifest(value.to_string().as_bytes())
}

fn local(id: &str) -> LocalId {
    LocalId::parse(id).expect("测试用局部 id 合规")
}

fn url(raw: &str) -> url::Url {
    url::Url::parse(raw).expect("测试网址合法")
}

/// 最小的合法清单，各测试在它上面改一处。
fn base() -> Value {
    json!({
        "manifest_version": 1,
        "id": "net.example.notice-board",
        "name": "服务器公告板",
        "description": "在实例页显示服务器公告。",
        "version": "1.3.0",
        "api": 1,
        "main": "main.js",
        "license": "MIT",
    })
}

fn with(field: &str, value: Value) -> Value {
    let mut manifest = base();
    manifest[field] = value;
    manifest
}

fn without(field: &str) -> Value {
    let mut manifest = base();
    manifest
        .as_object_mut()
        .expect("基础清单是对象")
        .remove(field);
    manifest
}

fn with_contributes(contributes: Value) -> Value {
    with("contributes", contributes)
}

fn with_permissions(permissions: Value) -> Value {
    with("permissions", permissions)
}

fn assert_invalid_contribution(
    result: Result<Manifest, ManifestError>,
    expected_kind: &str,
    expected_index: usize,
) {
    match result {
        Err(ManifestError::InvalidContribution { kind, index, .. })
            if kind == expected_kind && index == expected_index => {}
        other => panic!("应判 {expected_kind} 第 {expected_index} 项不合规，实际是 {other:?}"),
    }
}

fn assert_invalid_text(result: Result<Manifest, ManifestError>, expected_field: &str) {
    match result {
        Err(ManifestError::InvalidText { field, .. }) if field == expected_field => {}
        other => panic!("应判 {expected_field} 文字不合规，实际是 {other:?}"),
    }
}

fn assert_invalid_permission(result: Result<Manifest, ManifestError>, expected_kind: &str) {
    match result {
        Err(ManifestError::InvalidPermission { kind, .. }) if kind == expected_kind => {}
        other => panic!("应判权限 {expected_kind} 不合规，实际是 {other:?}"),
    }
}

#[test]
fn notice_board_example_parses_into_the_expected_manifest() {
    let manifest = parse_manifest(&sample("valid/notice-board.json")).expect("公告板示例合法");
    let expected = Manifest {
        id: PluginId::parse("net.example.notice-board").expect("id 合规"),
        name: "服务器公告板".into(),
        description: "在实例页显示服务器公告。".into(),
        version: semver::Version::new(1, 3, 0),
        api: 1,
        experimental: vec![],
        main: Some(PackagePath::parse("main.js").expect("路径合规")),
        icon: Some(PackagePath::parse("assets/icon.png").expect("路径合规")),
        authors: vec![Author {
            name: "Example 服务器组".into(),
            url: Some(url("https://example.net")),
        }],
        license: "MIT".into(),
        repository: Some(url("https://github.com/example/notice-board")),
        contributes: Contributes {
            commands: vec![
                CommandContrib {
                    id: local("refresh"),
                    title: "刷新服务器公告".into(),
                    keywords: vec!["公告".into()],
                    open_url: None,
                },
                CommandContrib {
                    id: local("site"),
                    title: "打开服务器官网".into(),
                    keywords: vec![],
                    open_url: Some(url("https://example.net/")),
                },
            ],
            instance_panels: vec![PanelContrib {
                id: local("board"),
                title: "服务器公告".into(),
                estimated_rows: 4,
            }],
            settings: vec![SettingContrib::Toggle {
                key: local("show_archived"),
                title: "显示已过期的公告".into(),
                default: false,
            }],
        },
        permissions: vec![
            PermissionDecl {
                kind: PermissionKind::Network,
                hosts: vec![HostPattern::Exact("api.example.net".into())],
                reason: "读取服务器公告".into(),
            },
            PermissionDecl {
                kind: PermissionKind::InstancesRead,
                hosts: vec![],
                reason: "判断此实例连接的服务器".into(),
            },
            PermissionDecl {
                kind: PermissionKind::Notify,
                hosts: vec![],
                reason: "公告更新时发出通知".into(),
            },
            PermissionDecl {
                kind: PermissionKind::OpenUrl,
                hosts: vec![HostPattern::Exact("example.net".into())],
                reason: "打开公告原文与官网".into(),
            },
        ],
        ignored_fields: vec![],
    };
    assert_eq!(manifest, expected);
    assert_eq!(check_compatible(&manifest, ApiSurface::Stable), Ok(()));
}

#[test]
fn declarative_example_has_no_main_and_only_a_url_command() {
    let manifest = parse_manifest(&sample("valid/declarative.json")).expect("纯声明版合法");
    assert_eq!(manifest.main, None);
    assert_eq!(
        manifest.contributes.commands,
        vec![CommandContrib {
            id: local("site"),
            title: "打开服务器官网".into(),
            keywords: vec![],
            open_url: Some(url("https://example.net/")),
        }]
    );
    assert!(manifest.contributes.instance_panels.is_empty());
    assert_eq!(manifest.permissions.len(), 1);
    assert_eq!(manifest.permissions[0].kind, PermissionKind::OpenUrl);
}

type Expectation = fn(&ManifestError) -> bool;

/// 每个非法样本应得到的错误。文件名 `--` 之前的部分是错误码，`--` 之后区分同一变体的不同情形。
fn invalid_samples() -> [(&'static str, Expectation); 28] {
    [
        ("not_json.json", |e| {
            matches!(e, ManifestError::NotJson { .. })
        }),
        ("not_object.json", |e| *e == ManifestError::NotObject),
        ("missing_field.json", |e| {
            *e == ManifestError::MissingField { field: "license" }
        }),
        ("wrong_type.json", |e| {
            *e == ManifestError::WrongType {
                field: "api".into(),
            }
        }),
        ("unsupported_manifest_version.json", |e| {
            *e == ManifestError::UnsupportedManifestVersion { found: "2".into() }
        }),
        ("invalid_id.json", |e| *e == ManifestError::InvalidId),
        (
            "invalid_text.json",
            |e| matches!(e, ManifestError::InvalidText { field, .. } if field == "description"),
        ),
        (
            "invalid_text--bidi.json",
            |e| matches!(e, ManifestError::InvalidText { field, .. } if field == "name"),
        ),
        ("forbidden_name.json", |e| {
            *e == ManifestError::ForbiddenName {
                field: "authors[0].name".into(),
                word: "Microsoft".into(),
            }
        }),
        ("forbidden_name--product.json", |e| {
            *e == ManifestError::ForbiddenName {
                field: "name".into(),
                word: petalfall_base::brand::APP_NAME.into(),
            }
        }),
        ("invalid_version.json", |e| {
            *e == ManifestError::InvalidVersion
        }),
        ("invalid_api_level.json", |e| {
            *e == ManifestError::InvalidApiLevel
        }),
        ("invalid_path.json", |e| {
            matches!(e, ManifestError::InvalidPath { field: "main", .. })
        }),
        ("invalid_path--device-name.json", |e| {
            matches!(e, ManifestError::InvalidPath { field: "main", .. })
        }),
        ("invalid_license.json", |e| {
            *e == ManifestError::InvalidLicense
        }),
        ("invalid_url.json", |e| {
            *e == ManifestError::InvalidUrl {
                field: "repository".into(),
            }
        }),
        ("unknown_contribution.json", |e| {
            *e == ManifestError::UnknownContribution {
                kind: "hooks".into(),
            }
        }),
        ("unknown_contribution--setting-type.json", |e| {
            *e == ManifestError::UnknownContribution {
                kind: "setting.text".into(),
            }
        }),
        ("invalid_contribution.json", |e| {
            matches!(
                e,
                ManifestError::InvalidContribution {
                    kind: "instance_panels",
                    index: 1,
                    ..
                }
            )
        }),
        ("duplicate_id.json", |e| {
            *e == ManifestError::DuplicateId {
                kind: "commands",
                id: "refresh".into(),
            }
        }),
        ("missing_main.json", |e| {
            *e == ManifestError::MissingMain {
                kind: "instance_panels",
            }
        }),
        ("unknown_permission.json", |e| {
            *e == ManifestError::UnknownPermission {
                kind: "launch.observe".into(),
            }
        }),
        ("never_granted.json", |e| {
            *e == ManifestError::NeverGranted {
                kind: "account.token".into(),
            }
        }),
        ("never_granted--with-unknown-key.json", |e| {
            *e == ManifestError::NeverGranted {
                kind: "files.write".into(),
            }
        }),
        ("unknown_permission_key.json", |e| {
            *e == ManifestError::UnknownPermissionKey {
                kind: "network".into(),
                key: "paths".into(),
            }
        }),
        (
            "invalid_permission.json",
            |e| matches!(e, ManifestError::InvalidPermission { kind, .. } if kind == "network"),
        ),
        ("duplicate_permission.json", |e| {
            *e == ManifestError::DuplicatePermission {
                kind: "notify".into(),
            }
        }),
        ("undeclared_open_url_host.json", |e| {
            *e == ManifestError::UndeclaredOpenUrlHost {
                command: "site".into(),
            }
        }),
    ]
}

/// 全部变体的错误码。`too_large` 的样本由测试现场生成，不占一个 64 KiB 的文件。
const ALL_CODES: &[&str] = &[
    "too_large",
    "not_json",
    "not_object",
    "missing_field",
    "wrong_type",
    "unsupported_manifest_version",
    "invalid_id",
    "invalid_text",
    "forbidden_name",
    "invalid_version",
    "invalid_api_level",
    "invalid_path",
    "invalid_license",
    "invalid_url",
    "unknown_contribution",
    "invalid_contribution",
    "duplicate_id",
    "missing_main",
    "unknown_permission",
    "never_granted",
    "unknown_permission_key",
    "invalid_permission",
    "duplicate_permission",
    "undeclared_open_url_host",
];

#[test]
fn every_invalid_sample_is_rejected_with_its_variant() {
    let table = invalid_samples();
    let mut covered = BTreeSet::from(["too_large"]);
    for (file, expected) in &table {
        let code = file
            .trim_end_matches(".json")
            .split("--")
            .next()
            .expect("split 至少产出一段");
        let err = parse_manifest(&sample(&format!("invalid/{file}")))
            .expect_err(&format!("{file} 应被拒装"));
        assert!(expected(&err), "{file} 得到的错误不符：{err:?}");
        assert_eq!(err.code(), code, "{file} 的错误码");
        covered.insert(code);
    }
    assert_eq!(covered, ALL_CODES.iter().copied().collect::<BTreeSet<_>>());

    let on_disk: BTreeSet<String> = std::fs::read_dir(samples_dir().join("invalid"))
        .expect("非法样本目录存在")
        .map(|entry| {
            entry
                .expect("可以列出目录项")
                .file_name()
                .into_string()
                .expect("样本文件名是 UTF-8")
        })
        .collect();
    let listed: BTreeSet<String> = table.iter().map(|(file, _)| (*file).to_owned()).collect();
    assert_eq!(on_disk, listed, "非法样本目录与测试表不一致");
}

#[test]
fn size_limit_is_checked_before_parsing() {
    let mut at_limit = base().to_string().into_bytes();
    at_limit.resize(limits::MANIFEST_MAX_BYTES, b' ');
    assert!(parse_manifest(&at_limit).is_ok());

    at_limit.push(b' ');
    assert_eq!(parse_manifest(&at_limit), Err(ManifestError::TooLarge));
    // 超限的不先解析：坏 JSON 也报超限。
    let garbage = vec![b'{'; limits::MANIFEST_MAX_BYTES + 1];
    assert_eq!(parse_manifest(&garbage), Err(ManifestError::TooLarge));
}

#[test]
fn only_unknown_kinds_need_a_newer_launcher() {
    let newer = [
        ManifestError::UnknownContribution {
            kind: "hooks".into(),
        },
        ManifestError::UnknownPermission {
            kind: "launch.observe".into(),
        },
        ManifestError::UnknownPermissionKey {
            kind: "network".into(),
            key: "ports".into(),
        },
    ];
    for err in &newer {
        assert!(err.needs_newer_launcher(), "{err:?}");
    }
    let not_newer = [
        ManifestError::NeverGranted {
            kind: "account.token".into(),
        },
        ManifestError::UnsupportedManifestVersion { found: "2".into() },
        ManifestError::InvalidApiLevel,
        ManifestError::TooLarge,
    ];
    for err in &not_newer {
        assert!(!err.needs_newer_launcher(), "{err:?}");
    }
}

#[test]
fn unknown_top_level_fields_are_ignored_and_listed() {
    let mut manifest = base();
    manifest["homepage"] = json!("https://example.net");
    manifest["x_build"] = json!({"ci": true});
    let parsed = parse(&manifest).expect("多出的顶层字段只忽略");
    assert_eq!(parsed.ignored_fields, ["homepage", "x_build"]);
    assert_eq!(
        parse(&base()).expect("合法").ignored_fields,
        Vec::<String>::new()
    );
}

#[test]
fn manifest_version_must_be_the_integer_one() {
    assert!(parse(&with("manifest_version", json!(1))).is_ok());
    for (value, found) in [
        (json!(2), "2"),
        (json!(0), "0"),
        (json!(1.0), "1.0"),
        (json!("1"), "\"1\""),
    ] {
        assert_eq!(
            parse(&with("manifest_version", value)),
            Err(ManifestError::UnsupportedManifestVersion {
                found: found.into()
            })
        );
    }
    assert_eq!(
        parse(&without("manifest_version")),
        Err(ManifestError::MissingField {
            field: "manifest_version"
        })
    );
}

#[test]
fn required_fields_are_reported_by_name() {
    for field in ["id", "name", "description", "version", "api", "license"] {
        match parse(&without(field)) {
            Err(ManifestError::MissingField { field: missing }) => assert_eq!(missing, field),
            other => panic!("缺 {field} 应报缺字段，实际是 {other:?}"),
        }
    }
    assert_eq!(parse_manifest(b"[]"), Err(ManifestError::NotObject));
    assert_eq!(
        parse_manifest(b"\"net.example.a\""),
        Err(ManifestError::NotObject)
    );
}

#[test]
fn present_fields_must_have_their_type_and_null_is_not_absent() {
    for (field, value) in [
        ("id", json!(1)),
        ("name", json!(["服务器公告板"])),
        ("version", json!(1)),
        ("api", json!("1")),
        ("main", Value::Null),
        ("icon", json!(true)),
        ("repository", json!({})),
        ("experimental", json!("net.fetch")),
        ("authors", json!({"name": "x"})),
        ("contributes", json!([])),
        ("permissions", json!({})),
    ] {
        assert_eq!(
            parse(&with(field, value)),
            Err(ManifestError::WrongType {
                field: field.into()
            }),
            "{field}"
        );
    }
    assert_eq!(
        parse(&with_contributes(json!({"commands": {}}))),
        Err(ManifestError::WrongType {
            field: "contributes.commands".into()
        })
    );
    assert_eq!(
        parse(&with("authors", json!(["Example"]))),
        Err(ManifestError::WrongType {
            field: "authors[0]".into()
        })
    );
    assert_eq!(
        parse(&with("authors", json!([{"url": "https://example.net"}]))),
        Err(ManifestError::WrongType {
            field: "authors[0].name".into()
        })
    );
    assert_eq!(
        parse(&with_permissions(json!(["notify"]))),
        Err(ManifestError::WrongType {
            field: "permissions[0]".into()
        })
    );
    assert_eq!(
        parse(&with_permissions(json!([{"reason": "x"}]))),
        Err(ManifestError::WrongType {
            field: "permissions[0].kind".into()
        })
    );
}

#[test]
fn name_and_description_are_plain_text_within_their_lengths() {
    assert!(parse(&with("name", json!("公".repeat(32)))).is_ok());
    assert_invalid_text(parse(&with("name", json!("公".repeat(33)))), "name");
    assert_invalid_text(parse(&with("name", json!(""))), "name");
    assert_invalid_text(parse(&with("name", json!("公告\t板"))), "name");
    assert_invalid_text(parse(&with("name", json!("公告\u{2066}板"))), "name");

    assert!(parse(&with("description", json!("述".repeat(200)))).is_ok());
    assert_invalid_text(
        parse(&with("description", json!("述".repeat(201)))),
        "description",
    );
    assert_invalid_text(
        parse(&with("description", json!("第一行\r\n第二行"))),
        "description",
    );
    assert_invalid_text(
        parse(&with("description", json!("公告\u{202A}"))),
        "description",
    );
    // 不是双向控制符的格式字符不在名单里。
    assert!(parse(&with("description", json!("公告\u{200B}"))).is_ok());
}

#[test]
fn forbidden_words_are_found_through_disguises() {
    let forbidden = |name: &str| match parse(&with("name", json!(name))) {
        Err(ManifestError::ForbiddenName { field, word }) => {
            assert_eq!(field, "name");
            Some(word)
        }
        Ok(_) => None,
        Err(other) => panic!("{name} 得到意外的错误 {other:?}"),
    };
    assert_eq!(
        forbidden("Ｐｅｔａｌｆａｌｌ 助手").as_deref(),
        Some("Petalfall")
    );
    assert_eq!(forbidden("PETAL-FALL tools").as_deref(), Some("Petalfall"));
    assert_eq!(forbidden("落·樱 小工具").as_deref(), Some("落樱"));
    assert_eq!(forbidden("m o j a n g 新闻").as_deref(), Some("Mojang"));
    assert_eq!(forbidden("官方公告").as_deref(), Some("官方"));
    assert_eq!(forbidden("系统 信息").as_deref(), Some("系统"));
    assert_eq!(forbidden("安全 中心").as_deref(), Some("安全中心"));
    assert_eq!(forbidden("在线客服").as_deref(), Some("客服"));
    assert_eq!(forbidden("微软账户助手").as_deref(), Some("微软"));
    assert_eq!(forbidden("落·櫻 小工具").as_deref(), Some("落櫻"));
    assert_eq!(forbidden("系統 資訊").as_deref(), Some("系統"));
    assert_eq!(forbidden("微軟帳號助手").as_deref(), Some("微軟"));
    assert_eq!(forbidden("Micro_soft 支持").as_deref(), Some("Microsoft"));
    assert_eq!(forbidden("服务器公告板"), None);
    assert_eq!(forbidden("花瓣下落"), None);

    // 作者名同样过禁用词；描述不过。
    assert_eq!(
        parse(&with(
            "authors",
            json!([{"name": "Example"}, {"name": "官方 团队"}])
        )),
        Err(ManifestError::ForbiddenName {
            field: "authors[1].name".into(),
            word: "官方".into(),
        })
    );
    assert!(
        parse(&with(
            "description",
            json!("适用于 Microsoft 账户登录的实例")
        ))
        .is_ok()
    );
}

#[test]
fn version_has_no_build_metadata_and_api_is_a_positive_integer() {
    let parsed = parse(&with("version", json!("2.0.0-beta.1"))).expect("预发布版本合法");
    assert_eq!(
        parsed.version,
        semver::Version::parse("2.0.0-beta.1").unwrap()
    );
    for version in ["1.3.0+build.5", "1.3", "v1.3.0", "1.3.0.0", ""] {
        assert_eq!(
            parse(&with("version", json!(version))),
            Err(ManifestError::InvalidVersion),
            "{version}"
        );
    }

    assert_eq!(parse(&with("api", json!(7))).expect("合法").api, 7);
    for api in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(u64::from(u32::MAX) + 1),
    ] {
        assert_eq!(
            parse(&with("api", api.clone())),
            Err(ManifestError::InvalidApiLevel),
            "{api}"
        );
    }
}

#[test]
fn experimental_names_look_like_capability_names() {
    let parsed = parse(&with(
        "experimental",
        json!(["view.chart", "net.socket_v2"]),
    ))
    .expect("形如能力名");
    assert_eq!(parsed.experimental, ["view.chart", "net.socket_v2"]);
    let longest = format!("a{}", "b".repeat(63));
    assert!(parse(&with("experimental", json!([longest]))).is_ok());

    let too_long = format!("a{}", "b".repeat(64));
    for name in ["View.chart", "1view", "", "view-chart", too_long.as_str()] {
        assert_invalid_text(
            parse(&with("experimental", json!(["ok", name]))),
            "experimental[1]",
        );
    }
    assert_eq!(
        parse(&with("experimental", json!([1]))),
        Err(ManifestError::WrongType {
            field: "experimental[0]".into()
        })
    );
}

#[test]
fn main_and_icon_are_strict_package_paths_with_the_right_extension() {
    let parsed = parse(&with("icon", json!("assets/img/icons/x_1-2.png"))).expect("四段路径合法");
    assert_eq!(
        parsed.icon.as_ref().map(PackagePath::as_str),
        Some("assets/img/icons/x_1-2.png")
    );

    for (field, value) in [
        ("main", "main.mjs"),
        ("main", "main.png"),
        ("icon", "icon.js"),
        ("icon", "assets/icon"),
    ] {
        match parse(&with(field, json!(value))) {
            Err(ManifestError::InvalidPath { field: got, .. }) => assert_eq!(got, field),
            other => panic!("{field} = {value} 应判路径不合规，实际是 {other:?}"),
        }
    }
}

#[test]
fn package_path_rules() {
    let longest = format!("{}/b.js", "a".repeat(123));
    assert_eq!(longest.len(), 128);
    for ok in [
        "main.js",
        "a/b/c/d.png",
        "src_1/main-2.js",
        "console/main.js",
        "com10.js",
        "lpt0.js",
        "con-1.js",
        longest.as_str(),
    ] {
        assert!(PackagePath::parse(ok).is_ok(), "{ok} 应通过");
    }

    let too_long = format!("{}/b.js", "a".repeat(124));
    for bad in [
        "",
        "/main.js",
        "./main.js",
        "../main.js",
        "a//main.js",
        "a\\main.js",
        "Main.js",
        "main.JS",
        "main",
        "main.min.js",
        "a.b/main.js",
        "a/b/c/d/e.js",
        "main.js ",
        "main.js.",
        "mäin.js",
        "con.js",
        "nul.png",
        "aux/main.js",
        "com1.js",
        "lpt9/x.js",
        too_long.as_str(),
    ] {
        assert!(PackagePath::parse(bad).is_err(), "{bad:?} 不该通过");
    }
}

#[test]
fn local_id_rules() {
    let longest = format!("a{}", "-".repeat(31));
    for ok in ["refresh", "0", "show_archived", "a-b_c", longest.as_str()] {
        assert_eq!(
            LocalId::parse(ok).map(|id| id.as_str().to_owned()),
            Ok(ok.to_owned())
        );
    }
    let too_long = format!("a{}", "b".repeat(32));
    for bad in [
        "",
        "_refresh",
        "-x",
        "Refresh",
        "re.fresh",
        "re fresh",
        "刷新",
        too_long.as_str(),
    ] {
        assert!(LocalId::parse(bad).is_err(), "{bad:?} 不该通过");
    }
    assert_invalid_contribution(
        parse(&with_contributes(
            json!({"commands": [{"id": "Refresh", "title": "刷新"}]}),
        )),
        "commands",
        1,
    );
}

#[test]
fn authors_license_and_repository_rules() {
    let authors: Vec<Value> = (0..8)
        .map(|n| json!({"name": format!("作者{n}")}))
        .collect();
    assert_eq!(
        parse(&with("authors", json!(authors)))
            .expect("8 位作者")
            .authors
            .len(),
        8
    );
    let mut nine = authors.clone();
    nine.push(json!({"name": "作者8"}));
    assert_invalid_text(parse(&with("authors", json!(nine))), "authors");
    assert_eq!(
        parse(&with(
            "authors",
            json!([{"name": "Example", "url": "http://example.net"}])
        )),
        Err(ManifestError::InvalidUrl {
            field: "authors[0].url".into()
        })
    );
    assert_invalid_text(
        parse(&with("authors", json!([{"name": "Exa\u{202E}mple"}]))),
        "authors[0].name",
    );

    let longest = "L".repeat(64);
    for license in [
        "MIT",
        "Apache-2.0 OR MIT",
        "(MIT AND BSD-3-Clause)",
        "GPL-3.0+",
        longest.as_str(),
    ] {
        assert_eq!(
            parse(&with("license", json!(license)))
                .expect("许可形状合规")
                .license,
            license
        );
    }
    let too_long = "L".repeat(65);
    for license in ["", "MIT/Apache-2.0", "MIT, BSD", "许可", too_long.as_str()] {
        assert_eq!(
            parse(&with("license", json!(license))),
            Err(ManifestError::InvalidLicense),
            "{license}"
        );
    }

    for repository in [
        "git@github.com:example/a.git",
        "ftp://example.net/a",
        "不是网址",
    ] {
        assert_eq!(
            parse(&with("repository", json!(repository))),
            Err(ManifestError::InvalidUrl {
                field: "repository".into()
            })
        );
    }
}

#[test]
fn contribution_counts_are_capped() {
    let commands = |n: usize| -> Value {
        (0..n)
            .map(|i| json!({"id": format!("c{i}"), "title": "命令"}))
            .collect()
    };
    assert!(parse(&with_contributes(json!({"commands": commands(32)}))).is_ok());
    assert_invalid_contribution(
        parse(&with_contributes(json!({"commands": commands(33)}))),
        "commands",
        33,
    );

    let panels = |n: usize| -> Value {
        (0..n)
            .map(|i| json!({"id": format!("p{i}"), "title": "面板", "estimated_rows": 1}))
            .collect()
    };
    assert!(parse(&with_contributes(json!({"instance_panels": panels(4)}))).is_ok());
    assert_invalid_contribution(
        parse(&with_contributes(json!({"instance_panels": panels(5)}))),
        "instance_panels",
        5,
    );

    let settings = |n: usize| -> Value {
        (0..n)
            .map(|i| json!({"key": format!("s{i}"), "type": "toggle", "title": "开关", "default": true}))
            .collect()
    };
    assert!(parse(&with_contributes(json!({"settings": settings(32)}))).is_ok());
    assert_invalid_contribution(
        parse(&with_contributes(json!({"settings": settings(33)}))),
        "settings",
        33,
    );
}

#[test]
fn command_title_and_keywords_limits() {
    let command = |title: &str, keywords: Value| {
        parse(&with_contributes(json!({"commands": [
            {"id": "ok", "title": "命令"},
            {"id": "refresh", "title": title, "keywords": keywords},
        ]})))
    };
    let eight: Vec<String> = (0..8).map(|n| format!("词{n}")).collect();
    let parsed = command(&"令".repeat(40), json!(eight)).expect("边界值合法");
    assert_eq!(parsed.contributes.commands[1].keywords, eight);
    assert!(command("刷新", json!(["词".repeat(16)])).is_ok());

    assert_invalid_contribution(command(&"令".repeat(41), json!([])), "commands", 2);
    assert_invalid_contribution(command("", json!([])), "commands", 2);
    let mut nine = eight.clone();
    nine.push("词8".into());
    assert_invalid_contribution(command("刷新", json!(nine)), "commands", 2);
    assert_invalid_contribution(command("刷新", json!(["词".repeat(17)])), "commands", 2);
    assert_invalid_contribution(command("刷新", json!([""])), "commands", 2);
    assert_invalid_contribution(command("刷新", json!("公告")), "commands", 2);
}

#[test]
fn panel_rows_and_title_limits() {
    let panel = |title: &str, rows: Value| {
        parse(&with_contributes(
            json!({"instance_panels": [{"id": "board", "title": title, "estimated_rows": rows}]}),
        ))
    };
    assert_eq!(
        panel(&"板".repeat(16), json!(12))
            .expect("边界值合法")
            .contributes
            .instance_panels[0]
            .estimated_rows,
        12
    );
    assert!(panel("公告", json!(1)).is_ok());
    for rows in [json!(0), json!(13), json!(2.5), json!("4"), Value::Null] {
        assert_invalid_contribution(panel("公告", rows), "instance_panels", 1);
    }
    assert_invalid_contribution(panel(&"板".repeat(17), json!(4)), "instance_panels", 1);
    assert_invalid_contribution(
        parse(&with_contributes(
            json!({"instance_panels": [{"id": "board", "title": "公告"}]}),
        )),
        "instance_panels",
        1,
    );
}

#[test]
fn duplicate_local_ids_are_rejected_per_kind() {
    assert_eq!(
        parse(&with_contributes(json!({"instance_panels": [
            {"id": "board", "title": "公告", "estimated_rows": 2},
            {"id": "board", "title": "公告二", "estimated_rows": 2},
        ]}))),
        Err(ManifestError::DuplicateId {
            kind: "instance_panels",
            id: "board".into()
        })
    );
    assert_eq!(
        parse(&with_contributes(json!({"settings": [
            {"key": "mode", "type": "toggle", "title": "模式", "default": true},
            {"key": "mode", "type": "number", "title": "模式", "min": 0, "max": 1, "step": 1, "default": 0},
        ]}))),
        Err(ManifestError::DuplicateId {
            kind: "settings",
            id: "mode".into()
        })
    );
    // 不同种类之间可以同名。
    assert!(
        parse(&with_contributes(json!({
            "commands": [{"id": "board", "title": "公告"}],
            "instance_panels": [{"id": "board", "title": "公告", "estimated_rows": 2}],
            "settings": [{"key": "board", "type": "toggle", "title": "公告", "default": true}],
        })))
        .is_ok()
    );
}

#[test]
fn choice_and_number_settings_parse_and_check_their_ranges() {
    let parsed = parse(&with_contributes(json!({"settings": [
        {"key": "sort", "type": "choice", "title": "排序", "default": "new",
         "options": [{"value": "new", "title": "最新"}, {"value": "old", "title": "最早"}]},
        {"key": "rows", "type": "number", "title": "显示条数", "min": 1, "max": 20, "step": 1, "default": 5},
        {"key": "scale", "type": "number", "title": "缩放", "min": 0.5, "max": 2, "step": 0.25, "default": 2},
    ]})))
    .expect("合法的设置项");
    assert_eq!(
        parsed.contributes.settings,
        vec![
            SettingContrib::Choice {
                key: local("sort"),
                title: "排序".into(),
                options: vec![
                    ChoiceOption {
                        value: "new".into(),
                        title: "最新".into()
                    },
                    ChoiceOption {
                        value: "old".into(),
                        title: "最早".into()
                    },
                ],
                default: "new".into(),
            },
            SettingContrib::Number {
                key: local("rows"),
                title: "显示条数".into(),
                min: 1.0,
                max: 20.0,
                step: 1.0,
                default: 5.0,
            },
            SettingContrib::Number {
                key: local("scale"),
                title: "缩放".into(),
                min: 0.5,
                max: 2.0,
                step: 0.25,
                default: 2.0,
            },
        ]
    );

    let choice = |options: Value, default: Value| {
        parse(&with_contributes(json!({"settings": [
            {"key": "sort", "type": "choice", "title": "排序", "options": options, "default": default},
        ]})))
    };
    let option = |value: &str| json!({"value": value, "title": value});
    let sixteen: Vec<Value> = (0..16).map(|n| option(&format!("v{n}"))).collect();
    assert!(choice(json!(sixteen), json!("v15")).is_ok());
    let mut seventeen = sixteen.clone();
    seventeen.push(option("v16"));
    assert_invalid_contribution(choice(json!(seventeen), json!("v0")), "settings", 1);
    assert_invalid_contribution(choice(json!([option("a")]), json!("a")), "settings", 1);
    assert_invalid_contribution(
        choice(json!([option("a"), option("a")]), json!("a")),
        "settings",
        1,
    );
    assert_invalid_contribution(
        choice(json!([option("a"), option("b")]), json!("c")),
        "settings",
        1,
    );
    assert_invalid_contribution(
        choice(json!([option("a"), option("b")]), json!(0)),
        "settings",
        1,
    );
    assert_invalid_contribution(
        choice(
            json!([option("a"), {"value": "b", "title": ""}]),
            json!("a"),
        ),
        "settings",
        1,
    );

    let number = |min: Value, max: Value, step: Value, default: Value| {
        parse(&with_contributes(json!({"settings": [
            {"key": "rows", "type": "number", "title": "条数", "min": min, "max": max, "step": step, "default": default},
        ]})))
    };
    assert!(number(json!(-5), json!(5), json!(1), json!(-5)).is_ok());
    assert_invalid_contribution(
        number(json!(5), json!(5), json!(1), json!(5)),
        "settings",
        1,
    );
    assert_invalid_contribution(
        number(json!(6), json!(5), json!(1), json!(5)),
        "settings",
        1,
    );
    assert_invalid_contribution(
        number(json!(0), json!(5), json!(0), json!(1)),
        "settings",
        1,
    );
    assert_invalid_contribution(
        number(json!(0), json!(5), json!(-1), json!(1)),
        "settings",
        1,
    );
    assert_invalid_contribution(
        number(json!(0), json!(5), json!(1), json!(6)),
        "settings",
        1,
    );
    assert_invalid_contribution(
        number(json!(0), json!("5"), json!(1), json!(1)),
        "settings",
        1,
    );

    assert_invalid_contribution(
        parse(&with_contributes(json!({"settings": [
            {"key": "on", "type": "toggle", "title": "开关", "default": "true"},
        ]}))),
        "settings",
        1,
    );
    assert_invalid_contribution(
        parse(&with_contributes(
            json!({"settings": [{"key": "on", "title": "开关", "default": true}]}),
        )),
        "settings",
        1,
    );
}

#[test]
fn code_runs_only_with_a_main_script() {
    let no_main = |contributes: Value| {
        let mut manifest = without("main");
        manifest["contributes"] = contributes;
        manifest["permissions"] =
            json!([{"kind": "open_url", "hosts": ["example.net"], "reason": "打开官网"}]);
        parse(&manifest)
    };
    assert_eq!(
        no_main(json!({"commands": [
            {"id": "site", "title": "官网", "open_url": "https://example.net/"},
            {"id": "refresh", "title": "刷新"},
        ]})),
        Err(ManifestError::MissingMain { kind: "commands" })
    );
    assert_eq!(
        no_main(
            json!({"instance_panels": [{"id": "board", "title": "公告", "estimated_rows": 2}]})
        ),
        Err(ManifestError::MissingMain {
            kind: "instance_panels"
        })
    );
    // 网址命令与设置项都不跑代码。
    assert!(
        no_main(json!({
            "commands": [{"id": "site", "title": "官网", "open_url": "https://example.net/"}],
            "settings": [{"key": "on", "type": "toggle", "title": "开关", "default": true}],
        }))
        .is_ok()
    );
    assert!(parse(&without("main")).is_ok());
}

#[test]
fn url_commands_must_stay_within_the_declared_open_url_hosts() {
    let command = |open_url: &str, hosts: Value| {
        let mut manifest = with_permissions(json!([
            {"kind": "open_url", "hosts": hosts, "reason": "打开官网"},
        ]));
        manifest["contributes"] =
            json!({"commands": [{"id": "site", "title": "官网", "open_url": open_url}]});
        parse(&manifest)
    };
    assert!(command("https://example.net/", json!(["example.net"])).is_ok());
    assert!(command("https://www.example.net/news", json!(["*.example.net"])).is_ok());
    assert_eq!(
        command("https://example.net/", json!(["*.example.net"])),
        Err(ManifestError::UndeclaredOpenUrlHost {
            command: "site".into()
        })
    );
    assert_eq!(
        command("https://example.org/", json!(["example.net"])),
        Err(ManifestError::UndeclaredOpenUrlHost {
            command: "site".into()
        })
    );
    for bad in [
        "http://example.net/",
        "https://user:pw@example.net/",
        "https://93.184.216.34/",
        "javascript:alert(1)",
    ] {
        assert_eq!(
            command(bad, json!(["example.net"])),
            Err(ManifestError::InvalidUrl {
                field: "contributes.commands[0].open_url".into()
            }),
            "{bad}"
        );
    }
    // 没声明 open_url 权限时，网址命令一个主机也不许。
    assert_eq!(
        parse(&with_contributes(json!({"commands": [
            {"id": "site", "title": "官网", "open_url": "https://example.net/"},
        ]}))),
        Err(ManifestError::UndeclaredOpenUrlHost {
            command: "site".into()
        })
    );
}

#[test]
fn permission_declarations_follow_their_rules() {
    let parsed = parse(&with_permissions(json!([
        {"kind": "network", "hosts": ["api.example.net", "*.cdn.example.net"], "reason": "读取公告"},
    ])))
    .expect("合法声明");
    assert_eq!(
        parsed.permissions,
        vec![PermissionDecl {
            kind: PermissionKind::Network,
            hosts: vec![
                HostPattern::Exact("api.example.net".into()),
                HostPattern::Suffix("cdn.example.net".into()),
            ],
            reason: "读取公告".into(),
        }]
    );

    let hosts =
        |n: usize| -> Value { (0..n).map(|i| json!(format!("h{i}.example.net"))).collect() };
    assert!(
        parse(&with_permissions(
            json!([{"kind": "network", "hosts": hosts(16), "reason": "x"}])
        ))
        .is_ok()
    );
    assert_invalid_permission(
        parse(&with_permissions(
            json!([{"kind": "network", "hosts": hosts(17), "reason": "x"}]),
        )),
        "network",
    );
    assert_invalid_permission(
        parse(&with_permissions(
            json!([{"kind": "network", "hosts": [], "reason": "x"}]),
        )),
        "network",
    );
    assert_invalid_permission(
        parse(&with_permissions(
            json!([{"kind": "open_url", "reason": "x"}]),
        )),
        "open_url",
    );
    assert_invalid_permission(
        parse(&with_permissions(
            json!([{"kind": "open_url", "hosts": "example.net", "reason": "x"}]),
        )),
        "open_url",
    );
    assert_invalid_permission(
        parse(&with_permissions(
            json!([{"kind": "notify", "hosts": ["example.net"], "reason": "x"}]),
        )),
        "notify",
    );
    assert_invalid_permission(
        parse(&with_permissions(
            json!([{"kind": "network", "hosts": ["127.0.0.1"], "reason": "x"}]),
        )),
        "network",
    );

    assert!(
        parse(&with_permissions(
            json!([{"kind": "notify", "reason": "理".repeat(100)}])
        ))
        .is_ok()
    );
    for reason in [
        json!("理".repeat(101)),
        json!(""),
        json!("理由\n第二行"),
        json!(1),
    ] {
        assert_invalid_permission(
            parse(&with_permissions(
                json!([{"kind": "notify", "reason": reason}]),
            )),
            "notify",
        );
    }
    assert_invalid_permission(
        parse(&with_permissions(json!([{"kind": "instances.read"}]))),
        "instances.read",
    );

    // 永远不给的名字先于「不认识」与「多余的键」判。
    for (index, kind) in petalfall_plugin::NEVER_GRANTED.iter().enumerate() {
        assert_eq!(
            parse(&with_permissions(json!([
                {"kind": "notify", "reason": "x"},
                {"kind": kind, "scope": index, "reason": "x"},
            ]))),
            Err(ManifestError::NeverGranted {
                kind: (*kind).to_owned()
            })
        );
    }
    assert_eq!(
        parse(&with_permissions(
            json!([{"kind": "Network", "hosts": ["a.example"], "reason": "x"}])
        )),
        Err(ManifestError::UnknownPermission {
            kind: "Network".into()
        })
    );
    assert_eq!(
        parse(&with_permissions(
            json!([{"kind": "notify", "reason": "x", "level": "loud"}])
        )),
        Err(ManifestError::UnknownPermissionKey {
            kind: "notify".into(),
            key: "level".into()
        })
    );
    assert_eq!(
        parse(&with_permissions(json!([
            {"kind": "network", "hosts": ["a.example.net"], "reason": "x"},
            {"kind": "network", "hosts": ["b.example.net"], "reason": "y"},
        ]))),
        Err(ManifestError::DuplicatePermission {
            kind: "network".into()
        })
    );
}

#[test]
fn compatibility_checks_the_level_and_experimental_names() {
    let mut manifest = parse(&base()).expect("合法");
    assert_eq!(check_compatible(&manifest, ApiSurface::Stable), Ok(()));
    assert_eq!(
        check_compatible(&manifest, ApiSurface::WithExperimental),
        Ok(())
    );

    manifest.api = API_LEVEL + 1;
    let too_new = Err(Incompatibility::ApiTooNew {
        required: API_LEVEL + 1,
        provided: API_LEVEL,
    });
    assert_eq!(check_compatible(&manifest, ApiSurface::Stable), too_new);
    // 级别先判：即使实验名字也不可用，报的是级别。
    manifest.experimental = vec!["view.chart".into()];
    assert_eq!(
        check_compatible(&manifest, ApiSurface::WithExperimental),
        too_new
    );

    manifest.api = API_LEVEL;
    manifest.experimental = vec!["net.fetch".into(), "view.chart".into()];
    let all = Err(Incompatibility::ExperimentalUnavailable {
        names: vec!["net.fetch".into(), "view.chart".into()],
    });
    assert_eq!(check_compatible(&manifest, ApiSurface::Stable), all);
    // 实验接口面下，稳定能力与表里没有的名字同样不算实验接口。
    assert_eq!(
        check_compatible(&manifest, ApiSurface::WithExperimental),
        all
    );
}
