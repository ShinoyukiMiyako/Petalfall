//! 下载主机与局域网地址守卫。
//!
//! 供自托管签名清单的请求与逐跳跳转校验使用：
//! - [`HostPolicy`] 约束协议（默认仅 https，开启 `allow_http` 时允许 http）、禁止 URL 用户凭据、
//!   限制主机在允许表内，并在不放行局域网时拒绝局域网 IP 字面量。
//! - [`is_lan_ip`] 判定回环、私网、链路本地、CGNAT（`100.64.0.0/10`）、`0.0.0.0/8`、组播、广播及对应
//!   IPv6 / 映射 IPv6 地址；**故意排除 `198.18.0.0/15`**，避免假 IP 模式代理把所有域名解析到该段时误杀订阅。

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

/// 一份订阅允许访问的主机集合、局域网与明文 HTTP 放行开关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPolicy {
    allowed: BTreeSet<String>,
    allow_lan: bool,
    allow_http: bool,
}

impl HostPolicy {
    /// 构造主机策略；允许列表中的主机名会统一归一化为小写（IPv6 字面量去掉方括号并规范化）。
    pub fn new(hosts: impl IntoIterator<Item = String>, allow_lan: bool, allow_http: bool) -> Self {
        let allowed = hosts
            .into_iter()
            .filter_map(|host| normalize_host(&host))
            .collect();
        Self {
            allowed,
            allow_lan,
            allow_http,
        }
    }

    /// 是否允许连接解析出局域网地址的主机。
    pub fn allow_lan(&self) -> bool {
        self.allow_lan
    }

    /// 是否允许明文 HTTP 协议。
    pub fn allow_http(&self) -> bool {
        self.allow_http
    }

    /// 校验目标 URL 的协议、用户凭据、主机白名单与 IP 字面量局域网限制。
    ///
    /// 不做 DNS 解析：域名解析后的地址由下载引擎的解析器按 [`Self::allow_lan`] 把关。
    pub fn admits(&self, url: &Url) -> Result<(), HostRefusal> {
        let scheme_ok = match url.scheme() {
            "https" => true,
            "http" => self.allow_http,
            _ => false,
        };
        if !scheme_ok {
            return Err(HostRefusal::Scheme {
                url: url.as_str().to_owned(),
            });
        }

        if !url.username().is_empty() || url.password().is_some() {
            return Err(HostRefusal::Credentials {
                url: url.as_str().to_owned(),
            });
        }

        let (host, ip) = match url.host() {
            Some(Host::Domain(domain)) => (domain.to_ascii_lowercase(), None),
            Some(Host::Ipv4(v4)) => (v4.to_string(), Some(IpAddr::V4(v4))),
            Some(Host::Ipv6(v6)) => (v6.to_string(), Some(IpAddr::V6(v6))),
            None => {
                return Err(HostRefusal::NotAllowed {
                    host: String::new(),
                });
            }
        };

        if !self.allowed.contains(&host) {
            return Err(HostRefusal::NotAllowed { host });
        }

        if let Some(ip) = ip
            && !self.allow_lan
            && is_lan_ip(ip)
        {
            return Err(HostRefusal::LanAddress { host });
        }

        Ok(())
    }

    /// 按字典序迭代允许列表中的所有归一化主机。
    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.allowed.iter().map(String::as_str)
    }
}

/// 判定地址是否属于局域网或非公网可达地址：
/// 回环、`10/8`、`172.16/12`、`192.168/16`、`169.254/16`、`100.64/10`、`0.0.0.0/8`、组播、广播、
/// `::1`、`::`、`fc00::/7`、`fe80::/10`、映射到前述 IPv4 的 IPv6。
///
/// 故意不含 `198.18.0.0/15`：假 IP 模式的代理把所有域名解析到这一段，算成局域网会让开着这类代理的玩家所有订阅都失败。
pub fn is_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_lan_v4(v4),
        IpAddr::V6(v6) => is_lan_v6(v6),
    }
}

fn is_lan_v4(v4: Ipv4Addr) -> bool {
    let [a, b, _, _] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        // 0.0.0.0/8（含 0.0.0.0）
        || a == 0
        // 100.64.0.0/10（RFC 6598 运营商级 NAT 共享地址段）
        || (a == 100 && (b & 0b1100_0000) == 64)
}

fn is_lan_v6(v6: Ipv6Addr) -> bool {
    if let Some(v4) = v6.to_ipv4() {
        return is_lan_v4(v4);
    }
    let first = v6.segments()[0];
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        // fc00::/7（唯一本地地址 ULA）
        || (first & 0xfe00) == 0xfc00
        // fe80::/10（链路本地地址）
        || (first & 0xffc0) == 0xfe80
}

fn normalize_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let unwrapped = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(ip) = unwrapped.parse::<IpAddr>() {
        Some(ip.to_string())
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

/// 主机访问被 [`HostPolicy::admits`] 拒绝的具体原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostRefusal {
    #[error("{url} 的协议不被允许")]
    Scheme { url: String },
    #[error("{url} 带有用户凭据")]
    Credentials { url: String },
    #[error("主机 {host} 不在这份订阅允许的范围内")]
    NotAllowed { host: String },
    #[error("{host} 是局域网地址")]
    LanAddress { host: String },
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn ip(text: &str) -> IpAddr {
        IpAddr::from_str(text).unwrap()
    }

    #[test]
    fn is_lan_ip_covers_every_private_and_special_range_but_excludes_fake_ip_bench_range() {
        let lan_cases = [
            // 回环
            "127.0.0.1",
            "127.255.255.254",
            // 10/8
            "10.0.0.1",
            "10.255.255.255",
            // 172.16/12
            "172.16.0.1",
            "172.31.255.254",
            // 192.168/16
            "192.168.0.1",
            "192.168.255.254",
            // 169.254/16
            "169.254.0.1",
            "169.254.169.254",
            // 100.64/10
            "100.64.0.1",
            "100.127.255.254",
            // 0.0.0.0/8
            "0.0.0.0",
            "0.1.2.3",
            // 组播与广播
            "224.0.0.1",
            "239.255.255.255",
            "255.255.255.255",
            // IPv6 回环、未指定、组播、fc00::/7、fe80::/10
            "::1",
            "::",
            "ff02::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            // 映射到局域网 IPv4 的 IPv6
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:172.16.0.1",
            "::ffff:192.168.1.1",
            "::ffff:169.254.169.254",
            "::ffff:100.64.0.1",
            "::ffff:0.0.0.0",
        ];
        for addr in lan_cases {
            assert!(is_lan_ip(ip(addr)), "{addr} 应判为局域网地址");
        }

        let public_cases = [
            // 故意排除 198.18.0.0/15（假 IP 模式代理段）
            "198.18.0.1",
            "198.19.255.254",
            "::ffff:198.18.0.1",
            // 100.64/10 边界外
            "100.63.255.255",
            "100.128.0.0",
            // 172.16/12 边界外
            "172.15.255.255",
            "172.32.0.1",
            // 公网 IPv4 / IPv6 / 映射到公网的 IPv6
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ];
        for addr in public_cases {
            assert!(!is_lan_ip(ip(addr)), "{addr} 不应判为局域网地址");
        }
    }

    #[test]
    fn admits_enforces_scheme_credentials_allowlist_and_lan_ip() {
        let policy = HostPolicy::new(
            [
                "Pack.Example.Org".into(),
                "192.168.1.10".into(),
                "[::1]".into(),
                "198.18.0.1".into(),
            ],
            false,
            false,
        );
        assert!(!policy.allow_lan());
        assert!(!policy.allow_http());
        assert_eq!(
            policy.hosts().collect::<Vec<_>>(),
            vec!["192.168.1.10", "198.18.0.1", "::1", "pack.example.org"]
        );

        // 合法 https 域名与 198.18.0.1 均放行。
        assert!(
            policy
                .admits(&Url::parse("https://PACK.EXAMPLE.ORG/manifest.json").unwrap())
                .is_ok()
        );
        assert!(
            policy
                .admits(&Url::parse("https://198.18.0.1/manifest.json").unwrap())
                .is_ok()
        );

        // 协议被拒：http（当 allow_http = false）与 ftp。
        assert_eq!(
            policy.admits(&Url::parse("http://pack.example.org/manifest.json").unwrap()),
            Err(HostRefusal::Scheme {
                url: "http://pack.example.org/manifest.json".into()
            })
        );
        assert_eq!(
            policy.admits(&Url::parse("ftp://pack.example.org/manifest.json").unwrap()),
            Err(HostRefusal::Scheme {
                url: "ftp://pack.example.org/manifest.json".into()
            })
        );

        // 带用户凭据被拒。
        assert_eq!(
            policy.admits(&Url::parse("https://user:pass@pack.example.org/m.json").unwrap()),
            Err(HostRefusal::Credentials {
                url: "https://user:pass@pack.example.org/m.json".into()
            })
        );
        assert_eq!(
            policy.admits(&Url::parse("https://:pass@pack.example.org/m.json").unwrap()),
            Err(HostRefusal::Credentials {
                url: "https://:pass@pack.example.org/m.json".into()
            })
        );

        // 表外主机被拒。
        assert_eq!(
            policy.admits(&Url::parse("https://evil.example.org/m.json").unwrap()),
            Err(HostRefusal::NotAllowed {
                host: "evil.example.org".into()
            })
        );

        // IP 字面量属局域网且 allow_lan = false 被拒（IPv4 与 IPv6）。
        assert_eq!(
            policy.admits(&Url::parse("https://192.168.1.10/m.json").unwrap()),
            Err(HostRefusal::LanAddress {
                host: "192.168.1.10".into()
            })
        );
        assert_eq!(
            policy.admits(&Url::parse("https://[::1]/m.json").unwrap()),
            Err(HostRefusal::LanAddress { host: "::1".into() })
        );

        // 放行 http 与局域网后可通过。
        let lan_policy = HostPolicy::new(["192.168.1.10".into(), "::1".into()], true, true);
        assert!(lan_policy.allow_lan());
        assert!(lan_policy.allow_http());
        assert!(
            lan_policy
                .admits(&Url::parse("http://192.168.1.10:8000/manifest.json").unwrap())
                .is_ok()
        );
        assert!(
            lan_policy
                .admits(&Url::parse("http://[::1]:8000/manifest.json").unwrap())
                .is_ok()
        );
    }
}
