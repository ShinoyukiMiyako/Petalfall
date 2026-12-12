//! 自托管签名整合包清单（`petalfall-sync`）的解析、写出与验签核对。
//!
//! 本模块定型发出后不可逆的公开格式：
//! - 顶层 `format` 固定为 `"petalfall-sync"`，能力协商经 `requires`（支持的见 [`SYNC_CAPABILITIES`]），
//!   不认识的 JSON 键一律忽略，遇到不认识的能力名整份拒收并报 [`SyncManifestError::Unsupported`]。
//! - 文件路径先过 [`SafeRelativePath`] 词法校验，再受顶层目录白名单（[`SYNC_ROOT_DIRS`]，至少两段）与
//!   根目录单文件白名单（[`SYNC_ROOT_FILES`]，只能一段且必须显式写 `soft` 或 `seed`）约束；
//!   后来才加进白名单的顶层目录要求清单声明对应的能力（[`required_capabilities`]）；
//!   同一份清单内按不区分大小写的比较键去重。
//! - 签名核对经 [`open_signed_manifest`] 依次完成 minisign 预哈希验签、可信注释按键解析、清单解析与
//!   `format`/`pack`/`epoch`/`serial` 四个可信注释字段逐字比对。

use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;

use chrono::{DateTime, SecondsFormat, Utc};
use petalfall_base::minisign::{SignatureError, SignerKey, trusted_fields, verify_detached};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::manifest::{PackLoader, game_version, loader_version};
use crate::path::SafeRelativePath;

/// 签名清单的格式标识。
pub const SYNC_FORMAT: &str = "petalfall-sync";

/// 每份清单都必须声明的基础能力。
pub const SYNC_CAP_BASE: &str = "sync@1";

/// 清单里有 `tacz/` 下的文件时必须声明的能力。
pub const SYNC_CAP_TACZ: &str = "tacz@1";

/// 本版本支持的清单能力集合。
pub const SYNC_CAPABILITIES: &[&str] = &[SYNC_CAP_BASE, SYNC_CAP_TACZ];

/// 后来才加进白名单的顶层目录，各自要求清单声明的能力。
///
/// 更早的版本不认识这些目录。清单只声明基础能力却用了它们，那些版本会把整份清单判成不合规；声明了能力，
/// 它们才会在能力协商这一步停下，提示更新启动器。
const DIR_CAPABILITIES: &[(&str, &str)] = &[("tacz", SYNC_CAP_TACZ)];

/// 清单文件的最大字节数（8 MiB）。
pub const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

/// 允许写入的实例顶层目录白名单（路径至少两段）。
pub const SYNC_ROOT_DIRS: &[&str] = &[
    "mods",
    "config",
    "defaultconfigs",
    "kubejs",
    "scripts",
    "resourcepacks",
    "shaderpacks",
    "tacz",
];

/// 允许写入的实例根目录文件白名单（只能一段，且必须显式写 `soft` 或 `seed` 策略）。
pub const SYNC_ROOT_FILES: &[&str] = &[
    "options.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat",
];

/// 平台主机白名单：不必写进清单的 `hosts` 字段。
pub const SIGNED_PLATFORM_HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "edge.forgecdn.net",
    "mediafilez.forgecdn.net",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];

/// 仅在逐跳跳转校验时额外放行的 GitHub 发布附件跳转目标：现在跳到 `release-assets`，`objects` 是以前用的，一并留着。
pub const SIGNED_REDIRECT_HOSTS: &[&str] = &[
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

const SYNC_DOCUMENT: &str = "manifest.json";
const MAX_JS_SAFE_INT: u64 = 9_007_199_254_740_991;
const MAX_PACK_NAME_CHARS: usize = 64;
const MAX_PACK_SUMMARY_CHARS: usize = 500;
const MAX_VERSION_CHARS: usize = 64;
const MAX_NOTES_CHARS: usize = 4000;
const MAX_MEMORY_MB: u32 = 262_144;
const MIN_JAVA_MAJOR: u32 = 8;
const MAX_JAVA_MAJOR: u32 = 64;
const MAX_HOSTS: usize = 32;
const MAX_GROUPS: usize = 32;
const MAX_GROUP_NAME_CHARS: usize = 32;
const MAX_GROUP_SUMMARY_CHARS: usize = 200;
const MAX_FILE_SIZE: u64 = 4_294_967_296;
const MAX_DOWNLOADS_PER_FILE: usize = 4;
const MAX_SERVERS: usize = 16;
const MAX_SERVER_NAME_CHARS: usize = 64;
const MAX_BACKUP_KEYS: usize = 4;

/// 清单发布单调戳：先比纪元（`epoch`），再比序号（`serial`）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ReleaseStamp {
    pub epoch: u64,
    pub serial: u64,
}

/// 逐文件同步策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPolicy {
    Managed,
    Soft,
    Seed,
}

/// 离线启动时的默认行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfflinePolicy {
    #[default]
    Launch,
    Ask,
}

/// 整合包基本信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPack {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub homepage: Option<Url>,
}

/// 清单发布元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRelease {
    pub stamp: ReleaseStamp,
    pub version: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub valid_until: Option<DateTime<Utc>>,
    pub notes: Option<String>,
}

/// 目标游戏版本与可选加载器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncGame {
    pub minecraft: String,
    pub loader: Option<PackLoader>,
}

/// 服主给出的可选推荐运行参数（仅数字，不收 JVM 参数文本）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncRecommended {
    pub memory_mb: Option<u32>,
    pub java_major: Option<u32>,
}

/// 命名可选组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncGroup {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub default: bool,
}

/// 文件条目的 CurseForge 出处。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncCurseForgeRef {
    pub project: u32,
    pub file: u32,
    /// 作者不允许第三方分发：下载地址是按文件编号拼出来的，订阅端下载它依赖「自动下载受限的 CurseForge 文件」。
    pub restricted: bool,
}

/// 清单里的单个文件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncFile {
    pub path: SafeRelativePath,
    pub sha256: String,
    pub sha1: Option<String>,
    pub size: u64,
    pub downloads: Vec<Url>,
    pub policy: SyncPolicy,
    pub group: Option<String>,
    pub curseforge: Option<SyncCurseForgeRef>,
}

impl SyncFile {
    /// 返回按尝试顺序排列的候选下载地址：`downloads` 依次，最后是 `files_base` 下的内容寻址地址。
    pub fn candidate_urls(&self, files_base: Option<&Url>) -> Vec<Url> {
        let mut urls = self.downloads.clone();
        if let Some(base) = files_base
            && let Some(prefix) = self.sha256.get(..2)
        {
            let relative = format!("{prefix}/{}", self.sha256);
            if let Ok(joined) = base.join(&relative) {
                urls.push(joined);
            }
        }
        urls
    }
}

/// 清单附带的推荐固定服务器条目（地址语法由上层再校验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncServer {
    pub name: String,
    pub address: String,
}

/// 解析并校验通过后的自托管签名整合包清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncManifest {
    pub requires: Vec<String>,
    pub pack: SyncPack,
    pub release: SyncRelease,
    pub game: SyncGame,
    pub recommended: SyncRecommended,
    pub hosts: Vec<String>,
    pub files_base: Option<Url>,
    pub groups: Vec<SyncGroup>,
    pub files: Vec<SyncFile>,
    pub servers: Vec<SyncServer>,
    pub backup_keys: Vec<SignerKey>,
    pub next_key: Option<SignerKey>,
    pub retired: bool,
    pub moved_to: Option<Url>,
    pub offline: OfflinePolicy,
}

/// 验签、解析、可信注释比对三步全部通过后的签名清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedManifest {
    pub manifest: SyncManifest,
    pub bytes: Vec<u8>,
    pub signature: String,
    pub signer: SignerKey,
}

/// 签名清单解析与验签错误。
#[derive(Debug, thiserror::Error)]
pub enum SyncManifestError {
    #[error(transparent)]
    Signature(#[from] SignatureError),
    #[error("这份整合包清单需要更新的落樱：{capabilities:?}")]
    Unsupported { capabilities: Vec<String> },
    #[error("整合包清单不合规：{0}")]
    Invalid(String),
    #[error("可信注释与清单不一致：{0}")]
    CommentMismatch(String),
}

/// 校验 `pack.id`：必须符合 `^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$`。
pub fn validate_pack_id(id: &str) -> Result<(), SyncManifestError> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err(SyncManifestError::Invalid(format!(
            "pack.id 长度必须为 1 到 64 个字符，实际为 {}",
            bytes.len()
        )));
    }
    if !bytes
        .iter()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
    {
        return Err(SyncManifestError::Invalid(format!(
            "pack.id「{id}」只能包含小写字母、数字与连字符"
        )));
    }
    if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
        return Err(SyncManifestError::Invalid(format!(
            "pack.id「{id}」不能以连字符开头或结尾"
        )));
    }
    Ok(())
}

/// 解析并按公开格式全部规则校验清单；`manifest_url` 用于判定「清单自身主机」。
pub fn parse_sync_manifest(
    bytes: &[u8],
    manifest_url: &Url,
) -> Result<SyncManifest, SyncManifestError> {
    parse_sync_manifest_inner(bytes, Some(manifest_url))
}

/// 一组文件路径要求清单声明的全部能力：基础能力在前，其后按 [`DIR_CAPABILITIES`] 的顺序列出用到的目录
/// 对应的能力。发布工具据此写 `requires`：没用到新目录的清单只声明基础能力，更早的版本照常能读。
pub fn required_capabilities<'a>(
    paths: impl IntoIterator<Item = &'a SafeRelativePath>,
) -> Vec<String> {
    let tops: HashSet<&str> = paths
        .into_iter()
        .filter_map(|path| path.as_str().split_once('/'))
        .map(|(top, _)| top)
        .collect();
    std::iter::once(SYNC_CAP_BASE)
        .chain(
            DIR_CAPABILITIES
                .iter()
                .filter(|(dir, _)| tops.contains(dir))
                .map(|(_, cap)| *cap),
        )
        .map(str::to_owned)
        .collect()
}

/// 发布工具用：按公开格式字段表的顺序写成 pretty JSON；写完用同一套解析逻辑读回自校验。
pub fn write_sync_manifest(manifest: &SyncManifest) -> Vec<u8> {
    let recommended =
        if manifest.recommended.memory_mb.is_some() || manifest.recommended.java_major.is_some() {
            Some(WireRecommended {
                memory_mb: manifest.recommended.memory_mb,
                java_major: manifest.recommended.java_major,
            })
        } else {
            None
        };

    let wire = WireManifest {
        format: SYNC_FORMAT,
        requires: &manifest.requires,
        pack: WirePack {
            id: &manifest.pack.id,
            name: &manifest.pack.name,
            summary: manifest.pack.summary.as_deref(),
            homepage: manifest.pack.homepage.as_ref().map(Url::as_str),
        },
        release: WireRelease {
            epoch: manifest.release.stamp.epoch,
            serial: manifest.release.stamp.serial,
            version: manifest.release.version.as_deref(),
            published_at: manifest
                .release
                .published_at
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
            valid_until: manifest
                .release
                .valid_until
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
            notes: manifest.release.notes.as_deref(),
        },
        game: WireGame {
            minecraft: &manifest.game.minecraft,
            loader: manifest.game.loader.as_ref(),
        },
        recommended,
        hosts: &manifest.hosts,
        files_base: manifest.files_base.as_ref().map(Url::as_str),
        groups: manifest
            .groups
            .iter()
            .map(|g| WireGroup {
                id: &g.id,
                name: &g.name,
                summary: g.summary.as_deref(),
                default: g.default,
            })
            .collect(),
        files: manifest
            .files
            .iter()
            .map(|f| {
                let policy = if f.policy != SyncPolicy::Managed || is_root_file_path(&f.path) {
                    Some(f.policy)
                } else {
                    None
                };
                WireFile {
                    path: f.path.as_str(),
                    sha256: &f.sha256,
                    sha1: f.sha1.as_deref(),
                    size: f.size,
                    downloads: f.downloads.iter().map(Url::as_str).collect(),
                    policy,
                    group: f.group.as_deref(),
                    curseforge: f.curseforge.map(|cf| WireCurseForge {
                        project: cf.project,
                        file: cf.file,
                        restricted: cf.restricted,
                    }),
                }
            })
            .collect(),
        servers: manifest
            .servers
            .iter()
            .map(|s| WireServer {
                name: &s.name,
                address: &s.address,
            })
            .collect(),
        backup_keys: manifest
            .backup_keys
            .iter()
            .map(SignerKey::as_base64)
            .collect(),
        next_key: manifest.next_key.as_ref().map(SignerKey::as_base64),
        retired: manifest.retired,
        moved_to: manifest.moved_to.as_ref().map(Url::as_str),
        offline: manifest.offline,
    };

    let bytes = serde_json::to_vec_pretty(&wire).expect("序列化签名清单失败");
    let reparsed = parse_sync_manifest_inner(&bytes, None)
        .expect("write_sync_manifest 写出的清单未通过读回自校验");
    debug_assert_eq!(
        &reparsed, manifest,
        "write_sync_manifest 读回结果与输入不一致"
    );
    bytes
}

/// 生成供签名写入的可信注释：`format:petalfall-sync\tpack:<pack.id>\tepoch:<纪元>\tserial:<序号>`。
pub fn trusted_comment_for(manifest: &SyncManifest) -> String {
    format!(
        "format:{SYNC_FORMAT}\tpack:{}\tepoch:{}\tserial:{}",
        manifest.pack.id, manifest.release.stamp.epoch, manifest.release.stamp.serial
    )
}

/// 验签、解析清单、比对可信注释四键，三步全过才返回 [`SignedManifest`]。
pub fn open_signed_manifest(
    bytes: &[u8],
    signature_text: &str,
    signer: &SignerKey,
    manifest_url: &Url,
) -> Result<SignedManifest, SyncManifestError> {
    let verified = verify_detached(bytes, signature_text, signer)?;
    let fields = trusted_fields(&verified.trusted_comment)?;
    let manifest = parse_sync_manifest(bytes, manifest_url)?;

    let expected_epoch = manifest.release.stamp.epoch.to_string();
    let expected_serial = manifest.release.stamp.serial.to_string();
    let checks = [
        ("format", SYNC_FORMAT),
        ("pack", manifest.pack.id.as_str()),
        ("epoch", expected_epoch.as_str()),
        ("serial", expected_serial.as_str()),
    ];
    for (key, expected) in checks {
        let Some(actual) = fields.get(key) else {
            return Err(SyncManifestError::CommentMismatch(format!(
                "可信注释缺少必填字段 {key}"
            )));
        };
        if actual != expected {
            return Err(SyncManifestError::CommentMismatch(format!(
                "字段 {key} 不一致：注释为「{actual}」，清单为「{expected}」"
            )));
        }
    }

    Ok(SignedManifest {
        manifest,
        bytes: bytes.to_vec(),
        signature: signature_text.to_owned(),
        signer: verified.signer,
    })
}

fn parse_sync_manifest_inner(
    bytes: &[u8],
    manifest_url: Option<&Url>,
) -> Result<SyncManifest, SyncManifestError> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(SyncManifestError::Invalid(format!(
            "清单有 {} 字节，超过上限 {MAX_MANIFEST_BYTES} 字节",
            bytes.len()
        )));
    }
    // 先用轻量头部核对 format 与 requires 能力协商：遇到未来版本引入的新枚举或新结构时，
    // 必须先报 Unsupported 引导更新，而不是在完整反序列化阶段误报 Invalid。
    let header: RawSyncHeader = serde_json::from_slice(bytes)
        .map_err(|err| SyncManifestError::Invalid(format!("JSON 解析失败：{err}")))?;

    if header.format != SYNC_FORMAT {
        return Err(SyncManifestError::Invalid(format!(
            "format 必须为 {SYNC_FORMAT}，实际为 {}",
            header.format
        )));
    }

    let requires = header
        .requires
        .ok_or_else(|| SyncManifestError::Invalid("缺少 requires 字段".into()))?;
    if requires.is_empty() {
        return Err(SyncManifestError::Invalid("requires 不能为空".into()));
    }
    let mut unsupported = Vec::new();
    for cap in &requires {
        if !SYNC_CAPABILITIES.contains(&cap.as_str()) && !unsupported.contains(cap) {
            unsupported.push(cap.clone());
        }
    }
    if !unsupported.is_empty() {
        return Err(SyncManifestError::Unsupported {
            capabilities: unsupported,
        });
    }
    if !requires.iter().any(|cap| cap == SYNC_CAP_BASE) {
        return Err(SyncManifestError::Invalid(format!(
            "requires 必须包含 {SYNC_CAP_BASE}"
        )));
    }

    let raw: RawSyncManifest = serde_json::from_slice(bytes)
        .map_err(|err| SyncManifestError::Invalid(format!("JSON 解析失败：{err}")))?;

    // pack
    validate_pack_id(&raw.pack.id)?;
    check_text_len_no_control("pack.name", &raw.pack.name, 1, MAX_PACK_NAME_CHARS)?;
    if let Some(summary) = &raw.pack.summary {
        check_max_chars("pack.summary", summary, MAX_PACK_SUMMARY_CHARS)?;
    }
    let homepage = raw
        .pack
        .homepage
        .as_deref()
        .map(|u| parse_http_url("pack.homepage", u))
        .transpose()?;

    // release
    check_safe_stamp_number("release.epoch", raw.release.epoch)?;
    check_safe_stamp_number("release.serial", raw.release.serial)?;
    if let Some(version) = &raw.release.version {
        check_max_chars("release.version", version, MAX_VERSION_CHARS)?;
    }
    let published_at = raw
        .release
        .published_at
        .as_deref()
        .map(|s| parse_rfc3339_utc("release.published_at", s))
        .transpose()?;
    let valid_until = raw
        .release
        .valid_until
        .as_deref()
        .map(|s| parse_rfc3339_utc("release.valid_until", s))
        .transpose()?;
    if let Some(notes) = &raw.release.notes {
        check_max_chars("release.notes", notes, MAX_NOTES_CHARS)?;
    }

    // game
    let minecraft = game_version(SYNC_DOCUMENT, "game.minecraft", &raw.game.minecraft)
        .map_err(|err| SyncManifestError::Invalid(err.to_string()))?;
    let loader = match raw.game.loader {
        Some(loader) => Some(PackLoader {
            kind: loader.kind,
            version: loader_version(SYNC_DOCUMENT, "game.loader.version", &loader.version)
                .map_err(|err| SyncManifestError::Invalid(err.to_string()))?,
        }),
        None => None,
    };

    // recommended
    let recommended = match raw.recommended {
        Some(rec) => {
            if let Some(mem) = rec.memory_mb
                && !(1..=MAX_MEMORY_MB).contains(&mem)
            {
                return Err(SyncManifestError::Invalid(format!(
                    "recommended.memory_mb 必须在 1 到 {MAX_MEMORY_MB} 之间，实际为 {mem}"
                )));
            }
            if let Some(java) = rec.java_major
                && !(MIN_JAVA_MAJOR..=MAX_JAVA_MAJOR).contains(&java)
            {
                return Err(SyncManifestError::Invalid(format!(
                    "recommended.java_major 必须在 {MIN_JAVA_MAJOR} 到 {MAX_JAVA_MAJOR} 之间，实际为 {java}"
                )));
            }
            SyncRecommended {
                memory_mb: rec.memory_mb,
                java_major: rec.java_major,
            }
        }
        None => SyncRecommended::default(),
    };

    // hosts
    if raw.hosts.len() > MAX_HOSTS {
        return Err(SyncManifestError::Invalid(format!(
            "hosts 数量超过上限 {MAX_HOSTS}"
        )));
    }
    for host in &raw.hosts {
        validate_host_entry(host)?;
    }

    let allowed_hosts = manifest_url
        .map(|url| build_allowed_hosts(url, &raw.hosts))
        .transpose()?;

    // files_base
    let files_base = raw
        .files_base
        .as_deref()
        .map(|u| parse_files_base(u, allowed_hosts.as_ref()))
        .transpose()?;

    // groups
    if raw.groups.len() > MAX_GROUPS {
        return Err(SyncManifestError::Invalid(format!(
            "groups 数量超过上限 {MAX_GROUPS}"
        )));
    }
    let mut group_ids = HashSet::with_capacity(raw.groups.len());
    let mut groups = Vec::with_capacity(raw.groups.len());
    for group in raw.groups {
        validate_group_id(&group.id)?;
        if !group_ids.insert(group.id.clone()) {
            return Err(SyncManifestError::Invalid(format!(
                "groups 中存在重复的组 id「{}」",
                group.id
            )));
        }
        check_text_len_no_control("groups[].name", &group.name, 1, MAX_GROUP_NAME_CHARS)?;
        if let Some(summary) = &group.summary {
            check_max_chars("groups[].summary", summary, MAX_GROUP_SUMMARY_CHARS)?;
        }
        groups.push(SyncGroup {
            id: group.id,
            name: group.name,
            summary: group.summary,
            default: group.default,
        });
    }

    // files
    let mut seen_paths = HashSet::with_capacity(raw.files.len());
    let mut files = Vec::with_capacity(raw.files.len());
    for file in raw.files {
        let path = SafeRelativePath::new(file.path.clone()).map_err(|err| {
            SyncManifestError::Invalid(format!("文件路径「{}」不合法：{err}", file.path))
        })?;
        if !seen_paths.insert(path.comparison_key()) {
            return Err(SyncManifestError::Invalid(format!(
                "存在不区分大小写后重复的文件路径「{}」",
                file.path
            )));
        }
        let policy = validate_file_path_and_policy(&path, file.policy, &requires)?;

        validate_lower_hex("files[].sha256", &file.sha256, 64)?;
        if let Some(sha1) = &file.sha1 {
            validate_lower_hex("files[].sha1", sha1, 40)?;
        }
        if file.size > MAX_FILE_SIZE {
            return Err(SyncManifestError::Invalid(format!(
                "文件「{}」的大小 {} 超过上限 {MAX_FILE_SIZE}",
                file.path, file.size
            )));
        }
        if file.downloads.len() > MAX_DOWNLOADS_PER_FILE {
            return Err(SyncManifestError::Invalid(format!(
                "文件「{}」的 downloads 数量超过上限 {MAX_DOWNLOADS_PER_FILE}",
                file.path
            )));
        }
        if file.downloads.is_empty() && files_base.is_none() {
            return Err(SyncManifestError::Invalid(format!(
                "文件「{}」没有 downloads，且清单未提供 files_base",
                file.path
            )));
        }
        let mut downloads = Vec::with_capacity(file.downloads.len());
        for raw_url in &file.downloads {
            let url = parse_http_url("files[].downloads[]", raw_url)?;
            if let Some(allowed) = &allowed_hosts {
                let host = extract_normalized_host(&url)?;
                if !allowed.contains(&host) {
                    return Err(SyncManifestError::Invalid(format!(
                        "文件「{}」的下载地址主机「{host}」不在允许主机集合中",
                        file.path
                    )));
                }
            }
            downloads.push(url);
        }
        if let Some(group_id) = &file.group
            && !group_ids.contains(group_id)
        {
            return Err(SyncManifestError::Invalid(format!(
                "文件「{}」引用了不存在的可选组「{group_id}」",
                file.path
            )));
        }
        let curseforge = match file.curseforge {
            Some(cf) => {
                if cf.project == 0 || cf.file == 0 {
                    return Err(SyncManifestError::Invalid(format!(
                        "文件「{}」的 curseforge.project 与 curseforge.file 必须为正整数",
                        file.path
                    )));
                }
                // 标了 CurseForge 出处的文件由平台提供，不能回落到服主的 files_base。
                if downloads.is_empty() {
                    return Err(SyncManifestError::Invalid(format!(
                        "文件「{}」标了 curseforge 却没有 downloads",
                        file.path
                    )));
                }
                Some(SyncCurseForgeRef {
                    project: cf.project,
                    file: cf.file,
                    restricted: cf.restricted,
                })
            }
            None => None,
        };
        files.push(SyncFile {
            path,
            sha256: file.sha256,
            sha1: file.sha1,
            size: file.size,
            downloads,
            policy,
            group: file.group,
            curseforge,
        });
    }

    // servers
    if raw.servers.len() > MAX_SERVERS {
        return Err(SyncManifestError::Invalid(format!(
            "servers 数量超过上限 {MAX_SERVERS}"
        )));
    }
    let mut servers = Vec::with_capacity(raw.servers.len());
    for server in raw.servers {
        check_text_len_no_control("servers[].name", &server.name, 1, MAX_SERVER_NAME_CHARS)?;
        if server.address.trim().is_empty() || server.address.chars().any(char::is_control) {
            return Err(SyncManifestError::Invalid(
                "servers[].address 不能为空且不能包含控制字符".into(),
            ));
        }
        servers.push(SyncServer {
            name: server.name,
            address: server.address,
        });
    }

    // backup_keys & next_key
    if raw.backup_keys.len() > MAX_BACKUP_KEYS {
        return Err(SyncManifestError::Invalid(format!(
            "backup_keys 数量超过上限 {MAX_BACKUP_KEYS}"
        )));
    }
    let mut backup_keys = Vec::with_capacity(raw.backup_keys.len());
    for raw_key in &raw.backup_keys {
        let key = SignerKey::from_base64(raw_key)
            .map_err(|err| SyncManifestError::Invalid(format!("backup_keys 公钥无效：{err}")))?;
        backup_keys.push(key);
    }
    let next_key = raw
        .next_key
        .as_deref()
        .map(|raw_key| {
            SignerKey::from_base64(raw_key)
                .map_err(|err| SyncManifestError::Invalid(format!("next_key 公钥无效：{err}")))
        })
        .transpose()?;

    // moved_to
    let moved_to = raw.moved_to.as_deref().map(parse_moved_to).transpose()?;

    Ok(SyncManifest {
        requires: raw.requires,
        pack: SyncPack {
            id: raw.pack.id,
            name: raw.pack.name,
            summary: raw.pack.summary,
            homepage,
        },
        release: SyncRelease {
            stamp: ReleaseStamp {
                epoch: raw.release.epoch,
                serial: raw.release.serial,
            },
            version: raw.release.version,
            published_at,
            valid_until,
            notes: raw.release.notes,
        },
        game: SyncGame { minecraft, loader },
        recommended,
        hosts: raw.hosts,
        files_base,
        groups,
        files,
        servers,
        backup_keys,
        next_key,
        retired: raw.retired,
        moved_to,
        offline: raw.offline,
    })
}

fn is_root_file_path(path: &SafeRelativePath) -> bool {
    !path.as_str().contains('/') && SYNC_ROOT_FILES.contains(&path.as_str())
}

fn validate_file_path_and_policy(
    path: &SafeRelativePath,
    explicit_policy: Option<SyncPolicy>,
    requires: &[String],
) -> Result<SyncPolicy, SyncManifestError> {
    let raw = path.as_str();
    match raw.split_once('/') {
        Some((top, _)) => {
            if !SYNC_ROOT_DIRS.contains(&top) {
                return Err(SyncManifestError::Invalid(format!(
                    "路径「{raw}」的顶层目录「{top}」不在允许范围内"
                )));
            }
            let missing = DIR_CAPABILITIES
                .iter()
                .find(|(dir, cap)| *dir == top && !requires.iter().any(|have| have == cap));
            if let Some((_, cap)) = missing {
                return Err(SyncManifestError::Invalid(format!(
                    "路径「{raw}」在「{top}」目录下，requires 必须声明 {cap}"
                )));
            }
            Ok(explicit_policy.unwrap_or(SyncPolicy::Managed))
        }
        None => {
            if !SYNC_ROOT_FILES.contains(&raw) {
                return Err(SyncManifestError::Invalid(format!(
                    "根目录文件「{raw}」不在允许范围内"
                )));
            }
            match explicit_policy {
                Some(policy @ (SyncPolicy::Soft | SyncPolicy::Seed)) => Ok(policy),
                Some(SyncPolicy::Managed) => Err(SyncManifestError::Invalid(format!(
                    "根目录文件「{raw}」不能使用 managed 策略，必须显式写 soft 或 seed"
                ))),
                None => Err(SyncManifestError::Invalid(format!(
                    "根目录文件「{raw}」必须显式指定 soft 或 seed 策略"
                ))),
            }
        }
    }
}

fn check_safe_stamp_number(field: &str, value: u64) -> Result<(), SyncManifestError> {
    if !(1..=MAX_JS_SAFE_INT).contains(&value) {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 必须在 1 到 {MAX_JS_SAFE_INT} 之间，实际为 {value}"
        )));
    }
    Ok(())
}

fn check_text_len_no_control(
    field: &str,
    text: &str,
    min_chars: usize,
    max_chars: usize,
) -> Result<(), SyncManifestError> {
    let len = text.chars().count();
    if len < min_chars || len > max_chars {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 长度必须在 {min_chars} 到 {max_chars} 个字符之间，实际为 {len}"
        )));
    }
    if text.trim().is_empty() {
        return Err(SyncManifestError::Invalid(format!("{field} 不能为空白")));
    }
    if text.chars().any(char::is_control) {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 不能包含控制字符"
        )));
    }
    Ok(())
}

fn check_max_chars(field: &str, text: &str, max_chars: usize) -> Result<(), SyncManifestError> {
    let len = text.chars().count();
    if len > max_chars {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 长度超过上限 {max_chars} 个字符（实际 {len}）"
        )));
    }
    Ok(())
}

fn parse_rfc3339_utc(field: &str, text: &str) -> Result<DateTime<Utc>, SyncManifestError> {
    DateTime::parse_from_rfc3339(text)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| {
            SyncManifestError::Invalid(format!("{field} 不是合法的 RFC 3339 时刻：{err}"))
        })
}

fn parse_http_url(field: &str, raw: &str) -> Result<Url, SyncManifestError> {
    let url = Url::parse(raw)
        .map_err(|err| SyncManifestError::Invalid(format!("{field} 不是合法地址：{err}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 只允许 http 或 https 协议：{raw}"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 不能带有用户信息：{raw}"
        )));
    }
    if url.host().is_none() {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 缺少主机名：{raw}"
        )));
    }
    Ok(url)
}

fn parse_files_base(
    raw: &str,
    allowed_hosts: Option<&BTreeSet<String>>,
) -> Result<Url, SyncManifestError> {
    let url = parse_http_url("files_base", raw)?;
    if url.query().is_some() {
        return Err(SyncManifestError::Invalid(format!(
            "files_base 不能带有查询串：{raw}"
        )));
    }
    if url.fragment().is_some() {
        return Err(SyncManifestError::Invalid(format!(
            "files_base 不能带有片段：{raw}"
        )));
    }
    if !url.path().ends_with('/') {
        return Err(SyncManifestError::Invalid(format!(
            "files_base 路径必须以 / 结尾：{raw}"
        )));
    }
    if let Some(allowed) = allowed_hosts {
        let host = extract_normalized_host(&url)?;
        if !allowed.contains(&host) {
            return Err(SyncManifestError::Invalid(format!(
                "files_base 的主机「{host}」不在允许主机集合中"
            )));
        }
    }
    Ok(url)
}

fn parse_moved_to(raw: &str) -> Result<Url, SyncManifestError> {
    let url = parse_http_url("moved_to", raw)?;
    if url.fragment().is_some() {
        return Err(SyncManifestError::Invalid(format!(
            "moved_to 不能带有片段：{raw}"
        )));
    }
    Ok(url)
}

fn validate_host_entry(host: &str) -> Result<(), SyncManifestError> {
    if host.is_empty() {
        return Err(SyncManifestError::Invalid("hosts 中包含空主机".into()));
    }
    if host.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(SyncManifestError::Invalid(format!(
            "hosts 项「{host}」必须全部小写"
        )));
    }
    if host.chars().any(char::is_whitespace)
        || host.contains('/')
        || host.contains('?')
        || host.contains('#')
        || host.contains('@')
        || host.contains('[')
        || host.contains(']')
    {
        return Err(SyncManifestError::Invalid(format!(
            "hosts 项「{host}」不能包含协议、路径、端口或空白"
        )));
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    if host.contains(':') {
        return Err(SyncManifestError::Invalid(format!(
            "hosts 项「{host}」不能带端口或非法冒号"
        )));
    }
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err(SyncManifestError::Invalid(format!(
            "hosts 项「{host}」不是合法主机名"
        )));
    }
    match Host::parse(host) {
        Ok(Host::Domain(domain)) if domain == host => Ok(()),
        _ => Err(SyncManifestError::Invalid(format!(
            "hosts 项「{host}」不是合法的小写主机名或 IP 字面量"
        ))),
    }
}

fn build_allowed_hosts(
    manifest_url: &Url,
    extra_hosts: &[String],
) -> Result<BTreeSet<String>, SyncManifestError> {
    let mut allowed = BTreeSet::new();
    allowed.insert(extract_normalized_host(manifest_url)?);
    for host in extra_hosts {
        if let Ok(ip) = host.parse::<IpAddr>() {
            allowed.insert(ip.to_string());
        } else {
            allowed.insert(host.to_ascii_lowercase());
        }
    }
    for host in SIGNED_PLATFORM_HOSTS {
        allowed.insert((*host).to_owned());
    }
    Ok(allowed)
}

fn extract_normalized_host(url: &Url) -> Result<String, SyncManifestError> {
    match url.host() {
        Some(Host::Domain(domain)) => Ok(domain.to_ascii_lowercase()),
        Some(Host::Ipv4(v4)) => Ok(v4.to_string()),
        Some(Host::Ipv6(v6)) => Ok(v6.to_string()),
        None => Err(SyncManifestError::Invalid(format!(
            "地址缺少主机名：{}",
            url.as_str()
        ))),
    }
}

fn validate_group_id(id: &str) -> Result<(), SyncManifestError> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return Err(SyncManifestError::Invalid(format!(
            "groups[].id 长度必须为 1 到 32 个字符，实际为 {}",
            bytes.len()
        )));
    }
    if !bytes
        .iter()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
    {
        return Err(SyncManifestError::Invalid(format!(
            "groups[].id「{id}」只能包含小写字母、数字与连字符"
        )));
    }
    Ok(())
}

fn validate_lower_hex(field: &str, value: &str, len: usize) -> Result<(), SyncManifestError> {
    if value.len() != len
        || !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(SyncManifestError::Invalid(format!(
            "{field} 必须是 {len} 位小写十六进制"
        )));
    }
    Ok(())
}

// --- 反序列化中间层（默认忽略未知键） ---

#[derive(Deserialize)]
struct RawSyncHeader {
    format: String,
    #[serde(default)]
    requires: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawSyncManifest {
    requires: Vec<String>,
    pack: RawSyncPack,
    release: RawSyncRelease,
    game: RawSyncGame,
    #[serde(default)]
    recommended: Option<RawSyncRecommended>,
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    files_base: Option<String>,
    #[serde(default)]
    groups: Vec<RawSyncGroup>,
    files: Vec<RawSyncFile>,
    #[serde(default)]
    servers: Vec<RawSyncServer>,
    #[serde(default)]
    backup_keys: Vec<String>,
    #[serde(default)]
    next_key: Option<String>,
    #[serde(default)]
    retired: bool,
    #[serde(default)]
    moved_to: Option<String>,
    #[serde(default)]
    offline: OfflinePolicy,
}

#[derive(Deserialize)]
struct RawSyncPack {
    id: String,
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
}

#[derive(Deserialize)]
struct RawSyncRelease {
    epoch: u64,
    serial: u64,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    valid_until: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Deserialize)]
struct RawSyncGame {
    minecraft: String,
    #[serde(default)]
    loader: Option<PackLoader>,
}

#[derive(Deserialize)]
struct RawSyncRecommended {
    #[serde(default)]
    memory_mb: Option<u32>,
    #[serde(default)]
    java_major: Option<u32>,
}

#[derive(Deserialize)]
struct RawSyncGroup {
    id: String,
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    default: bool,
}

#[derive(Deserialize)]
struct RawSyncFile {
    path: String,
    sha256: String,
    #[serde(default)]
    sha1: Option<String>,
    size: u64,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    policy: Option<SyncPolicy>,
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    curseforge: Option<RawSyncCurseForge>,
}

#[derive(Deserialize)]
struct RawSyncCurseForge {
    project: u32,
    file: u32,
    #[serde(default)]
    restricted: bool,
}

#[derive(Deserialize)]
struct RawSyncServer {
    name: String,
    address: String,
}

// --- 序列化中间层（严格按公开格式字段表顺序输出） ---

#[derive(Serialize)]
struct WireManifest<'a> {
    format: &'static str,
    requires: &'a [String],
    pack: WirePack<'a>,
    release: WireRelease<'a>,
    game: WireGame<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recommended: Option<WireRecommended>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    hosts: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    files_base: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    groups: Vec<WireGroup<'a>>,
    files: Vec<WireFile<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    servers: Vec<WireServer<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    backup_keys: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_key: Option<&'a str>,
    #[serde(skip_serializing_if = "is_false")]
    retired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    moved_to: Option<&'a str>,
    #[serde(skip_serializing_if = "is_default_offline")]
    offline: OfflinePolicy,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_default_offline(v: &OfflinePolicy) -> bool {
    *v == OfflinePolicy::Launch
}

#[derive(Serialize)]
struct WirePack<'a> {
    id: &'a str,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    homepage: Option<&'a str>,
}

#[derive(Serialize)]
struct WireRelease<'a> {
    epoch: u64,
    serial: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_until: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<&'a str>,
}

#[derive(Serialize)]
struct WireGame<'a> {
    minecraft: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    loader: Option<&'a PackLoader>,
}

#[derive(Serialize)]
struct WireRecommended {
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_mb: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    java_major: Option<u32>,
}

#[derive(Serialize)]
struct WireGroup<'a> {
    id: &'a str,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<&'a str>,
    default: bool,
}

#[derive(Serialize)]
struct WireFile<'a> {
    path: &'a str,
    sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha1: Option<&'a str>,
    size: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    downloads: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<SyncPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    curseforge: Option<WireCurseForge>,
}

#[derive(Serialize)]
struct WireCurseForge {
    project: u32,
    file: u32,
    #[serde(skip_serializing_if = "is_false")]
    restricted: bool,
}

#[derive(Serialize)]
struct WireServer<'a> {
    name: &'a str,
    address: &'a str,
}

#[cfg(test)]
mod tests {
    use petalfall_base::minisign::{generate_key, sign_detached};
    use serde_json::{Value, json};

    use super::*;
    use crate::manifest::PackLoaderKind;

    const TEST_BACKUP_KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const MANIFEST_URL: &str = "https://pack.lotus.example.org/manifest.json";

    fn hex64(prefix: &str) -> String {
        format!("{prefix}{}", "0".repeat(64 - prefix.len()))
    }

    fn hex40(prefix: &str) -> String {
        format!("{prefix}{}", "a".repeat(40 - prefix.len()))
    }

    fn sample_url() -> Url {
        Url::parse(MANIFEST_URL).unwrap()
    }

    fn sample_manifest_json() -> Value {
        json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": {
                "id": "lotus-survival",
                "name": "莲花生存",
                "summary": "莲花生存服的客户端整合包",
                "homepage": "https://lotus.example.org"
            },
            "release": {
                "epoch": 1,
                "serial": 38,
                "version": "2026.11-4",
                "published_at": "2026-11-24T12:00:00Z",
                "notes": "Create 更新；新增可选的光影组。"
            },
            "game": {
                "minecraft": "1.20.1",
                "loader": { "kind": "forge", "version": "47.3.0" }
            },
            "recommended": { "memory_mb": 6144, "java_major": 17 },
            "hosts": ["lotus-pack.oss.example.com"],
            "files_base": "https://lotus-pack.oss.example.com/files/",
            "groups": [{
                "id": "shaders",
                "name": "光影",
                "summary": "需要较好的显卡",
                "default": false
            }],
            "files": [
                {
                    "path": "mods/create-1.20.1-0.5.1j.jar",
                    "sha256": hex64("9f2c"),
                    "sha1": hex40("3b1f"),
                    "size": 15312345,
                    "downloads": ["https://cdn.modrinth.com/data/create/create-1.20.1-0.5.1j.jar"]
                },
                {
                    "path": "mods/lotus-core-2.4.jar",
                    "sha256": hex64("77ae"),
                    "size": 88123
                },
                {
                    "path": "config/create-client.toml",
                    "sha256": hex64("a1b2"),
                    "size": 2311,
                    "policy": "soft"
                },
                {
                    "path": "options.txt",
                    "sha256": hex64("d4e5"),
                    "size": 5120,
                    "policy": "seed"
                },
                {
                    "path": "shaderpacks/Complementary.zip",
                    "sha256": hex64("0f0f"),
                    "size": 812345,
                    "group": "shaders",
                    "downloads": ["https://cdn.modrinth.com/data/shaders/Complementary.zip"]
                }
            ],
            "servers": [{ "name": "莲花生存", "address": "mc.lotus.example.org" }],
            "backup_keys": [TEST_BACKUP_KEY],
            "unknown_future_field": { "ignored": true }
        })
    }

    fn parse_val(val: &Value) -> Result<SyncManifest, SyncManifestError> {
        let bytes = serde_json::to_vec(val).unwrap();
        parse_sync_manifest(&bytes, &sample_url())
    }

    #[test]
    fn parses_design_example_manifest_and_asserts_every_field() {
        let manifest = parse_val(&sample_manifest_json()).unwrap();
        assert_eq!(manifest.requires, vec!["sync@1"]);
        assert_eq!(manifest.pack.id, "lotus-survival");
        assert_eq!(manifest.pack.name, "莲花生存");
        assert_eq!(
            manifest.pack.summary.as_deref(),
            Some("莲花生存服的客户端整合包")
        );
        assert_eq!(
            manifest.pack.homepage.as_ref().map(Url::as_str),
            Some("https://lotus.example.org/")
        );
        assert_eq!(
            manifest.release.stamp,
            ReleaseStamp {
                epoch: 1,
                serial: 38
            }
        );
        assert_eq!(manifest.release.version.as_deref(), Some("2026.11-4"));
        assert_eq!(
            manifest.release.published_at,
            Some(
                DateTime::parse_from_rfc3339("2026-11-24T12:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc)
            )
        );
        assert_eq!(manifest.release.valid_until, None);
        assert_eq!(
            manifest.release.notes.as_deref(),
            Some("Create 更新；新增可选的光影组。")
        );
        assert_eq!(manifest.game.minecraft, "1.20.1");
        assert_eq!(
            manifest.game.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.3.0".into(),
            })
        );
        assert_eq!(manifest.recommended.memory_mb, Some(6144));
        assert_eq!(manifest.recommended.java_major, Some(17));
        assert_eq!(manifest.hosts, vec!["lotus-pack.oss.example.com"]);
        assert_eq!(
            manifest.files_base.as_ref().map(Url::as_str),
            Some("https://lotus-pack.oss.example.com/files/")
        );
        assert_eq!(manifest.groups.len(), 1);
        assert_eq!(manifest.groups[0].id, "shaders");
        assert_eq!(manifest.groups[0].name, "光影");
        assert_eq!(
            manifest.groups[0].summary.as_deref(),
            Some("需要较好的显卡")
        );
        assert!(!manifest.groups[0].default);

        assert_eq!(manifest.files.len(), 5);
        assert_eq!(manifest.files[0].policy, SyncPolicy::Managed);
        assert_eq!(
            manifest.files[0].sha1.as_deref(),
            Some(hex40("3b1f").as_str())
        );
        assert_eq!(manifest.files[1].downloads.len(), 0);
        assert_eq!(manifest.files[2].policy, SyncPolicy::Soft);
        assert_eq!(manifest.files[3].path.as_str(), "options.txt");
        assert_eq!(manifest.files[3].policy, SyncPolicy::Seed);
        assert_eq!(manifest.files[4].group.as_deref(), Some("shaders"));
        assert!(manifest.files.iter().all(|f| f.curseforge.is_none()));

        assert_eq!(manifest.servers.len(), 1);
        assert_eq!(manifest.servers[0].name, "莲花生存");
        assert_eq!(manifest.servers[0].address, "mc.lotus.example.org");
        assert_eq!(manifest.backup_keys.len(), 1);
        assert_eq!(manifest.backup_keys[0].as_base64(), TEST_BACKUP_KEY);
        assert_eq!(manifest.next_key, None);
        assert!(!manifest.retired);
        assert_eq!(manifest.moved_to, None);
        assert_eq!(manifest.offline, OfflinePolicy::Launch);
    }

    #[test]
    fn write_sync_manifest_roundtrips_and_candidate_urls_follow_content_addressing() {
        let mut manifest = parse_val(&sample_manifest_json()).unwrap();
        manifest.offline = OfflinePolicy::Ask;
        manifest.retired = true;
        manifest.moved_to =
            Some(Url::parse("https://new.lotus.example.org/manifest.json").unwrap());
        manifest.next_key = Some(SignerKey::from_base64(TEST_BACKUP_KEY).unwrap());
        manifest.release.valid_until = Some(
            DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );

        let bytes = write_sync_manifest(&manifest);
        let reparsed = parse_sync_manifest(&bytes, &sample_url()).unwrap();
        assert_eq!(reparsed, manifest);
        assert!(!std::str::from_utf8(&bytes).unwrap().contains("curseforge"));

        // 自托管文件的 candidate_urls 拼出 files_base/<前两位>/<完整 sha256>。
        let self_hosted = &manifest.files[1];
        assert_eq!(
            self_hosted
                .candidate_urls(manifest.files_base.as_ref())
                .into_iter()
                .map(|u| u.to_string())
                .collect::<Vec<_>>(),
            vec![format!(
                "https://lotus-pack.oss.example.com/files/77/{}",
                hex64("77ae")
            )]
        );
        // 有 downloads 且有 files_base 时：downloads 在前，内容寻址在最后。
        let platform_file = &manifest.files[0];
        assert_eq!(
            platform_file
                .candidate_urls(manifest.files_base.as_ref())
                .into_iter()
                .map(|u| u.to_string())
                .collect::<Vec<_>>(),
            vec![
                "https://cdn.modrinth.com/data/create/create-1.20.1-0.5.1j.jar".to_owned(),
                format!(
                    "https://lotus-pack.oss.example.com/files/9f/{}",
                    hex64("9f2c")
                ),
            ]
        );
    }

    #[test]
    fn rejects_oversized_manifest_and_every_top_level_rule() {
        let oversized = vec![b' '; (MAX_MANIFEST_BYTES + 1) as usize];
        assert!(matches!(
            parse_sync_manifest(&oversized, &sample_url()),
            Err(SyncManifestError::Invalid(_))
        ));

        // format 不对。
        let mut doc = sample_manifest_json();
        doc["format"] = json!("other-format");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // requires 为空。
        let mut doc = sample_manifest_json();
        doc["requires"] = json!([]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // requires 含未知能力报 Unsupported。
        let mut doc = sample_manifest_json();
        doc["requires"] = json!(["sync@1", "sync@2", "patch@1"]);
        match parse_val(&doc) {
            Err(SyncManifestError::Unsupported { capabilities }) => {
                assert_eq!(capabilities, vec!["sync@2", "patch@1"]);
            }
            other => panic!("期望 Unsupported，得到 {other:?}"),
        }

        // pack.id 边界：合法 1 字符与 64 字符通过；非法全拒。
        assert!(validate_pack_id("a").is_ok());
        assert!(validate_pack_id(&"a".repeat(64)).is_ok());
        for bad_id in ["", "-abc", "abc-", "Abc", "a_b", &"a".repeat(65)] {
            assert!(validate_pack_id(bad_id).is_err(), "{bad_id} 应被拒绝");
            let mut doc = sample_manifest_json();
            doc["pack"]["id"] = json!(bad_id);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }

        // pack.name 空、超长、含控制字符。
        for bad_name in ["", "   ", "a\nb", &"字".repeat(65)] {
            let mut doc = sample_manifest_json();
            doc["pack"]["name"] = json!(bad_name);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }

        // pack.summary 超长。
        let mut doc = sample_manifest_json();
        doc["pack"]["summary"] = json!("x".repeat(501));
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // pack.homepage 协议与用户信息。
        for bad_hp in [
            "ftp://lotus.example.org",
            "https://user:pass@lotus.example.org",
        ] {
            let mut doc = sample_manifest_json();
            doc["pack"]["homepage"] = json!(bad_hp);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }

        // release.epoch 与 serial：0 与超过 2^53-1 均拒收。
        for bad_num in [0u64, MAX_JS_SAFE_INT + 1] {
            let mut doc = sample_manifest_json();
            doc["release"]["epoch"] = json!(bad_num);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));

            let mut doc = sample_manifest_json();
            doc["release"]["serial"] = json!(bad_num);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }

        // release.version、notes、published_at、valid_until。
        let mut doc = sample_manifest_json();
        doc["release"]["version"] = json!("v".repeat(65));
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["release"]["notes"] = json!("n".repeat(4001));
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["release"]["published_at"] = json!("2026-11-24");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["release"]["valid_until"] = json!("not-a-timestamp");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // game.minecraft 与 game.loader 非法路径段或未知加载器。
        let mut doc = sample_manifest_json();
        doc["game"]["minecraft"] = json!("../1.20.1");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["game"]["loader"]["version"] = json!("47/3.0");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["game"]["loader"]["kind"] = json!("liteloader");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // recommended 范围边界。
        for bad_mem in [0u32, 262_145] {
            let mut doc = sample_manifest_json();
            doc["recommended"]["memory_mb"] = json!(bad_mem);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }
        for bad_java in [7u32, 65] {
            let mut doc = sample_manifest_json();
            doc["recommended"]["java_major"] = json!(bad_java);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }
    }

    #[test]
    fn rejects_invalid_hosts_files_base_groups_servers_keys_and_moved_to() {
        // hosts 超数、大写、带协议、带端口、带路径。
        let mut doc = sample_manifest_json();
        doc["hosts"] = json!(
            (0..33)
                .map(|i| format!("h{i}.example.com"))
                .collect::<Vec<_>>()
        );
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        for bad_host in [
            "Upper.Example.com",
            "https://example.com",
            "example.com:8080",
            "example.com/path",
            "",
        ] {
            let mut doc = sample_manifest_json();
            doc["hosts"] = json!([bad_host]);
            assert!(
                matches!(parse_val(&doc), Err(SyncManifestError::Invalid(_))),
                "{bad_host} 应被拒绝"
            );
        }

        // files_base 缺尾斜杠、带查询、带片段、带用户凭据、主机未登记。
        for bad_base in [
            "https://lotus-pack.oss.example.com/files",
            "https://lotus-pack.oss.example.com/files/?a=1",
            "https://lotus-pack.oss.example.com/files/#top",
            "https://user@lotus-pack.oss.example.com/files/",
            "https://unlisted.example.com/files/",
        ] {
            let mut doc = sample_manifest_json();
            doc["files_base"] = json!(bad_base);
            assert!(
                matches!(parse_val(&doc), Err(SyncManifestError::Invalid(_))),
                "{bad_base} 应被拒绝"
            );
        }

        // groups 重复 id、非法 id、超数。
        let mut doc = sample_manifest_json();
        doc["groups"] = json!([
            { "id": "shaders", "name": "光影1" },
            { "id": "shaders", "name": "光影2" }
        ]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["groups"] = json!([{ "id": "Bad_Id", "name": "光影" }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["groups"] = json!(
            (0..33)
                .map(|i| json!({ "id": format!("g{i}"), "name": format!("组{i}") }))
                .collect::<Vec<_>>()
        );
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // servers 超数或名称超长。
        let mut doc = sample_manifest_json();
        doc["servers"] = json!(
            (0..17)
                .map(|i| json!({ "name": format!("s{i}"), "address": "mc.example.org" }))
                .collect::<Vec<_>>()
        );
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // backup_keys 超数或非法公钥、next_key 非法公钥。
        let mut doc = sample_manifest_json();
        doc["backup_keys"] = json!(vec![TEST_BACKUP_KEY; 5]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["next_key"] = json!("not-a-key");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // moved_to 带片段或带用户凭据拒收。
        for bad_moved in [
            "https://new.example.org/manifest.json#petalfall-key=abc",
            "https://user@new.example.org/manifest.json",
            "ftp://new.example.org/manifest.json",
        ] {
            let mut doc = sample_manifest_json();
            doc["moved_to"] = json!(bad_moved);
            assert!(matches!(
                parse_val(&doc),
                Err(SyncManifestError::Invalid(_))
            ));
        }

        // offline 取值不对拒收。
        let mut doc = sample_manifest_json();
        doc["offline"] = json!("forbid");
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));
    }

    #[test]
    fn rejects_invalid_file_rules() {
        // 根目录文件未显式写策略或写成 managed 拒收。
        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "options.txt",
            "sha256": hex64("11"),
            "size": 10
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "options.txt",
            "sha256": hex64("11"),
            "size": 10,
            "policy": "managed"
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // 不在白名单的顶层目录或根目录文件拒收；顶层目录单段拒收；根目录文件两段拒收。
        for bad_path in [
            "saves/world/level.dat",
            "mods",
            "options.txt/sub",
            "launcher.json",
            "Mods/a.jar",
        ] {
            let mut doc = sample_manifest_json();
            doc["files"] = json!([{
                "path": bad_path,
                "sha256": hex64("22"),
                "size": 10,
                "policy": "seed"
            }]);
            assert!(
                matches!(parse_val(&doc), Err(SyncManifestError::Invalid(_))),
                "{bad_path} 应被拒绝"
            );
        }

        // 后来才加进白名单的目录：清单没声明对应的能力就拒收，并说明缺哪一项。
        let mut doc = sample_manifest_json();
        doc["files"] = json!([{ "path": "tacz/pack.zip", "sha256": hex64("33"), "size": 10 }]);
        match parse_val(&doc) {
            Err(SyncManifestError::Invalid(message)) => {
                assert!(message.contains("tacz@1"), "{message}");
            }
            other => panic!("期望 Invalid，得到 {other:?}"),
        }

        // Mods/ 与 mods/（不区分大小写）重复拒收。
        let mut doc = sample_manifest_json();
        doc["files"] = json!([
            { "path": "mods/a.jar", "sha256": hex64("11"), "size": 10 },
            { "path": "Mods/a.jar", "sha256": hex64("22"), "size": 10 }
        ]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["files"] = json!([
            { "path": "mods/Foo.jar", "sha256": hex64("11"), "size": 10 },
            { "path": "mods/foo.jar", "sha256": hex64("22"), "size": 10 }
        ]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // group 指向不存在的组拒收。
        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("11"),
            "size": 10,
            "group": "missing"
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // downloads 主机不在表里、超 4 条、为空且无 files_base。
        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("11"),
            "size": 10,
            "downloads": ["https://evil.example.net/a.jar"]
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("11"),
            "size": 10,
            "downloads": [
                "https://cdn.modrinth.com/1",
                "https://cdn.modrinth.com/2",
                "https://cdn.modrinth.com/3",
                "https://cdn.modrinth.com/4",
                "https://cdn.modrinth.com/5"
            ]
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc.as_object_mut().unwrap().remove("files_base");
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("11"),
            "size": 10
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        // sha256 大写或长度不对、sha1 大写或长度不对、size 超上限。
        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("AA"),
            "size": 10
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("11"),
            "sha1": "A".repeat(40),
            "size": 10
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));

        let mut doc = sample_manifest_json();
        doc["files"] = json!([{
            "path": "mods/a.jar",
            "sha256": hex64("11"),
            "size": MAX_FILE_SIZE + 1
        }]);
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));
    }

    #[test]
    fn trusted_comment_and_open_signed_manifest_roundtrip_and_mismatch() {
        let pass = "sync-manifest-test-pass";
        let generated = generate_key(pass).unwrap();
        let manifest = parse_val(&sample_manifest_json()).unwrap();
        let bytes = write_sync_manifest(&manifest);

        let comment = trusted_comment_for(&manifest);
        assert_eq!(
            comment,
            "format:petalfall-sync\tpack:lotus-survival\tepoch:1\tserial:38"
        );

        let sig = sign_detached(&generated.secret, pass, &bytes, &comment).unwrap();
        let opened = open_signed_manifest(&bytes, &sig, &generated.public, &sample_url()).unwrap();
        assert_eq!(opened.manifest, manifest);
        assert_eq!(opened.bytes, bytes);
        assert_eq!(opened.signature, sig);
        assert_eq!(opened.signer, generated.public);

        // 附加未知可信注释键应被忽略并放行。
        let sig_extra = sign_detached(
            &generated.secret,
            pass,
            &bytes,
            &format!("{comment}\tpublisher:v2"),
        )
        .unwrap();
        assert!(open_signed_manifest(&bytes, &sig_extra, &generated.public, &sample_url()).is_ok());

        // 可信注释里的序号与清单不一致报 CommentMismatch。
        let wrong_serial = "format:petalfall-sync\tpack:lotus-survival\tepoch:1\tserial:39";
        let sig_mismatch = sign_detached(&generated.secret, pass, &bytes, wrong_serial).unwrap();
        assert!(matches!(
            open_signed_manifest(&bytes, &sig_mismatch, &generated.public, &sample_url()),
            Err(SyncManifestError::CommentMismatch(_))
        ));

        // 缺少必填可信注释键报 CommentMismatch。
        let missing_epoch = "format:petalfall-sync\tpack:lotus-survival\tserial:38";
        let sig_missing = sign_detached(&generated.secret, pass, &bytes, missing_epoch).unwrap();
        assert!(matches!(
            open_signed_manifest(&bytes, &sig_missing, &generated.public, &sample_url()),
            Err(SyncManifestError::CommentMismatch(_))
        ));
    }

    fn curseforge_file_json(path: &str, marker: Value) -> Value {
        let name = path.rsplit('/').next().unwrap();
        json!({
            "path": path,
            "sha256": hex64("5a5a"),
            "sha1": hex40("6b6b"),
            "size": 609239,
            "downloads": [format!("https://edge.forgecdn.net/files/6282/838/{name}")],
            "curseforge": marker
        })
    }

    fn manifest_with_curseforge_files() -> Value {
        let mut restricted = curseforge_file_json(
            "mods/UsefulSlime-neoforge-1.21-1.12.1.jar",
            json!({ "project": 417702, "file": 6282838, "restricted": true }),
        );
        restricted["group"] = json!("shaders");
        let mut doc = sample_manifest_json();
        doc["files"] = json!([
            restricted,
            curseforge_file_json(
                "mods/jei-1.21.1-neoforge.jar",
                json!({ "project": 238222, "file": 5101366, "future_key": 1 }),
            ),
            { "path": "mods/lotus-core-2.4.jar", "sha256": hex64("77ae"), "size": 88123 }
        ]);
        doc
    }

    #[test]
    fn parses_curseforge_marker_and_defaults_restricted_to_false() {
        let manifest = parse_val(&manifest_with_curseforge_files()).unwrap();
        assert_eq!(
            manifest.files[0].curseforge,
            Some(SyncCurseForgeRef {
                project: 417702,
                file: 6282838,
                restricted: true,
            })
        );
        assert_eq!(
            manifest.files[1].curseforge,
            Some(SyncCurseForgeRef {
                project: 238222,
                file: 5101366,
                restricted: false,
            })
        );
        assert_eq!(manifest.files[2].curseforge, None);
    }

    #[test]
    fn tacz_files_parse_once_the_capability_is_declared_and_roundtrip() {
        let mut doc = sample_manifest_json();
        doc["requires"] = json!(["sync@1", "tacz@1"]);
        doc["files"] = json!([
            {
                "path": "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip",
                "sha256": hex64("41"),
                "size": 57_346_569u64
            },
            {
                "path": "tacz/HareTactics_Pack_v1.1.0 (1).zip",
                "sha256": hex64("42"),
                "size": 11_376_300u64,
                "policy": "soft"
            },
            { "path": "tacz/unpacked/gunpack.meta.json", "sha256": hex64("43"), "size": 64 }
        ]);
        let manifest = parse_val(&doc).unwrap();
        assert_eq!(manifest.requires, vec!["sync@1", "tacz@1"]);
        assert_eq!(
            manifest
                .files
                .iter()
                .map(|file| (file.path.as_str(), file.policy))
                .collect::<Vec<_>>(),
            vec![
                (
                    "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip",
                    SyncPolicy::Managed
                ),
                ("tacz/HareTactics_Pack_v1.1.0 (1).zip", SyncPolicy::Soft),
                ("tacz/unpacked/gunpack.meta.json", SyncPolicy::Managed),
            ]
        );
        let reread = parse_sync_manifest(&write_sync_manifest(&manifest), &sample_url()).unwrap();
        assert_eq!(reread, manifest);

        // 大小写不同的目录名不在白名单里；只有一段的 tacz 不是文件路径。
        for bad_path in ["TaCZ/pack.zip", "tacz"] {
            doc["files"] = json!([{ "path": bad_path, "sha256": hex64("44"), "size": 10 }]);
            assert!(
                matches!(parse_val(&doc), Err(SyncManifestError::Invalid(_))),
                "{bad_path} 应被拒绝"
            );
        }

        // 声明了能力而没用到这个目录，不算错。
        let mut doc = sample_manifest_json();
        doc["requires"] = json!(["sync@1", "tacz@1"]);
        assert!(parse_val(&doc).is_ok());
    }

    #[test]
    fn required_capabilities_add_one_per_newer_directory_in_use() {
        let paths = |list: &[&str]| -> Vec<SafeRelativePath> {
            list.iter()
                .map(|path| SafeRelativePath::new((*path).to_owned()).unwrap())
                .collect()
        };
        assert_eq!(
            required_capabilities(&paths(&["mods/a.jar", "options.txt", "config/a.toml"])),
            vec!["sync@1"]
        );
        assert_eq!(
            required_capabilities(&paths(&["tacz/a.zip", "mods/a.jar", "tacz/b.zip"])),
            vec!["sync@1", "tacz@1"]
        );
        assert_eq!(required_capabilities(&paths(&[])), vec!["sync@1"]);
        // 每项列出的能力本版本都认识，不然发布工具写出的清单自己都读不回来。
        for (_, cap) in DIR_CAPABILITIES {
            assert!(SYNC_CAPABILITIES.contains(cap), "{cap}");
        }
        for (dir, _) in DIR_CAPABILITIES {
            assert!(SYNC_ROOT_DIRS.contains(dir), "{dir}");
        }
    }

    #[test]
    fn write_sync_manifest_roundtrips_curseforge_marker_and_omits_false_restricted() {
        let manifest = parse_val(&manifest_with_curseforge_files()).unwrap();
        let bytes = write_sync_manifest(&manifest);
        let reparsed = parse_sync_manifest(&bytes, &sample_url()).unwrap();
        assert_eq!(reparsed, manifest);

        let written: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            written["files"][0]["curseforge"],
            json!({ "project": 417702, "file": 6282838, "restricted": true })
        );
        assert_eq!(
            written["files"][1]["curseforge"],
            json!({ "project": 238222, "file": 5101366 })
        );
        assert!(written["files"][2].get("curseforge").is_none());

        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.find("\"group\"").unwrap() < text.find("\"curseforge\"").unwrap());
    }

    #[test]
    fn rejects_invalid_curseforge_marker() {
        for marker in [
            json!({ "project": 0, "file": 6282838 }),
            json!({ "project": 417702, "file": 0 }),
        ] {
            let mut doc = sample_manifest_json();
            doc["files"] = json!([curseforge_file_json("mods/a.jar", marker.clone())]);
            assert!(
                matches!(parse_val(&doc), Err(SyncManifestError::Invalid(_))),
                "{marker} 应被拒绝"
            );
        }

        // 清单带 files_base，排除「没有 downloads 也没有 files_base」那条规则的干扰。
        let mut file = curseforge_file_json(
            "mods/a.jar",
            json!({ "project": 417702, "file": 6282838, "restricted": true }),
        );
        file.as_object_mut().unwrap().remove("downloads");
        let mut doc = sample_manifest_json();
        doc["files"] = json!([file]);
        assert!(doc["files_base"].is_string());
        assert!(matches!(
            parse_val(&doc),
            Err(SyncManifestError::Invalid(_))
        ));
    }

    #[test]
    fn future_manifest_with_unknown_enums_and_capability_reports_unsupported_before_full_parse() {
        // 含未知能力与未来枚举值（新 policy / offline / loader.kind）及新字段结构时，
        // 必须在完整反序列化之前先报 Unsupported，而不能退化成 Invalid。
        let future_with_v1 = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1", "sync@2"],
            "pack": { "id": "lotus-survival", "name": "莲花生存" },
            "release": { "epoch": 1, "serial": 99 },
            "game": {
                "minecraft": "1.22.0",
                "loader": { "kind": "future_loader", "version": "1.0" }
            },
            "offline": "prompt_always",
            "files": [
                {
                    "path": "mods/future.jar",
                    "sha256": hex64("9f2c"),
                    "size": 123,
                    "policy": "merge_v2"
                }
            ]
        });
        match parse_val(&future_with_v1) {
            Err(SyncManifestError::Unsupported { capabilities }) => {
                assert_eq!(capabilities, vec!["sync@2"]);
            }
            other => panic!("期望 Unsupported([sync@2])，得到 {other:?}"),
        }

        // 仅声明未来能力且正文结构已不兼容当前版本时同样应先报 Unsupported。
        let future_only = json!({
            "format": "petalfall-sync",
            "requires": ["sync@2"],
            "files": "replaced-by-v2-object"
        });
        match parse_val(&future_only) {
            Err(SyncManifestError::Unsupported { capabilities }) => {
                assert_eq!(capabilities, vec!["sync@2"]);
            }
            other => panic!("期望 Unsupported([sync@2])，得到 {other:?}"),
        }
    }
}
