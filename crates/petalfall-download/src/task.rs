//! 下载任务描述。
//!
//! 一个 [`DownloadTask`] 是下载引擎的最小工作单元：源 URL、落盘目标、以及可选的完整性与安全契约
//! （sha1 / sha256 / md5、大小 / 大小上限、凭据或主机访问策略）。哈希一旦提供，引擎会在落盘前强制校验、
//! 不符即重下；大小一旦提供，会用于判定是否值得多线程分块以及最终的截断检查。

use std::path::PathBuf;
use std::sync::Arc;

use petalfall_base::net_guard::HostPolicy;

use crate::credential::DownloadCredential;

/// 单个文件的下载任务。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadTask {
    /// 官方源 URL（镜像改写由源调度层按 [`crate::source::SourcePlan`] 完成，任务只描述官方地址）。
    pub url: String,
    /// 落盘目标的完整路径，父目录会被自动创建。
    pub dest: PathBuf,
    /// 期望的 sha1（小写或大写均可）。提供则合并后校验，不符触发重下/换源。
    pub sha1: Option<String>,
    /// 期望的 sha256（小写或大写均可）。提供则落盘前校验，不符触发重下/换源。
    pub sha256: Option<String>,
    /// 期望的 md5（小写或大写均可）。只给来源只标了 md5 的文件用（BMCLAPI 上较早上传的 OptiFine），
    /// 校验与重下同 sha1。
    pub md5: Option<String>,
    /// 期望的文件大小（字节）。提供则用于分块决策与最终截断检查。
    pub size: Option<u64>,
    /// 下载凭据。提供则这个任务的请求都由引擎逐跳跟随跳转，只有凭据作用域内的那一跳才带上它。
    pub credential: Option<DownloadCredential>,
    /// 设了它：每一跳按策略判定，解析出的地址按 allow_lan 判定，不自动跟随跳转；与 `credential` 互斥。
    pub host_policy: Option<Arc<HostPolicy>>,
    /// 大小未知时的硬上限（取清单这类文件）；`size` 已知时 `size` 本身就是硬上限。
    pub size_limit: Option<u64>,
    /// 批量池收尾重试时算不算上它，默认算。调用方手里还有别的地址可换时关掉：在同一个地址上多等几轮，
    /// 不如失败了立刻换地址。
    pub tail_retry: bool,
    /// 每个源上只试一次，失败就换下一个，默认不这样。调用方只肯等很短的时间时用：在挂着不回应的源上把重试用完，
    /// 轮不到后面能用的源。
    pub one_try_per_source: bool,
}

impl DownloadTask {
    /// 构造一个只含 URL 与目标路径、无完整性契约的任务。
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>) -> Self {
        Self {
            url: url.into(),
            dest: dest.into(),
            sha1: None,
            sha256: None,
            md5: None,
            size: None,
            credential: None,
            host_policy: None,
            size_limit: None,
            tail_retry: true,
            one_try_per_source: false,
        }
    }

    /// 附加期望 sha1。
    pub fn with_sha1(mut self, sha1: impl Into<String>) -> Self {
        self.sha1 = Some(sha1.into());
        self
    }

    /// 附加期望 sha256。
    pub fn with_sha256(mut self, sha256: impl Into<String>) -> Self {
        self.sha256 = Some(sha256.into());
        self
    }

    /// 附加期望 md5。
    pub fn with_md5(mut self, md5: impl Into<String>) -> Self {
        self.md5 = Some(md5.into());
        self
    }

    /// 附加期望大小（字节）。
    pub fn with_size(mut self, size: u64) -> Self {
        self.size = Some(size);
        self
    }

    /// 附加下载凭据。
    pub fn with_credential(mut self, credential: DownloadCredential) -> Self {
        self.credential = Some(credential);
        self
    }

    /// 附加主机访问策略。
    pub fn with_host_policy(mut self, policy: Arc<HostPolicy>) -> Self {
        self.host_policy = Some(policy);
        self
    }

    /// 附加大小未知时的硬上限（字节）。
    pub fn with_size_limit(mut self, limit: u64) -> Self {
        self.size_limit = Some(limit);
        self
    }

    /// 批量池收尾重试时不算它，见 [`DownloadTask::tail_retry`]。
    pub fn without_tail_retry(mut self) -> Self {
        self.tail_retry = false;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_sets_optional_fields() {
        let policy = Arc::new(HostPolicy::new(["host".into()], false, false));
        let task = DownloadTask::new("https://host/a.jar", "C:/data/a.jar")
            .with_sha1("ABCDEF")
            .with_sha256("0123456789abcdef")
            .with_size(1024)
            .with_host_policy(Arc::clone(&policy))
            .with_size_limit(4096);
        assert_eq!(task.url, "https://host/a.jar");
        assert_eq!(task.dest, PathBuf::from("C:/data/a.jar"));
        assert_eq!(task.sha1.as_deref(), Some("ABCDEF"));
        assert_eq!(task.sha256.as_deref(), Some("0123456789abcdef"));
        assert_eq!(task.size, Some(1024));
        assert_eq!(task.host_policy, Some(policy));
        assert_eq!(task.size_limit, Some(4096));
    }

    #[test]
    fn new_leaves_contract_empty() {
        let task = DownloadTask::new("https://host/b", "b");
        assert!(task.sha1.is_none());
        assert!(task.sha256.is_none());
        assert!(task.size.is_none());
        assert!(task.credential.is_none());
        assert!(task.host_policy.is_none());
        assert!(task.size_limit.is_none());
    }

    #[test]
    fn with_credential_attaches_it_without_touching_the_contract() {
        let credential = DownloadCredential::curseforge("k").unwrap();
        let task = DownloadTask::new("https://edge.forgecdn.net/c.jar", "c.jar")
            .with_size(7)
            .with_credential(credential.clone());
        assert_eq!(task.credential, Some(credential));
        assert_eq!(task.size, Some(7));
        assert!(task.sha1.is_none());
        assert!(task.sha256.is_none());
        assert!(task.host_policy.is_none());
        assert!(task.size_limit.is_none());
    }
}
