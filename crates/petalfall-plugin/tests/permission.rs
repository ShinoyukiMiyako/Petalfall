//! 主机模式、网址判定、授权与每次宿主调用的权限判定，以及永远不给的名单。

use std::collections::BTreeSet;
use std::time::Duration;

use petalfall_plugin::host::{
    CallerInfo, FetchRequest, HostCall, HostError, HttpMethod, NotifyLevel, StorageScope,
};
use petalfall_plugin::permission::{UrlDenied, check_url};
use petalfall_plugin::{
    CAPABILITIES, Grants, HostPattern, NEVER_GRANTED, PermissionDecl, PermissionKind, PluginId,
};
use serde_json::json;

fn url(raw: &str) -> url::Url {
    url::Url::parse(raw).expect("测试网址合法")
}

fn pattern(raw: &str) -> HostPattern {
    HostPattern::parse(raw).unwrap_or_else(|reason| panic!("{raw} 应是合法模式：{reason}"))
}

#[test]
fn never_granted_is_disjoint_from_capabilities_and_permission_names() {
    let never: BTreeSet<&str> = NEVER_GRANTED.iter().copied().collect();
    assert_eq!(never.len(), NEVER_GRANTED.len(), "永远不给的名单有重复");
    let capabilities: BTreeSet<&str> = CAPABILITIES.iter().map(|cap| cap.name).collect();
    let permissions: BTreeSet<&str> = PermissionKind::ALL
        .iter()
        .map(|kind| kind.as_str())
        .collect();
    assert_eq!(
        never.intersection(&capabilities).count(),
        0,
        "能力名落进了永远不给的名单"
    );
    assert_eq!(
        never.intersection(&permissions).count(),
        0,
        "权限名落进了永远不给的名单"
    );
}

#[test]
fn host_patterns_parse_into_exact_and_suffix() {
    assert_eq!(
        pattern("example.net"),
        HostPattern::Exact("example.net".into())
    );
    assert_eq!(
        pattern("api.example.net"),
        HostPattern::Exact("api.example.net".into())
    );
    assert_eq!(
        pattern("xn--fiqs8s.example"),
        HostPattern::Exact("xn--fiqs8s.example".into())
    );
    assert_eq!(
        pattern("a-1.b2.example"),
        HostPattern::Exact("a-1.b2.example".into())
    );
    assert_eq!(
        pattern("*.example.net"),
        HostPattern::Suffix("example.net".into())
    );
    assert_eq!(
        pattern("*.cdn.example.net"),
        HostPattern::Suffix("cdn.example.net".into())
    );
    assert!(pattern("*.example.net").is_wildcard());
    assert!(!pattern("example.net").is_wildcard());

    let label = "a".repeat(63);
    assert!(HostPattern::parse(&format!("{label}.example")).is_ok());
    let longest = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    );
    assert_eq!(longest.len(), 253);
    assert!(HostPattern::parse(&longest).is_ok());
}

#[test]
fn host_patterns_reject_everything_but_lowercase_dns_names() {
    let long_label = format!("{}.example", "a".repeat(64));
    let too_long = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(62)
    );
    for bad in [
        "",
        "*",
        "*.",
        "*.net",
        "*.*.example.net",
        "**.example.net",
        "api.*.example.net",
        "api*.example.net",
        "Example.net",
        "例子.中国",
        "example.net:443",
        "example.net.",
        ".example.net",
        "a..example.net",
        "-a.example.net",
        "a-.example.net",
        "a_b.example.net",
        "https://example.net",
        "example.net/path",
        "1.2.3.4",
        "*.2.3.4",
        "example.123",
        "a.0x7f",
        "[::1]",
        "::1",
        "localhost",
        "*.localhost",
        "app.localhost",
        long_label.as_str(),
        too_long.as_str(),
    ] {
        assert!(HostPattern::parse(bad).is_err(), "{bad:?} 不该通过");
    }
    // 单段的精确主机名不在禁止之列，只有 localhost 是。
    assert_eq!(pattern("intranet"), HostPattern::Exact("intranet".into()));
}

#[test]
fn exact_matches_only_itself_and_suffix_only_strict_subdomains() {
    let exact = pattern("example.net");
    assert!(exact.matches("example.net"));
    assert!(exact.matches("EXAMPLE.net"));
    assert!(!exact.matches("www.example.net"));
    assert!(!exact.matches("example.net.evil.org"));
    assert!(!exact.matches("badexample.net"));

    let suffix = pattern("*.example.net");
    assert!(suffix.matches("www.example.net"));
    assert!(suffix.matches("a.b.c.example.net"));
    assert!(suffix.matches("API.Example.NET"));
    assert!(!suffix.matches("example.net"));
    assert!(!suffix.matches(".example.net"));
    assert!(!suffix.matches("badexample.net"));
    assert!(!suffix.matches("example.net.evil.org"));
    assert!(!suffix.matches("www.example.net.evil.org"));
}

#[test]
fn check_url_requires_https_without_credentials_or_ip_and_an_allowed_host() {
    let allowed = [pattern("example.net"), pattern("*.cdn.example.net")];
    for ok in [
        "https://example.net/",
        "https://example.net:8443/a?b=c#d",
        "https://img.cdn.example.net/x.png",
        "https://EXAMPLE.net/",
    ] {
        assert_eq!(check_url(&url(ok), &allowed), Ok(()), "{ok}");
    }
    assert_eq!(
        check_url(&url("http://example.net/"), &allowed),
        Err(UrlDenied::NotHttps)
    );
    assert_eq!(
        check_url(&url("wss://example.net/"), &allowed),
        Err(UrlDenied::NotHttps)
    );
    assert_eq!(
        check_url(&url("file:///C:/x"), &allowed),
        Err(UrlDenied::NotHttps)
    );
    assert_eq!(
        check_url(&url("https://user@example.net/"), &allowed),
        Err(UrlDenied::HasCredentials)
    );
    assert_eq!(
        check_url(&url("https://:pw@example.net/"), &allowed),
        Err(UrlDenied::HasCredentials)
    );
    assert_eq!(
        check_url(&url("https://127.0.0.1/"), &allowed),
        Err(UrlDenied::IpLiteral)
    );
    // 网址解析器把十六进制与整数形式的主机也解析成 IPv4。
    assert_eq!(
        check_url(&url("https://0x7f000001/"), &allowed),
        Err(UrlDenied::IpLiteral)
    );
    assert_eq!(
        check_url(&url("https://[::1]/"), &allowed),
        Err(UrlDenied::IpLiteral)
    );
    assert_eq!(
        check_url(&url("https://cdn.example.net/"), &allowed),
        Err(UrlDenied::HostNotAllowed {
            host: "cdn.example.net".into()
        })
    );
    assert_eq!(
        check_url(&url("https://example.net.evil.org/"), &allowed),
        Err(UrlDenied::HostNotAllowed {
            host: "example.net.evil.org".into()
        })
    );
    assert_eq!(
        check_url(&url("https://example.net/"), &[]),
        Err(UrlDenied::HostNotAllowed {
            host: "example.net".into()
        })
    );
}

fn decls() -> Vec<PermissionDecl> {
    vec![
        PermissionDecl {
            kind: PermissionKind::Network,
            hosts: vec![pattern("api.example.net")],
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
            hosts: vec![pattern("example.net"), pattern("*.example.net")],
            reason: "打开公告原文与官网".into(),
        },
    ]
}

#[test]
fn all_declared_grants_exactly_what_the_manifest_declares() {
    assert_eq!(
        Grants::all_declared(&decls()),
        Grants {
            network: vec![pattern("api.example.net")],
            open_url: vec![pattern("example.net"), pattern("*.example.net")],
            instances_read: true,
            notify: true,
        }
    );
    assert_eq!(Grants::all_declared(&[]), Grants::default());
    assert_eq!(
        Grants::all_declared(&decls()[2..3]),
        Grants {
            notify: true,
            ..Grants::default()
        }
    );
}

#[test]
fn revoke_takes_back_only_the_named_permission() {
    let full = Grants::all_declared(&decls());
    for kind in PermissionKind::ALL {
        let mut grants = full.clone();
        grants.revoke(kind);
        let expected = Grants {
            network: if kind == PermissionKind::Network {
                vec![]
            } else {
                full.network.clone()
            },
            open_url: if kind == PermissionKind::OpenUrl {
                vec![]
            } else {
                full.open_url.clone()
            },
            instances_read: kind != PermissionKind::InstancesRead,
            notify: kind != PermissionKind::Notify,
        };
        assert_eq!(grants, expected, "收回 {}", kind.as_str());
    }
    let mut empty = Grants::default();
    empty.revoke(PermissionKind::Network);
    assert_eq!(empty, Grants::default());
}

fn caller(instance: Option<&str>) -> CallerInfo {
    CallerInfo {
        plugin: PluginId::parse("net.example.notice-board").expect("id 合规"),
        instance_id: instance.map(str::to_owned),
    }
}

fn fetch(raw: &str) -> HostCall {
    HostCall::Fetch(FetchRequest {
        url: url(raw),
        method: HttpMethod::Get,
        headers: vec![],
        body: None,
        timeout: Duration::from_secs(15),
    })
}

fn open(raw: &str) -> HostCall {
    HostCall::OpenUrl { url: url(raw) }
}

fn storage_calls(scope: StorageScope) -> [HostCall; 4] {
    [
        HostCall::StorageGet {
            scope: scope.clone(),
            key: "k".into(),
        },
        HostCall::StorageSet {
            scope: scope.clone(),
            key: "k".into(),
            value: json!(1),
        },
        HostCall::StorageDelete {
            scope: scope.clone(),
            key: "k".into(),
        },
        HostCall::StorageKeys { scope },
    ]
}

const DENIED: Result<(), HostError> = Err(HostError::PermissionDenied);

#[test]
fn check_notify_needs_notify() {
    let call = HostCall::Notify {
        level: NotifyLevel::Info,
        text: "公告已更新".into(),
    };
    let full = Grants::all_declared(&decls());
    assert_eq!(full.check(&caller(None), &call), Ok(()));
    let mut revoked = full.clone();
    revoked.revoke(PermissionKind::Notify);
    assert_eq!(revoked.check(&caller(None), &call), DENIED);
}

#[test]
fn check_open_url_needs_a_granted_host() {
    let full = Grants::all_declared(&decls());
    assert_eq!(
        full.check(&caller(None), &open("https://example.net/notice/1")),
        Ok(())
    );
    assert_eq!(
        full.check(&caller(None), &open("https://www.example.net/")),
        Ok(())
    );
    assert_eq!(
        full.check(&caller(None), &open("https://example.org/")),
        DENIED
    );
    assert_eq!(
        full.check(&caller(None), &open("http://example.net/")),
        DENIED
    );
    assert_eq!(
        full.check(&caller(None), &open("https://u:p@example.net/")),
        DENIED
    );
    // 联网授权不顶替打开网址的授权。
    let network_only = Grants {
        network: vec![pattern("api.example.net")],
        ..Grants::default()
    };
    assert_eq!(
        network_only.check(&caller(None), &open("https://api.example.net/")),
        DENIED
    );

    let mut revoked = full.clone();
    revoked.revoke(PermissionKind::OpenUrl);
    assert_eq!(
        revoked.check(&caller(None), &open("https://example.net/")),
        DENIED
    );
}

#[test]
fn check_fetch_needs_a_granted_network_host() {
    let full = Grants::all_declared(&decls());
    assert_eq!(
        full.check(
            &caller(Some("survival")),
            &fetch("https://api.example.net/notice")
        ),
        Ok(())
    );
    assert_eq!(
        full.check(&caller(None), &fetch("https://example.net/")),
        DENIED
    );
    assert_eq!(
        full.check(&caller(None), &fetch("http://api.example.net/notice")),
        DENIED
    );
    assert_eq!(
        full.check(&caller(None), &fetch("https://192.168.1.1/")),
        DENIED
    );
    let open_only = Grants {
        open_url: vec![pattern("api.example.net")],
        ..Grants::default()
    };
    assert_eq!(
        open_only.check(&caller(None), &fetch("https://api.example.net/notice")),
        DENIED
    );

    let mut revoked = full.clone();
    revoked.revoke(PermissionKind::Network);
    assert_eq!(
        revoked.check(&caller(None), &fetch("https://api.example.net/notice")),
        DENIED
    );
}

#[test]
fn check_instance_queries_need_instances_read() {
    let full = Grants::all_declared(&decls());
    let mut revoked = full.clone();
    revoked.revoke(PermissionKind::InstancesRead);
    for call in [
        HostCall::InstancesList,
        HostCall::InstanceGet {
            id: "survival".into(),
        },
    ] {
        assert_eq!(full.check(&caller(None), &call), Ok(()));
        // 面板所在的实例也不例外：读实例信息只看授权。
        assert_eq!(revoked.check(&caller(Some("survival")), &call), DENIED);
    }
}

#[test]
fn check_global_storage_and_settings_need_nothing() {
    let none = Grants::default();
    for call in storage_calls(StorageScope::Global) {
        assert_eq!(none.check(&caller(None), &call), Ok(()));
    }
    assert_eq!(
        none.check(
            &caller(None),
            &HostCall::SettingsGet {
                key: "show_archived".into()
            }
        ),
        Ok(())
    );
    assert_eq!(
        none.check(&caller(Some("survival")), &HostCall::SettingsAll),
        Ok(())
    );
}

#[test]
fn check_instance_storage_needs_the_callers_instance_or_instances_read() {
    let none = Grants::default();
    let reader = Grants {
        instances_read: true,
        ..Grants::default()
    };
    for call in storage_calls(StorageScope::Instance("survival".into())) {
        assert_eq!(
            none.check(&caller(Some("survival")), &call),
            Ok(()),
            "{call:?}"
        );
        assert_eq!(
            none.check(&caller(Some("creative")), &call),
            DENIED,
            "{call:?}"
        );
        assert_eq!(none.check(&caller(None), &call), DENIED, "{call:?}");
        assert_eq!(
            reader.check(&caller(Some("creative")), &call),
            Ok(()),
            "{call:?}"
        );
        assert_eq!(reader.check(&caller(None), &call), Ok(()), "{call:?}");
    }
}
