//! 整合包平台链接的解析、版本校验片段生成与远端预览。

use petalfall_modplatform::Platform;
use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;

/// 链接片段中携带包文件 SHA-512 前缀的键名。
pub const PACK_FRAGMENT_KEY: &str = "petalfall-pack";
/// 链接片段中用于签名订阅的键名（留给后续版本识别）。
pub const SIGNED_FRAGMENT_KEY: &str = "petalfall-key";
/// 链接片段携带包文件 SHA-512 的前缀字节数（16 字节即 32 位小写十六进制）。
pub const PACK_HASH_PREFIX_BYTES: usize = 16;

/// 解析后的整合包链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackLink {
    Platform {
        platform: Platform,
        project: String,
        version: Option<String>,
        pack_hash_prefix: Option<String>,
    },
    /// 携带 `#petalfall-key=` 片段的签名订阅链接，当前版本不支持。
    SignedSubscription,
}

/// 整合包链接解析失败原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackLinkError {
    NotUrl,
    NotHttps,
    UnknownHost,
    NotModpack,
    Unrecognized,
    BadPackHash,
}

impl PackLinkError {
    /// 稳定的 `snake_case` 错误原因码，用于构造 `CoreError::PackLinkInvalid`。
    pub fn as_str(self) -> &'static str {
        match self {
            PackLinkError::NotUrl => "not_url",
            PackLinkError::NotHttps => "not_https",
            PackLinkError::UnknownHost => "unknown_host",
            PackLinkError::NotModpack => "not_modpack",
            PackLinkError::Unrecognized => "unrecognized",
            PackLinkError::BadPackHash => "bad_pack_hash",
        }
    }
}

/// 平台整合包链接解析并拉取元数据后的预览信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackLinkPreview {
    pub platform: Platform,
    pub project_id: String,
    pub slug: Option<String>,
    pub resolved_from_slug: bool,
    pub version_id: Option<String>,
    pub version_label: Option<String>,
    pub pack_hash_prefix: Option<String>,
    /// 仅 Modrinth 可在下载前比对主文件 SHA-512；CurseForge 为 `None`，导入下载完后核对。
    pub pack_hash_matches: Option<bool>,
    pub title: String,
    pub author: Option<String>,
    pub members: Vec<String>,
    pub organization: Option<String>,
    pub created_at: Option<String>,
    pub downloads: u64,
    pub page_url: String,
    pub input_url: String,
}

/// 实例当前版本生成的分享链接。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionLink {
    pub url: String,
    pub hashed: bool,
}

/// 解析平台整合包链接及片段参数。
pub fn parse_pack_link(_input: &str) -> std::result::Result<PackLink, PackLinkError> {
    Err(PackLinkError::Unrecognized)
}

/// 取包文件 SHA-512 十六进制串用于片段校验的小写前缀。
pub fn pack_hash_prefix(_sha512_hex: &str) -> String {
    String::new()
}

impl Petalfall {
    /// 拉取已解析平台链接对应的工程与版本事实，生成订阅预览。
    pub async fn resolve_pack_link(
        &self,
        _link: &PackLink,
        _input_url: &str,
    ) -> Result<PackLinkPreview> {
        Err(CoreError::PlatformUnsupported)
    }

    /// 生成指定整合包实例当前版本的平台链接（账本有包 SHA-512 时附带校验片段）。
    pub async fn pack_version_link(&self, _instance_id: &str) -> Result<VersionLink> {
        Err(CoreError::PlatformUnsupported)
    }
}
