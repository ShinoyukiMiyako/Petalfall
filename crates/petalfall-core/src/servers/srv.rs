//! `_minecraft._tcp` SRV 记录：很多服务器只给玩家一个域名，真正的主机与端口写在这条记录里。
//!
//! 规则照游戏自己的来（1.20.1 的客户端核对过）：端口是 25565 时才查，写没写出来都一样；查到了就连记录指向的
//! 主机与端口，连不上也不退回 25565；没有记录、查询出错或超时，照原地址连。

use std::cmp::Reverse;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinError;

use super::{DEFAULT_PORT, ServerAddress};

/// 一次 SRV 查询的时限。DNS 服务器不应答时系统要重试十几秒才放弃，主页与启动都等不起。
pub(crate) const SRV_TIMEOUT: Duration = Duration::from_millis(1500);

/// 一条 SRV 记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SrvRecord {
    pub priority: u16,
    pub weight: u16,
    pub target: ServerAddress,
}

/// 按名字查 SRV 记录，没有记录时为空表。会阻塞，放在阻塞线程上跑；测试换成固定的应答。
pub(crate) type SrvLookup = Arc<dyn Fn(&str) -> std::io::Result<Vec<SrvRecord>> + Send + Sync>;

/// 用系统的 DNS 查。
pub(crate) fn system_lookup() -> SrvLookup {
    Arc::new(query_system)
}

/// 定出 `address` 实际要连的主机与端口。只有查询线程 panic 才会失败。
pub(crate) async fn resolve(
    address: &ServerAddress,
    lookup: &SrvLookup,
    limit: Duration,
) -> Result<ServerAddress, JoinError> {
    if address.port != DEFAULT_PORT || !may_have_record(&address.host) {
        return Ok(address.clone());
    }
    let name = format!("_minecraft._tcp.{}", address.host);
    let query = {
        let (lookup, name) = (lookup.clone(), name.clone());
        tokio::task::spawn_blocking(move || lookup(&name))
    };
    let records = match tokio::time::timeout(limit, query).await {
        Ok(joined) => match joined? {
            Ok(records) => records,
            Err(err) => {
                tracing::debug!(name, error = %err, "查不了 SRV 记录，按默认端口连接");
                return Ok(address.clone());
            }
        },
        Err(_) => {
            tracing::debug!(name, "SRV 记录迟迟查不到，按默认端口连接");
            return Ok(address.clone());
        }
    };
    Ok(preferred(records).unwrap_or_else(|| address.clone()))
}

/// 直接写 IP 的，以及 localhost、电脑名这类不带点的本地名字，没有这条记录可查。
fn may_have_record(host: &str) -> bool {
    host.contains('.') && host.parse::<IpAddr>().is_err()
}

/// 多条记录取优先级数字最小的，同级取权重最大的。
fn preferred(records: Vec<SrvRecord>) -> Option<ServerAddress> {
    records
        .into_iter()
        .min_by_key(|record| (record.priority, Reverse(record.weight)))
        .map(|record| record.target)
}

#[cfg(windows)]
fn query_system(name: &str) -> std::io::Result<Vec<SrvRecord>> {
    use windows_sys::Win32::Foundation::{
        DNS_ERROR_RCODE_NAME_ERROR, DNS_INFO_NO_RECORDS, ERROR_SUCCESS,
    };
    use windows_sys::Win32::NetworkManagement::Dns::{
        DNS_QUERY_TREAT_AS_FQDN, DNS_RECORDA, DNS_RECORDW, DNS_TYPE_SRV, DnsFree,
        DnsFreeRecordList, DnsQuery_W,
    };

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut head: *mut DNS_RECORDA = std::ptr::null_mut();
    // 不让系统给查不到的名字补上本机的 DNS 后缀再查一遍。
    // SAFETY: `wide` 以 NUL 结尾且活过这次调用；`head` 是有效的出参；两个保留参数按文档传空。
    let status = unsafe {
        DnsQuery_W(
            wide.as_ptr(),
            DNS_TYPE_SRV,
            DNS_QUERY_TREAT_AS_FQDN,
            std::ptr::null_mut(),
            &mut head,
            std::ptr::null_mut(),
        )
    };
    let code = status.cast_signed();
    if status == DNS_ERROR_RCODE_NAME_ERROR || code == DNS_INFO_NO_RECORDS {
        return Ok(Vec::new());
    }
    if status != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(code));
    }
    let mut records = Vec::new();
    // 宽字符版的查询返回的是宽字符的记录，windows-sys 的出参类型统一写成了 DNS_RECORDA。
    let mut next = head.cast::<DNS_RECORDW>();
    // SAFETY: 查询成功时 `head` 是系统分配的单链表，释放之前每个节点都有效；`Data` 按 `wType` 取对应的成员，
    // SRV 记录的 `pNameTarget` 是以 NUL 结尾的字符串。
    while let Some(record) = unsafe { next.as_ref() } {
        next = record.pNext;
        // 应答会把目标主机的地址记录一并带回来。
        if record.wType != DNS_TYPE_SRV {
            continue;
        }
        let srv = unsafe { record.Data.SRV };
        let host = unsafe { wide_to_string(srv.pNameTarget) };
        // 目标写成「.」表示这个域名不提供该服务。
        let host = host.trim_end_matches('.');
        if host.is_empty() || srv.wPort == 0 {
            continue;
        }
        records.push(SrvRecord {
            priority: srv.wPriority,
            weight: srv.wWeight,
            target: ServerAddress {
                host: host.to_owned(),
                port: srv.wPort,
            },
        });
    }
    // SAFETY: `head` 来自上面那次成功的查询，只释放这一次，之后不再使用。
    unsafe { DnsFree(head.cast(), DnsFreeRecordList) };
    Ok(records)
}

/// # Safety
///
/// `text` 须指向以 NUL 结尾的 UTF-16 字符串。
#[cfg(windows)]
unsafe fn wide_to_string(text: *const u16) -> String {
    let mut len = 0;
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
}

#[cfg(not(windows))]
fn query_system(_name: &str) -> std::io::Result<Vec<SrvRecord>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn record(priority: u16, weight: u16, host: &str, port: u16) -> SrvRecord {
        SrvRecord {
            priority,
            weight,
            target: addr(host, port),
        }
    }

    /// 只认 `host` 这一个域名，别的名字一律当作没有记录。
    pub(crate) fn fixed_lookup(host: &str, records: Vec<SrvRecord>) -> SrvLookup {
        let expected = format!("_minecraft._tcp.{host}");
        Arc::new(move |name| {
            Ok(if name == expected {
                records.clone()
            } else {
                Vec::new()
            })
        })
    }

    fn addr(host: &str, port: u16) -> ServerAddress {
        ServerAddress {
            host: host.to_owned(),
            port,
        }
    }

    #[tokio::test]
    async fn default_port_follows_the_best_record() {
        let lookup = fixed_lookup(
            "mc.example.com",
            vec![
                record(10, 100, "backup.example.net", 1),
                record(5, 10, "light.example.net", 2),
                record(5, 60, "node.example.net", 30001),
            ],
        );
        let resolved = resolve(&addr("mc.example.com", DEFAULT_PORT), &lookup, SRV_TIMEOUT).await;
        assert_eq!(resolved.unwrap(), addr("node.example.net", 30001));

        let other = addr("other.example.com", DEFAULT_PORT);
        let resolved = resolve(&other, &lookup, SRV_TIMEOUT).await;
        assert_eq!(resolved.unwrap(), other, "没有记录时照原地址连");
    }

    #[tokio::test]
    async fn explicit_ports_and_local_hosts_are_never_looked_up() {
        let lookup: SrvLookup = Arc::new(|name| panic!("不该查 {name}"));
        for address in [
            addr("mc.example.com", 25570),
            addr("10.0.0.2", DEFAULT_PORT),
            addr("2001:db8::1", DEFAULT_PORT),
            addr("localhost", DEFAULT_PORT),
        ] {
            let resolved = resolve(&address, &lookup, SRV_TIMEOUT).await;
            assert_eq!(resolved.unwrap(), address);
        }
    }

    #[tokio::test]
    async fn failed_or_slow_lookups_keep_the_default_port() {
        let address = addr("mc.example.com", DEFAULT_PORT);
        let failing: SrvLookup = Arc::new(|_| Err(std::io::ErrorKind::ConnectionRefused.into()));
        let resolved = resolve(&address, &failing, SRV_TIMEOUT).await;
        assert_eq!(resolved.unwrap(), address);

        let slow: SrvLookup = Arc::new(|_| {
            std::thread::sleep(Duration::from_millis(500));
            Ok(vec![record(0, 0, "late.example.net", 30001)])
        });
        let resolved = resolve(&address, &slow, Duration::from_millis(20)).await;
        assert_eq!(resolved.unwrap(), address);
    }
}
