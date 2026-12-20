//! petalfall-download 的独立错误类型。
//!
//! 本 crate 在 [`petalfall_base::Error`] 之上叠加下载专属的失败形态（HTTP 状态、响应体截断、
//! 大小不符、Range 不支持、分片回退双失败、多源耗尽等）。底层的哈希/IO/URL 错误经 [`Error::Base`] 直接冒泡，
//! 下游只需 `#[from] petalfall_download::Error` 一处承接。
//!
//! 错误是否可重试实现在 [`RetryableError`] 上：区分「换个时机或换个源可能就好」的瞬时故障
//! 与「重试也是白搭」的确定性失败，喂给 [`petalfall_base::retry::retry_async`] 精确控制退避。

use std::net::{IpAddr, SocketAddr};

use petalfall_base::retry::RetryableError;

use crate::credential::CredentialRealm;
use crate::watchdog::SlowCause;

/// petalfall-download 对外统一错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 底层设施错误（哈希不符、文件 IO、URL 改写等），来自 petalfall-base。
    #[error(transparent)]
    Base(#[from] petalfall_base::Error),

    /// 发送请求或读取响应体时的传输层错误（连接、超时、读到一半断开）。
    #[error("HTTP 请求失败: {url}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
        /// 出错那条连接的对端地址，只进日志、不进 Display。直连时是下载服务器，走代理时是代理。
        /// 只有响应头已到、读响应体时出错才有；连不上、TLS 握手失败时 reqwest 不给地址，为 `None`。
        remote: Option<SocketAddr>,
    },

    /// 服务器返回了非 2xx 状态码。是否重试由状态码类别决定（5xx/429/408 可重试）。
    #[error("HTTP 状态码 {status}: {url}")]
    Status { url: String, status: u16 },

    /// 实际读到的字节数少于该分块/文件应有的长度（连接中途断开）。
    #[error("响应体不完整: {url}（期望 {expected} 字节，实际 {actual} 字节）")]
    IncompleteBody {
        url: String,
        expected: u64,
        actual: u64,
    },

    /// 合并落盘后的文件大小与版本 JSON 声明的大小不一致。
    #[error("文件大小不符: {url}（期望 {expected} 字节，实际 {actual} 字节）")]
    SizeMismatch {
        url: String,
        expected: u64,
        actual: u64,
    },

    /// 对非零起始的分块请求却收到 200 整体响应，说明该源不支持 Range 分块。
    #[error("服务器不支持 Range 分块下载: {url}")]
    RangeUnsupported { url: String },

    /// 承载分块、单文件或测速探针的后台任务 panic 或被运行时取消。
    #[error("下载后台任务异常终止")]
    TaskJoin(#[source] tokio::task::JoinError),

    /// 分片路径失败后回退整文件单请求，回退同样失败。两个阶段的错误都保留，
    /// 否则只看到「回退失败」会丢掉「分片为什么挂」这一半线索（跳转 CDN 对 Range 回 404 正是如此）。
    #[error("分片下载与整文件回退均失败: {url}（分片阶段: {chunked}；回退阶段: {fallback}）")]
    ChunkedFallbackFailed {
        url: String,
        chunked: Box<Error>,
        #[source]
        fallback: Box<Error>,
    },

    /// 引擎内部不变量被破坏（候选源为空、并发信号量被关闭）。出现即是缺陷，按错误上报而不 panic。
    #[error("下载引擎内部错误: {what}")]
    Internal { what: &'static str },

    /// 优先级列表里所有下载源都试过且全部失败，附带最后一个源的错误；途中有源的内容因磁盘写满落不了盘时，
    /// 附带的是那次写盘失败。跟在源后面的副本不算源，只有写不了本机磁盘时才报它的错误。
    #[error("所有下载源均失败: {url}")]
    AllSourcesExhausted {
        url: String,
        #[source]
        last: Box<Error>,
    },

    /// 吞吐看门狗判定当前下载终点过慢，且向原地址要不到另一个终点（或换终点次数已用尽）。
    /// 换源编排据此换下一个源；已是最后一个源时关掉看门狗续传，所以它不会成为一批下载的最终错误。
    /// `cause` 决定这笔慢记不记在主机头上，见 [`Error::is_host_fault`]。
    #[error(
        "下载终点过慢：{url}（最近 {window_secs} 秒平均 {bytes_per_sec} 字节/秒，低于 {threshold} 字节/秒）"
    )]
    SlowEndpoint {
        url: String,
        bytes_per_sec: u64,
        threshold: u64,
        window_secs: u64,
        cause: SlowCause,
    },

    /// 整批下载一直没有进展，这个文件又可以先放过，批量池不再等它，见
    /// [`crate::DownloadPool::with_stall_cutoff`]。
    #[error("连续 {idle_secs} 秒没有下载进展，不再等待：{url}")]
    Stalled { url: String, idle_secs: u64 },

    /// 调用方经取消令牌放弃了本次下载；返回前已清掉该文件的临时文件与分片。
    #[error("下载已取消")]
    Cancelled,

    /// 带了凭据的那一跳被服务器以 401 拒绝。换源、重试都拿不到文件，只能换一个可用的密钥。
    #[error("{} 拒绝了下载密钥（HTTP {status}）：{url}", .realm.display_name())]
    CredentialRejected {
        realm: CredentialRealm,
        url: String,
        status: u16,
    },

    /// 密钥为空或含不能放进请求头的字符。
    #[error("{} 的下载密钥格式无效", .realm.display_name())]
    InvalidCredential { realm: CredentialRealm },

    /// 引擎逐跳跟随跳转时超过了上限；`url` 是这次请求的起始地址。
    #[error("跳转次数过多：{url}")]
    TooManyRedirects { url: String },

    /// 主机访问策略拒绝了这次请求或跳转目标（协议、凭据、表外主机或局域网地址）。
    #[error("下载主机被拒绝（{url}）：{reason}")]
    HostRefused {
        url: String,
        #[source]
        reason: petalfall_base::net_guard::HostRefusal,
    },

    /// 响应体字节数超过了大小未知任务设定的硬上限。
    #[error("下载内容超过大小上限（{limit} 字节）：{url}")]
    TooLarge { url: String, limit: u64 },

    /// 任务同时设置了下载凭据与主机策略，两者互斥。
    #[error("下载任务同时设置了凭据与主机策略，两者互斥：{url}")]
    PolicyConflict { url: String },
}

impl Error {
    /// 是否为取消。上层据此把取消与真正的失败分开呈现。
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Error::Cancelled)
    }

    /// 取该错误链上最贴近真相的 HTTP 状态码，供源健康记账与日志字段使用。
    ///
    /// 组合型错误自身没有状态码，递归到它承载的最后一次真实失败：排查时关心的是
    /// 「最终那次请求被服务器怎么拒了」。
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Error::Status { status, .. } => Some(*status),
            Error::AllSourcesExhausted { last, .. } => last.http_status(),
            Error::ChunkedFallbackFailed { fallback, .. } => fallback.http_status(),
            Error::CredentialRejected { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// 出错那条连接的对端地址，供日志字段使用；组合型错误的取法同 [`Error::http_status`]。
    pub(crate) fn remote_addr(&self) -> Option<SocketAddr> {
        match self {
            Error::Request { remote, .. } => *remote,
            Error::AllSourcesExhausted { last, .. } => last.remote_addr(),
            Error::ChunkedFallbackFailed { fallback, .. } => fallback.remote_addr(),
            _ => None,
        }
    }

    /// 对端地址的类别（见 [`peer_kind`]），与地址一起进日志。
    pub(crate) fn remote_kind(&self) -> Option<&'static str> {
        self.remote_addr().map(|addr| peer_kind(addr.ip()))
    }

    /// 是不是本机读写文件出的错（空间不足、文件被占用之类），与从哪个地址下载无关。
    pub(crate) fn is_local_io(&self) -> bool {
        match self {
            Error::Base(petalfall_base::Error::Io { .. }) => true,
            Error::ChunkedFallbackFailed { fallback, .. } => fallback.is_local_io(),
            _ => false,
        }
    }

    /// 这次失败要不要记在主机头上。整条链路都慢时换源是对的，但说明不了这台主机的好坏：记上账，
    /// 分带宽的正常主机就会被熔断沉底，后面的文件全落到可能更慢的源上。
    pub fn is_host_fault(&self) -> bool {
        match self {
            Error::SlowEndpoint {
                cause: SlowCause::Link,
                ..
            } => false,
            _ => crate::health::is_host_fault(self.http_status()),
        }
    }

    /// 这次失败是不是隔一会儿再下可能就好的网络故障：连接超时、连接被重置、读超时、读到一半断开、
    /// 5xx（含 408、429）、终点过慢。批量池据此决定整批收尾时要不要把这个文件再跑一轮。
    ///
    /// 与 [`RetryableError::is_retryable`] 不同：那是同一个源上要不要立刻再试，内容校验不符也算（重下一遍
    /// 可能就对了）。到整批收尾时这个文件已在每个源上试满，内容仍不对就是源上的文件与清单不符，过几秒再下
    /// 也一样。组合错误按里面那次真实失败判断，取法同 [`Error::http_status`]：多源耗尽只留了最后一个源的错误，
    /// 前面的源回 4xx、最后一个源连不上时照样再跑一轮，反过来则不跑。
    pub(crate) fn is_transient_network(&self) -> bool {
        match self {
            Error::AllSourcesExhausted { last, .. } => last.is_transient_network(),
            Error::ChunkedFallbackFailed { fallback, .. } => fallback.is_transient_network(),
            // 传输层错误与状态码的分级同单源重试。
            Error::Request { .. } | Error::Status { .. } => self.is_retryable(),
            Error::IncompleteBody { .. } | Error::SlowEndpoint { .. } => true,
            // 哈希与大小不符是内容问题；本地 IO 与配置类错误不是网络故障；Range 不支持是源的能力；不再等的文件
            // 是整批的决定，再跑一轮等于没有决定；其余是确定性拒绝或终态。
            Error::Base(_)
            | Error::SizeMismatch { .. }
            | Error::RangeUnsupported { .. }
            | Error::TaskJoin(_)
            | Error::Internal { .. }
            | Error::Stalled { .. }
            | Error::Cancelled
            | Error::CredentialRejected { .. }
            | Error::InvalidCredential { .. }
            | Error::TooManyRedirects { .. }
            | Error::HostRefused { .. }
            | Error::TooLarge { .. }
            | Error::PolicyConflict { .. } => false,
        }
    }

    /// 文件是不是没能从下载源拿到：连不上、被拒绝、内容与清单不符。本地写盘失败、取消、引擎自身的缺陷与任务配置
    /// 的错误不算：那些换个时间再下也一样，或者根本不该再下。安装与启动据此判断少量资源文件没下完时能不能先放过。
    /// 多源耗尽按留下的那个源的错误判断；分片与整文件回退两个阶段都是没能拿到才算，哪个阶段写不进磁盘都不算。
    pub fn is_source_fault(&self) -> bool {
        match self {
            Error::AllSourcesExhausted { last, .. } => last.is_source_fault(),
            Error::ChunkedFallbackFailed {
                chunked, fallback, ..
            } => chunked.is_source_fault() && fallback.is_source_fault(),
            Error::Base(err) => matches!(err, petalfall_base::Error::HashMismatch { .. }),
            Error::Request { .. }
            | Error::Status { .. }
            | Error::IncompleteBody { .. }
            | Error::SizeMismatch { .. }
            | Error::RangeUnsupported { .. }
            | Error::SlowEndpoint { .. }
            | Error::Stalled { .. }
            | Error::TooManyRedirects { .. } => true,
            Error::TaskJoin(_)
            | Error::Internal { .. }
            | Error::Cancelled
            | Error::CredentialRejected { .. }
            | Error::InvalidCredential { .. }
            | Error::HostRefused { .. }
            | Error::TooLarge { .. }
            | Error::PolicyConflict { .. } => false,
        }
    }

    /// 这次失败是不是磁盘写满了：自身，或多源耗尽、分片回退里包着的那次写盘失败。
    pub(crate) fn is_storage_full(&self) -> bool {
        match self {
            Error::Base(petalfall_base::Error::Io { source, .. }) => {
                source.kind() == std::io::ErrorKind::StorageFull
            }
            Error::AllSourcesExhausted { last, .. } => last.is_storage_full(),
            Error::ChunkedFallbackFailed {
                chunked, fallback, ..
            } => chunked.is_storage_full() || fallback.is_storage_full(),
            _ => false,
        }
    }

    /// 这次失败是不是哪个平台拒绝了下载密钥：自身，或多源耗尽、分片回退里包着的那次拒绝。
    /// 命令层据此给出「换一个可用的密钥」的提示，而不是笼统的下载失败。
    pub fn credential_rejection(&self) -> Option<CredentialRealm> {
        match self {
            Error::CredentialRejected { realm, .. } => Some(*realm),
            Error::AllSourcesExhausted { last, .. } => last.credential_rejection(),
            Error::ChunkedFallbackFailed {
                chunked, fallback, ..
            } => fallback
                .credential_rejection()
                .or_else(|| chunked.credential_rejection()),
            _ => None,
        }
    }
}

/// crate 级 `Result` 别名。
pub type Result<T> = std::result::Result<T, Error>;

/// 连接对端地址的类别：`loopback`、`private`、`fake_ip_range` 或 `public`。
///
/// 诊断包导出时会把日志里回环以外的地址换成 `<IP>`，类别里不含地址，能留下来：排查时凭它分得清连接是落在
/// 下载服务器上（`public`），还是被本机的代理（`loopback`）、局域网里的代理或路由器（`private`，判定同
/// [`petalfall_base::net_guard::is_lan_ip`]）、假 IP 模式的代理（`fake_ip_range`）接管了。
/// `198.18.0.0/15` 本是测试保留段，不在公网上路由，假 IP 模式的代理默认把所有域名都解析到这一段。
pub(crate) fn peer_kind(ip: IpAddr) -> &'static str {
    // 双栈套接字报出的 IPv4 映射地址按 IPv4 归类。
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    };
    if ip.is_loopback() {
        "loopback"
    } else if matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 198 && v4.octets()[1] & 0xfe == 18) {
        "fake_ip_range"
    } else if petalfall_base::net_guard::is_lan_ip(ip) {
        "private"
    } else {
        "public"
    }
}

impl RetryableError for Error {
    fn is_retryable(&self) -> bool {
        match self {
            // 委托底层：哈希不符（重下）、瞬时 IO 抖动可重试；配置/环境类不可。
            Error::Base(err) => err.is_retryable(),
            Error::Request { source, .. } => is_transient_reqwest(source),
            // 5xx 服务端抽风、429 限流、408 请求超时值得再试；403/404 等确定性拒绝立即放弃。
            Error::Status { status, .. } => {
                *status == 408 || *status == 429 || (500..=599).contains(status)
            }
            // 连接中途断开导致的截断、以及大小不符，换次尝试可能补齐。
            Error::IncompleteBody { .. } | Error::SizeMismatch { .. } => true,
            // 分片路径已被判死，整体还值不值得再来一轮，只取决于回退阶段那次失败的性质。
            Error::ChunkedFallbackFailed { fallback, .. } => fallback.is_retryable(),
            // Range 不支持是源能力问题（应切换到单流/换源，而非在同一路径上死重试）；
            // 任务 join 失败、内部错误与多源耗尽都是终态。
            Error::RangeUnsupported { .. }
            | Error::TaskJoin(_)
            | Error::Internal { .. }
            | Error::AllSourcesExhausted { .. } => false,
            // 同一个源上重试只会被打回同一个慢终点；换终点已在引擎内做过，接下来该换源。
            Error::SlowEndpoint { .. } => false,
            // 取消与不再等剩下的文件都是调用方的决定，重试或换源都违背它。
            Error::Cancelled | Error::Stalled { .. } => false,
            // 密钥被拒、密钥本身不合法、跳转成环、主机策略拒收、超过硬上限与策略冲突均是确定性失败。
            Error::CredentialRejected { .. }
            | Error::InvalidCredential { .. }
            | Error::TooManyRedirects { .. }
            | Error::HostRefused { .. }
            | Error::TooLarge { .. }
            | Error::PolicyConflict { .. } => false,
        }
    }
}

/// 判断 reqwest 传输层错误是否属于「再试一次可能就好」的瞬时故障。
///
/// 明确排除 `is_status`（状态类错误在本 crate 由 [`Error::Status`] 单独承载并分级）与
/// `is_builder`/`is_redirect`（构造/重定向配置问题，重试无益）。
///
/// `is_decode` 也算：引擎用 `Response::chunk` 读响应体，reqwest 把读体途中的一切失败（连接被断开、
/// 响应体不足声明的长度）都包成 decode 类。工作区开了 gzip 解压，坏掉的压缩流同样落在这里，
/// 那是确定性失败，但重试有次数上限，代价只是多试几次。
fn is_transient_reqwest(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect() || err.is_request() || err.is_body() || err.is_decode()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_are_retryable_client_errors_are_not() {
        let e500 = Error::Status {
            url: "http://x/a".into(),
            status: 500,
        };
        let e502 = Error::Status {
            url: "http://x/a".into(),
            status: 502,
        };
        let e429 = Error::Status {
            url: "http://x/a".into(),
            status: 429,
        };
        let e404 = Error::Status {
            url: "http://x/a".into(),
            status: 404,
        };
        let e403 = Error::Status {
            url: "http://x/a".into(),
            status: 403,
        };
        assert!(e500.is_retryable());
        assert!(e502.is_retryable());
        assert!(e429.is_retryable());
        assert!(!e404.is_retryable());
        assert!(!e403.is_retryable());
    }

    #[test]
    fn truncation_and_size_mismatch_are_retryable() {
        let truncated = Error::IncompleteBody {
            url: "http://x/a".into(),
            expected: 100,
            actual: 40,
        };
        let size = Error::SizeMismatch {
            url: "http://x/a".into(),
            expected: 100,
            actual: 99,
        };
        assert!(truncated.is_retryable());
        assert!(size.is_retryable());
    }

    #[test]
    fn range_unsupported_and_exhausted_are_terminal() {
        let range = Error::RangeUnsupported {
            url: "http://x/a".into(),
        };
        let exhausted = Error::AllSourcesExhausted {
            url: "http://x/a".into(),
            last: Box::new(Error::Status {
                url: "http://x/a".into(),
                status: 404,
            }),
        };
        assert!(!range.is_retryable());
        assert!(!exhausted.is_retryable());
    }

    #[test]
    fn cancelled_is_terminal_and_recognised() {
        assert!(!Error::Cancelled.is_retryable());
        assert!(Error::Cancelled.is_cancelled());
        let other = Error::Status {
            url: "http://x/a".into(),
            status: 503,
        };
        assert!(!other.is_cancelled());
    }

    #[test]
    fn base_hash_mismatch_bubbles_as_retryable() {
        let base = petalfall_base::Error::HashMismatch {
            algorithm: "SHA-1",
            expected: "aa".into(),
            actual: "bb".into(),
        };
        let err: Error = base.into();
        assert!(err.is_retryable());
    }

    #[test]
    fn display_carries_context() {
        let err = Error::Status {
            url: "http://host/path".into(),
            status: 503,
        };
        assert_eq!(err.to_string(), "HTTP 状态码 503: http://host/path");
    }

    #[test]
    fn http_status_digs_through_exhausted_sources() {
        let exhausted = Error::AllSourcesExhausted {
            url: "http://x/a".into(),
            last: Box::new(Error::Status {
                url: "http://mirror/a".into(),
                status: 502,
            }),
        };
        assert_eq!(exhausted.http_status(), Some(502));
        let transport = Error::IncompleteBody {
            url: "http://x/a".into(),
            expected: 10,
            actual: 3,
        };
        assert_eq!(transport.http_status(), None, "传输层失败没有状态码");
    }

    #[test]
    fn chunked_fallback_failure_follows_the_fallback_stage() {
        let err = Error::ChunkedFallbackFailed {
            url: "http://x/a".into(),
            chunked: Box::new(Error::Status {
                url: "http://x/a".into(),
                status: 404,
            }),
            fallback: Box::new(Error::Status {
                url: "http://x/a".into(),
                status: 503,
            }),
        };
        assert_eq!(err.http_status(), Some(503), "状态码取回退阶段");
        assert!(err.is_retryable(), "回退阶段是 503，整体仍值得再试");
        let message = err.to_string();
        assert!(
            message.contains("404") && message.contains("503"),
            "{message}"
        );

        let terminal = Error::ChunkedFallbackFailed {
            url: "http://x/a".into(),
            chunked: Box::new(Error::Status {
                url: "http://x/a".into(),
                status: 503,
            }),
            fallback: Box::new(Error::Status {
                url: "http://x/a".into(),
                status: 404,
            }),
        };
        assert!(!terminal.is_retryable(), "回退阶段 404 即终态");
    }

    fn rejected() -> Error {
        Error::CredentialRejected {
            realm: CredentialRealm::CurseForge,
            url: "https://edge.forgecdn.net/files/1/2/a.jar".into(),
            status: 401,
        }
    }

    #[test]
    fn credential_errors_are_terminal_and_carry_their_status() {
        let rejected = rejected();
        assert!(!rejected.is_retryable());
        assert_eq!(rejected.http_status(), Some(401));
        assert_eq!(
            rejected.to_string(),
            "CurseForge 拒绝了下载密钥（HTTP 401）：https://edge.forgecdn.net/files/1/2/a.jar"
        );

        let invalid = Error::InvalidCredential {
            realm: CredentialRealm::CurseForge,
        };
        assert!(!invalid.is_retryable());
        assert_eq!(invalid.http_status(), None);
        assert_eq!(invalid.to_string(), "CurseForge 的下载密钥格式无效");

        let redirects = Error::TooManyRedirects {
            url: "https://edge.forgecdn.net/a".into(),
        };
        assert!(!redirects.is_retryable());
        assert_eq!(redirects.http_status(), None);
        assert_eq!(
            redirects.to_string(),
            "跳转次数过多：https://edge.forgecdn.net/a"
        );
    }

    #[test]
    fn credential_rejection_is_found_inside_composite_errors() {
        assert_eq!(
            rejected().credential_rejection(),
            Some(CredentialRealm::CurseForge)
        );
        let exhausted = Error::AllSourcesExhausted {
            url: "https://edge.forgecdn.net/a".into(),
            last: Box::new(rejected()),
        };
        assert_eq!(
            exhausted.credential_rejection(),
            Some(CredentialRealm::CurseForge)
        );
        let status = |status| {
            Box::new(Error::Status {
                url: "https://edge.forgecdn.net/a".into(),
                status,
            })
        };
        let in_chunked = Error::ChunkedFallbackFailed {
            url: "https://edge.forgecdn.net/a".into(),
            chunked: Box::new(rejected()),
            fallback: status(503),
        };
        assert_eq!(
            in_chunked.credential_rejection(),
            Some(CredentialRealm::CurseForge)
        );
        let in_fallback = Error::ChunkedFallbackFailed {
            url: "https://edge.forgecdn.net/a".into(),
            chunked: status(404),
            fallback: Box::new(rejected()),
        };
        assert_eq!(
            in_fallback.credential_rejection(),
            Some(CredentialRealm::CurseForge)
        );

        // 没带凭据的那一跳收到的 401 只是普通的状态码错误。
        let plain_401 = Error::AllSourcesExhausted {
            url: "https://x/a".into(),
            last: status(401),
        };
        assert_eq!(plain_401.credential_rejection(), None);
        assert_eq!(
            Error::InvalidCredential {
                realm: CredentialRealm::CurseForge
            }
            .credential_rejection(),
            None
        );
    }

    #[test]
    fn slow_endpoint_is_terminal_and_counts_against_the_host() {
        let err = Error::SlowEndpoint {
            url: "https://node.example/f.jar?s=sig&e=1".into(),
            bytes_per_sec: 2048,
            threshold: 32768,
            window_secs: 15,
            cause: SlowCause::Endpoint,
        };
        assert!(!err.is_retryable(), "同一源上重试只会回到同一个慢终点");
        assert_eq!(err.http_status(), None);
        assert!(err.is_host_fault(), "终点的慢记作主机故障");
        assert!(!err.is_cancelled());
        assert_eq!(
            err.to_string(),
            "下载终点过慢：https://node.example/f.jar?s=sig&e=1（最近 15 秒平均 2048 字节/秒，低于 32768 字节/秒）"
        );
    }

    #[test]
    fn a_slow_link_is_not_a_host_fault() {
        let slow = Error::SlowEndpoint {
            url: "https://node.example/f.jar".into(),
            bytes_per_sec: 2048,
            threshold: 32768,
            window_secs: 15,
            cause: SlowCause::Link,
        };
        assert!(!slow.is_retryable(), "链路慢同样交给换源");
        assert!(!slow.is_host_fault(), "说明不了主机的好坏");
    }

    #[test]
    fn host_fault_follows_the_status_for_everything_else() {
        let status = |status| Error::Status {
            url: "http://x/a".into(),
            status,
        };
        assert!(!status(404).is_host_fault());
        assert!(status(503).is_host_fault());
        assert!(status(429).is_host_fault());
        assert!(
            Error::RangeUnsupported {
                url: "http://x/a".into()
            }
            .is_host_fault(),
            "没有状态码的失败算主机故障"
        );
    }

    #[test]
    fn only_network_failures_earn_another_round() {
        let status = |status| Error::Status {
            url: "http://x/a".into(),
            status,
        };
        let exhausted = |last: Error| Error::AllSourcesExhausted {
            url: "http://x/a".into(),
            last: Box::new(last),
        };
        let fallback = |chunked: Error, fallback: Error| Error::ChunkedFallbackFailed {
            url: "http://x/a".into(),
            chunked: Box::new(chunked),
            fallback: Box::new(fallback),
        };
        let truncated = || Error::IncompleteBody {
            url: "http://x/a".into(),
            expected: 10,
            actual: 3,
        };

        assert!(exhausted(status(503)).is_transient_network());
        assert!(exhausted(status(429)).is_transient_network());
        assert!(exhausted(truncated()).is_transient_network());
        assert!(
            exhausted(fallback(status(404), status(502))).is_transient_network(),
            "按回退阶段那次失败判断"
        );
        assert!(
            !exhausted(fallback(status(503), status(404))).is_transient_network(),
            "回退阶段 404 即这个源没有文件"
        );
        assert!(!exhausted(status(404)).is_transient_network());
        assert!(!exhausted(rejected()).is_transient_network());

        let hash = Error::Base(petalfall_base::Error::HashMismatch {
            algorithm: "SHA-1",
            expected: "aa".into(),
            actual: "bb".into(),
        });
        assert!(hash.is_retryable(), "同一个源上值得立刻重下");
        assert!(
            !exhausted(hash).is_transient_network(),
            "每个源都试满后仍不符，过几秒再下也一样"
        );
        let size = Error::SizeMismatch {
            url: "http://x/a".into(),
            expected: 10,
            actual: 11,
        };
        assert!(!exhausted(size).is_transient_network());
        assert!(
            !exhausted(Error::HostRefused {
                url: "https://evil.example/a".into(),
                reason: petalfall_base::net_guard::HostRefusal::NotAllowed {
                    host: "evil.example".into(),
                },
            })
            .is_transient_network()
        );
        assert!(
            !Error::TooLarge {
                url: "http://x/a".into(),
                limit: 1,
            }
            .is_transient_network()
        );
        assert!(
            !Error::PolicyConflict {
                url: "http://x/a".into(),
            }
            .is_transient_network()
        );
        assert!(!Error::Cancelled.is_transient_network());
    }

    /// 解析不了的地址在构造请求时就失败，不发网络请求也能拿到一个 reqwest 错误。
    fn transport_error() -> reqwest::Error {
        reqwest::Client::new()
            .get("::not-a-url")
            .build()
            .unwrap_err()
    }

    #[test]
    fn remote_addr_follows_the_last_real_failure() {
        let peer: SocketAddr = "198.18.0.7:443".parse().unwrap();
        let read_failed = || Error::Request {
            url: "https://x/a".into(),
            source: transport_error(),
            remote: Some(peer),
        };
        let status = |status| Error::Status {
            url: "https://x/a".into(),
            status,
        };

        assert_eq!(read_failed().remote_addr(), Some(peer));
        assert_eq!(read_failed().remote_kind(), Some("fake_ip_range"));
        assert_eq!(
            read_failed().to_string(),
            "HTTP 请求失败: https://x/a",
            "地址只进日志字段，不进界面上的文字"
        );
        let exhausted = Error::AllSourcesExhausted {
            url: "https://x/a".into(),
            last: Box::new(read_failed()),
        };
        assert_eq!(exhausted.remote_addr(), Some(peer));
        let in_fallback = Error::ChunkedFallbackFailed {
            url: "https://x/a".into(),
            chunked: Box::new(status(404)),
            fallback: Box::new(read_failed()),
        };
        assert_eq!(in_fallback.remote_addr(), Some(peer));
        let in_chunked = Error::ChunkedFallbackFailed {
            url: "https://x/a".into(),
            chunked: Box::new(read_failed()),
            fallback: Box::new(status(503)),
        };
        assert_eq!(in_chunked.remote_addr(), None, "取回退阶段那次失败");

        let connect_failed = Error::Request {
            url: "https://x/a".into(),
            source: transport_error(),
            remote: None,
        };
        assert_eq!(connect_failed.remote_addr(), None);
        assert_eq!(connect_failed.remote_kind(), None);
        assert_eq!(status(502).remote_addr(), None);
    }

    #[test]
    fn peer_kind_tells_proxies_from_download_servers() {
        let cases = [
            ("127.0.0.1", "loopback"),
            ("::1", "loopback"),
            ("::ffff:127.0.0.1", "loopback"),
            ("192.168.1.2", "private"),
            ("10.0.0.1", "private"),
            ("172.16.5.4", "private"),
            ("100.64.0.1", "private"),
            ("fd00::1", "private"),
            ("fe80::1", "private"),
            ("198.18.0.1", "fake_ip_range"),
            ("198.19.255.254", "fake_ip_range"),
            ("::ffff:198.18.0.1", "fake_ip_range"),
            ("198.17.255.255", "public"),
            ("198.20.0.1", "public"),
            ("1.1.1.1", "public"),
            ("2606:4700::1111", "public"),
            ("::ffff:8.8.8.8", "public"),
        ];
        for (ip, kind) in cases {
            assert_eq!(peer_kind(ip.parse().unwrap()), kind, "{ip}");
        }
    }

    #[test]
    fn internal_errors_are_terminal() {
        let err = Error::Internal {
            what: "文件信号量已关闭",
        };
        assert!(!err.is_retryable());
        assert_eq!(err.to_string(), "下载引擎内部错误: 文件信号量已关闭");
    }

    #[test]
    fn guard_and_limit_errors_are_terminal_and_carry_context() {
        let refused = Error::HostRefused {
            url: "https://evil.example/a.jar".into(),
            reason: petalfall_base::net_guard::HostRefusal::NotAllowed {
                host: "evil.example".into(),
            },
        };
        assert!(!refused.is_retryable());
        assert_eq!(refused.http_status(), None);
        assert!(refused.to_string().contains("evil.example"));

        let too_large = Error::TooLarge {
            url: "https://pack.example/manifest.json".into(),
            limit: 8 * 1024 * 1024,
        };
        assert!(!too_large.is_retryable());
        assert_eq!(too_large.http_status(), None);
        assert!(too_large.to_string().contains("8388608"));

        let conflict = Error::PolicyConflict {
            url: "https://pack.example/a.jar".into(),
        };
        assert!(!conflict.is_retryable());
        assert_eq!(conflict.http_status(), None);
        assert!(conflict.to_string().contains("互斥"));
    }
}
