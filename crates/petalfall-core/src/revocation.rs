//! 维护者吊销列表与远程总开关：格式解析、实例匹配、版本区间开关判定与本机持久化。

use petalfall_modplatform::Platform;
use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 吊销列表顶层格式标识。
pub const REVOCATION_FORMAT: &str = "petalfall-revocations";
/// 吊销列表正文文件名（同时也是签名可信注释 `file` 字段要求的值）。
pub const REVOCATION_FILE_NAME: &str = "revocations.json";
/// 吊销列表正文字节上限（1 MiB）。
pub const REVOCATION_MAX_BYTES: usize = 1024 * 1024;
/// 吊销列表签名文件字节上限（4 KiB）。
pub const REVOCATION_SIGNATURE_MAX_BYTES: usize = 4096;
/// 数据目录下保存吊销列表缓存的子目录名。
pub const REVOCATION_DIR: &str = "revocations";

/// 解析后的吊销列表与远程开关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationList {
    pub serial: u64,
    pub issued_at: String,
    pub projects: Vec<RevokedProject>,
    pub versions: Vec<RevokedVersion>,
    pub hashes: Vec<RevokedHash>,
    pub switches: Vec<KillSwitch>,
}

/// 工程级吊销条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedProject {
    pub platform: Platform,
    pub project_id: String,
}

/// 版本级吊销条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedVersion {
    pub platform: Platform,
    pub project_id: String,
    pub version_id: String,
}

/// 文件哈希级吊销条目（`sha1`、`sha512` 至少一项有效，统一小写十六进制）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedHash {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

/// 远程开关条目：按启动器语义化版本闭区间生效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillSwitch {
    pub level: SwitchLevel,
    pub from: Option<semver::Version>,
    pub to: Option<semver::Version>,
}

/// 远程开关作用范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchLevel {
    StopAuto,
    StopApply,
    StopSource(Platform),
}

/// 对当前启动器版本生效的远程开关汇总状态。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SwitchState {
    pub stop_auto: bool,
    pub stop_apply: bool,
    pub stopped_sources: Vec<Platform>,
}

/// 对外展示的吊销列表本机缓存状态。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RevocationStatus {
    pub serial: Option<u64>,
    pub issued_at: Option<String>,
    pub fetched_at_ms: Option<u64>,
}

/// 实例命中吊销列表的具体层级。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RevocationHit {
    Project,
    Version,
    File { path: String },
}

/// 账本记录的单个文件哈希摘要，供吊销列表按文件匹配。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerFileHash {
    pub path: String,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

/// 参与吊销匹配的实例整合包事实。
#[derive(Debug, Clone, Copy)]
pub struct InstancePackFacts<'a> {
    pub platform: Platform,
    pub project_id: &'a str,
    pub version_id: Option<&'a str>,
    pub files: &'a [LedgerFileHash],
}

/// 解析吊销列表正文时发生的顶层错误。
#[derive(Debug, thiserror::Error)]
pub enum RevocationParseError {
    #[error("吊销列表有 {size} 字节，超过上限")]
    TooLarge { size: usize },
    #[error("吊销列表不是合法的 JSON")]
    NotJson(#[source] serde_json::Error),
    #[error("吊销列表的格式名是 {found}")]
    WrongFormat { found: String },
    #[error("吊销列表缺少 {0}")]
    MissingField(&'static str),
}

/// 本机落盘保存的吊销列表原始字节、签名与上次拉取时刻。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRevocations {
    pub list: Vec<u8>,
    pub signature: String,
    pub fetched_at_ms: Option<u64>,
}

/// 解析吊销列表 JSON 字节。
pub fn parse_revocation_list(
    _bytes: &[u8],
) -> std::result::Result<RevocationList, RevocationParseError> {
    Err(RevocationParseError::MissingField("format"))
}

impl RevocationList {
    /// 按工程、版本、文件哈希的先后顺序检查实例是否命中吊销列表。
    pub fn match_instance(&self, _facts: &InstancePackFacts<'_>) -> Option<RevocationHit> {
        None
    }

    /// 检查指定平台工程与版本是否被吊销（含工程级与版本级）。
    pub fn is_version_revoked(
        &self,
        _platform: Platform,
        _project_id: &str,
        _version_id: &str,
    ) -> bool {
        false
    }

    /// 检查给定文件哈希是否命中文件级吊销条目。
    pub fn is_hash_revoked(&self, _sha1: Option<&str>, _sha512: Option<&str>) -> bool {
        false
    }

    /// 计算对当前启动器版本生效的全部远程开关。
    pub fn switches_for(&self, _launcher: &semver::Version) -> SwitchState {
        SwitchState::default()
    }
}

impl Petalfall {
    /// 读取本机保存的吊销列表原始字节、签名与上次拉取时刻。
    pub async fn stored_revocations(&self) -> Result<Option<StoredRevocations>> {
        Ok(None)
    }

    /// 将验签通过的吊销列表原始字节、签名与拉取时刻原子落盘。
    pub async fn store_revocations(
        &self,
        _list: &[u8],
        _signature: &str,
        _fetched_at_ms: u64,
    ) -> Result<()> {
        Err(CoreError::PlatformUnsupported)
    }

    /// 编号相同时仅刷新上次拉取时刻。
    pub async fn touch_revocations(&self, _fetched_at_ms: u64) -> Result<()> {
        Err(CoreError::PlatformUnsupported)
    }
}
