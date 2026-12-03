//! 维护者吊销列表与远程总开关：格式解析、实例匹配、版本区间开关判定与本机持久化。

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use petalfall_base::minisign::SignerKey;
use petalfall_modplatform::Platform;
use petalfall_release::order::compare_versions;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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

pub(crate) const REVOCATION_LIST_FILE: &str = "list.json";
pub(crate) const REVOCATION_SIG_FILE: &str = "list.json.sig";
pub(crate) const REVOCATION_FETCHED_FILE: &str = "fetched.json";

const SHA1_HEX_LEN: usize = 40;
const SHA512_HEX_LEN: usize = 128;
const FETCHED_META_MAX_BYTES: usize = 4096;

/// 解析后的吊销列表与远程开关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationList {
    pub serial: u64,
    pub issued_at: String,
    pub projects: Vec<RevokedProject>,
    pub versions: Vec<RevokedVersion>,
    pub hashes: Vec<RevokedHash>,
    pub signer_keys: Vec<SignerKey>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FetchedRecord {
    fetched_at_ms: u64,
}

/// 解析吊销列表 JSON 字节。
///
/// 顶层字段缺失或格式名不匹配时整份拒收；`entries` 中不认识的种类、缺少必需字段或格式错误的条目跳过并记警告；
/// 已认识种类中不认识的 `action` 按最严语义降级（工程/版本/文件按 `block`，开关按 `stop_apply`）。
pub fn parse_revocation_list(
    bytes: &[u8],
) -> std::result::Result<RevocationList, RevocationParseError> {
    if bytes.len() > REVOCATION_MAX_BYTES {
        return Err(RevocationParseError::TooLarge { size: bytes.len() });
    }
    let root: Value = serde_json::from_slice(bytes).map_err(RevocationParseError::NotJson)?;
    let Some(obj) = root.as_object() else {
        return Err(RevocationParseError::MissingField("format"));
    };
    let Some(format) = obj.get("format").and_then(Value::as_str) else {
        return Err(RevocationParseError::MissingField("format"));
    };
    if format != REVOCATION_FORMAT {
        return Err(RevocationParseError::WrongFormat {
            found: format.to_owned(),
        });
    }
    let Some(serial) = obj.get("serial").and_then(Value::as_u64).filter(|&n| n > 0) else {
        return Err(RevocationParseError::MissingField("serial"));
    };
    let Some(issued_at) = obj
        .get("issued_at")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
    else {
        return Err(RevocationParseError::MissingField("issued_at"));
    };
    let Some(raw_entries) = obj.get("entries").and_then(Value::as_array) else {
        return Err(RevocationParseError::MissingField("entries"));
    };

    let mut list = RevocationList {
        serial,
        issued_at,
        projects: Vec::new(),
        versions: Vec::new(),
        hashes: Vec::new(),
        signer_keys: Vec::new(),
        switches: Vec::new(),
    };

    for (index, raw) in raw_entries.iter().enumerate() {
        let Some(entry) = raw.as_object() else {
            tracing::warn!(index, "吊销列表条目不是对象，已跳过");
            continue;
        };
        let Some(kind) = entry.get("kind").and_then(Value::as_str) else {
            tracing::warn!(index, "吊销列表条目缺少 kind，已跳过");
            continue;
        };
        match kind {
            "project" => parse_project_entry(index, entry, &mut list.projects),
            "version" => parse_version_entry(index, entry, &mut list.versions),
            "file" => parse_file_entry(index, entry, &mut list.hashes),
            "signer_key" => parse_signer_key_entry(index, entry, &mut list.signer_keys),
            "switch" => parse_switch_entry(index, entry, &mut list.switches),
            other => {
                tracing::warn!(index, kind = other, "吊销列表包含不认识的条目种类，已跳过");
            }
        }
    }

    Ok(list)
}

fn parse_project_entry(index: usize, entry: &Map<String, Value>, out: &mut Vec<RevokedProject>) {
    let Some(action) = non_empty_str(entry.get("action")) else {
        tracing::warn!(index, kind = "project", "吊销条目缺少 action，已跳过");
        return;
    };
    if action != "block" {
        tracing::warn!(
            index,
            kind = "project",
            action,
            "吊销条目包含不认识的 action，按 block 处理"
        );
    }
    let Some(platform) = parse_platform(entry.get("platform")) else {
        tracing::warn!(
            index,
            kind = "project",
            "吊销条目缺少或包含不认识的平台名，已跳过"
        );
        return;
    };
    let Some(project_id) = non_empty_str(entry.get("project_id")) else {
        tracing::warn!(index, kind = "project", "吊销条目缺少 project_id，已跳过");
        return;
    };
    out.push(RevokedProject {
        platform,
        project_id: project_id.to_owned(),
    });
}

fn parse_version_entry(index: usize, entry: &Map<String, Value>, out: &mut Vec<RevokedVersion>) {
    let Some(action) = non_empty_str(entry.get("action")) else {
        tracing::warn!(index, kind = "version", "吊销条目缺少 action，已跳过");
        return;
    };
    if action != "block" {
        tracing::warn!(
            index,
            kind = "version",
            action,
            "吊销条目包含不认识的 action，按 block 处理"
        );
    }
    let Some(platform) = parse_platform(entry.get("platform")) else {
        tracing::warn!(
            index,
            kind = "version",
            "吊销条目缺少或包含不认识的平台名，已跳过"
        );
        return;
    };
    let Some(project_id) = non_empty_str(entry.get("project_id")) else {
        tracing::warn!(index, kind = "version", "吊销条目缺少 project_id，已跳过");
        return;
    };
    let Some(version_id) = non_empty_str(entry.get("version_id")) else {
        tracing::warn!(index, kind = "version", "吊销条目缺少 version_id，已跳过");
        return;
    };
    out.push(RevokedVersion {
        platform,
        project_id: project_id.to_owned(),
        version_id: version_id.to_owned(),
    });
}

fn parse_file_entry(index: usize, entry: &Map<String, Value>, out: &mut Vec<RevokedHash>) {
    let Some(action) = non_empty_str(entry.get("action")) else {
        tracing::warn!(index, kind = "file", "吊销条目缺少 action，已跳过");
        return;
    };
    if action != "block" {
        tracing::warn!(
            index,
            kind = "file",
            action,
            "吊销条目包含不认识的 action，按 block 处理"
        );
    }
    let Ok(sha1) = parse_hex_hash(entry.get("sha1"), SHA1_HEX_LEN) else {
        tracing::warn!(index, kind = "file", "吊销条目 sha1 格式不合法，已跳过");
        return;
    };
    let Ok(sha512) = parse_hex_hash(entry.get("sha512"), SHA512_HEX_LEN) else {
        tracing::warn!(index, kind = "file", "吊销条目 sha512 格式不合法，已跳过");
        return;
    };
    if sha1.is_none() && sha512.is_none() {
        tracing::warn!(index, kind = "file", "吊销条目缺少有效哈希，已跳过");
        return;
    }
    out.push(RevokedHash { sha1, sha512 });
}

fn parse_signer_key_entry(index: usize, entry: &Map<String, Value>, out: &mut Vec<SignerKey>) {
    let Some(action) = non_empty_str(entry.get("action")) else {
        tracing::warn!(index, kind = "signer_key", "吊销条目缺少 action，已跳过");
        return;
    };
    if action != "block" {
        tracing::warn!(
            index,
            kind = "signer_key",
            action,
            "吊销条目包含不认识的 action，按 block 处理"
        );
    }
    let Some(raw_key) = non_empty_str(entry.get("public_key")) else {
        tracing::warn!(
            index,
            kind = "signer_key",
            "吊销条目缺少 public_key，已跳过"
        );
        return;
    };
    match SignerKey::from_base64(raw_key) {
        Ok(key) => out.push(key),
        Err(err) => {
            tracing::warn!(
                index,
                kind = "signer_key",
                error = %err,
                "吊销条目 public_key 格式不合法，已跳过"
            );
        }
    }
}

fn parse_switch_entry(index: usize, entry: &Map<String, Value>, out: &mut Vec<KillSwitch>) {
    let Some(action) = non_empty_str(entry.get("action")) else {
        tracing::warn!(index, kind = "switch", "远程开关条目缺少 action，已跳过");
        return;
    };
    let level = match action {
        "stop_auto" => SwitchLevel::StopAuto,
        "stop_apply" => SwitchLevel::StopApply,
        "stop_source" => {
            let Some(platform) = parse_platform(entry.get("platform")) else {
                tracing::warn!(
                    index,
                    kind = "switch",
                    "stop_source 条目缺少或包含不认识的平台名，已跳过"
                );
                return;
            };
            SwitchLevel::StopSource(platform)
        }
        other => {
            tracing::warn!(
                index,
                kind = "switch",
                action = other,
                "远程开关包含不认识的 action，按 stop_apply 处理"
            );
            SwitchLevel::StopApply
        }
    };
    let from = parse_switch_bound(index, "from", entry.get("from"));
    let to = parse_switch_bound(index, "to", entry.get("to"));
    out.push(KillSwitch { level, from, to });
}

fn parse_platform(value: Option<&Value>) -> Option<Platform> {
    match value?.as_str()? {
        "modrinth" => Some(Platform::Modrinth),
        "curseforge" => Some(Platform::CurseForge),
        _ => None,
    }
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|s| !s.trim().is_empty())
}

fn parse_hex_hash(
    value: Option<&Value>,
    expected_len: usize,
) -> std::result::Result<Option<String>, ()> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw))
            if raw.len() == expected_len && raw.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok(Some(raw.to_ascii_lowercase()))
        }
        Some(_) => Err(()),
    }
}

fn parse_switch_bound(
    index: usize,
    field: &'static str,
    value: Option<&Value>,
) -> Option<semver::Version> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match semver::Version::parse(raw) {
            Ok(version) => Some(version),
            Err(err) => {
                tracing::warn!(
                    index,
                    field,
                    raw,
                    error = %err,
                    "远程开关版本边界无法解析，该侧按不设限处理"
                );
                None
            }
        },
        Some(_) => {
            tracing::warn!(index, field, "远程开关版本边界不是字符串，该侧按不设限处理");
            None
        }
    }
}

impl RevocationList {
    /// 按工程、版本、文件哈希的先后顺序检查实例是否命中吊销列表。
    pub fn match_instance(&self, facts: &InstancePackFacts<'_>) -> Option<RevocationHit> {
        if self
            .projects
            .iter()
            .any(|p| p.platform == facts.platform && p.project_id == facts.project_id)
        {
            return Some(RevocationHit::Project);
        }
        if let Some(version_id) = facts.version_id
            && self.versions.iter().any(|v| {
                v.platform == facts.platform
                    && v.project_id == facts.project_id
                    && v.version_id == version_id
            })
        {
            return Some(RevocationHit::Version);
        }
        for file in facts.files {
            if self.is_hash_revoked(file.sha1.as_deref(), file.sha512.as_deref()) {
                return Some(RevocationHit::File {
                    path: file.path.clone(),
                });
            }
        }
        None
    }

    /// 检查指定平台工程与版本是否被吊销（含工程级与版本级）。
    pub fn is_version_revoked(
        &self,
        platform: Platform,
        project_id: &str,
        version_id: &str,
    ) -> bool {
        self.projects
            .iter()
            .any(|p| p.platform == platform && p.project_id == project_id)
            || self.versions.iter().any(|v| {
                v.platform == platform && v.project_id == project_id && v.version_id == version_id
            })
    }

    /// 检查给定文件哈希是否命中文件级吊销条目（`sha1` 与 `sha512` 任一相等即命中，不区分大小写）。
    pub fn is_hash_revoked(&self, sha1: Option<&str>, sha512: Option<&str>) -> bool {
        self.hashes.iter().any(|entry| {
            let sha1_hit = matches!(
                (entry.sha1.as_deref(), sha1),
                (Some(expected), Some(actual)) if expected.eq_ignore_ascii_case(actual)
            );
            let sha512_hit = matches!(
                (entry.sha512.as_deref(), sha512),
                (Some(expected), Some(actual)) if expected.eq_ignore_ascii_case(actual)
            );
            sha1_hit || sha512_hit
        })
    }

    /// 检查服主签名公钥是否被吊销（按 32 字节公钥比较，不看密钥号）。
    pub fn is_signer_revoked(&self, key: &SignerKey) -> bool {
        self.signer_keys.iter().any(|revoked| revoked == key)
    }

    /// 计算对当前启动器版本生效的全部远程开关（区间两端闭区间，任一侧缺失均不设限）。
    pub fn switches_for(&self, launcher: &semver::Version) -> SwitchState {
        let mut state = SwitchState::default();
        for switch in &self.switches {
            let above_from = switch
                .from
                .as_ref()
                .is_none_or(|from| compare_versions(launcher, from) != Ordering::Less);
            let below_to = switch
                .to
                .as_ref()
                .is_none_or(|to| compare_versions(launcher, to) != Ordering::Greater);
            if !(above_from && below_to) {
                continue;
            }
            match switch.level {
                SwitchLevel::StopAuto => state.stop_auto = true,
                SwitchLevel::StopApply => state.stop_apply = true,
                SwitchLevel::StopSource(platform) => {
                    if !state.stopped_sources.contains(&platform) {
                        state.stopped_sources.push(platform);
                    }
                }
            }
        }
        state
    }
}

impl Petalfall {
    fn revocation_dir(&self) -> PathBuf {
        self.data_dir().join(REVOCATION_DIR)
    }

    /// 读取本机保存的吊销列表原始字节、签名与上次拉取时刻；缺失、超限或签名非 UTF-8 当作没有。
    pub async fn stored_revocations(&self) -> Result<Option<StoredRevocations>> {
        let dir = self.revocation_dir();
        let list_path = dir.join(REVOCATION_LIST_FILE);
        let sig_path = dir.join(REVOCATION_SIG_FILE);

        let Some(list) = read_bounded_file(&list_path, REVOCATION_MAX_BYTES).await? else {
            return Ok(None);
        };
        let Some(sig_bytes) = read_bounded_file(&sig_path, REVOCATION_SIGNATURE_MAX_BYTES).await?
        else {
            return Ok(None);
        };
        let Ok(signature) = String::from_utf8(sig_bytes) else {
            tracing::warn!(path = %sig_path.display(), "吊销列表签名不是合法 UTF-8，忽略本机缓存");
            return Ok(None);
        };

        let fetched_path = dir.join(REVOCATION_FETCHED_FILE);
        let fetched_at_ms = match read_bounded_file(&fetched_path, FETCHED_META_MAX_BYTES).await? {
            Some(bytes) => match serde_json::from_slice::<FetchedRecord>(&bytes) {
                Ok(record) => Some(record.fetched_at_ms),
                Err(err) => {
                    tracing::warn!(
                        path = %fetched_path.display(),
                        error = %err,
                        "解析吊销列表拉取时刻失败，忽略该时间戳"
                    );
                    None
                }
            },
            None => None,
        };

        Ok(Some(StoredRevocations {
            list,
            signature,
            fetched_at_ms,
        }))
    }

    /// 将验签通过的吊销列表原始字节、签名与拉取时刻原子落盘。
    pub async fn store_revocations(
        &self,
        list: &[u8],
        signature: &str,
        fetched_at_ms: u64,
    ) -> Result<()> {
        let dir = self.revocation_dir();
        let list_path = dir.join(REVOCATION_LIST_FILE);
        let sig_path = dir.join(REVOCATION_SIG_FILE);
        if list.len() > REVOCATION_MAX_BYTES {
            return Err(petalfall_base::Error::Io {
                path: list_path,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("吊销列表超过 {REVOCATION_MAX_BYTES} 字节上限"),
                ),
            }
            .into());
        }
        if signature.len() > REVOCATION_SIGNATURE_MAX_BYTES {
            return Err(petalfall_base::Error::Io {
                path: sig_path,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("吊销列表签名超过 {REVOCATION_SIGNATURE_MAX_BYTES} 字节上限"),
                ),
            }
            .into());
        }
        petalfall_base::fs::atomic_write(&list_path, list).await?;
        petalfall_base::fs::atomic_write(&sig_path, signature.as_bytes()).await?;
        self.touch_revocations(fetched_at_ms).await
    }

    /// 编号相同时仅刷新上次拉取时刻。
    pub async fn touch_revocations(&self, fetched_at_ms: u64) -> Result<()> {
        let path = self.revocation_dir().join(REVOCATION_FETCHED_FILE);
        let bytes = serde_json::to_vec_pretty(&FetchedRecord { fetched_at_ms })
            .map_err(CoreError::JsonSerialize)?;
        petalfall_base::fs::atomic_write(&path, &bytes).await?;
        Ok(())
    }
}

async fn read_bounded_file(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>> {
    let meta = match tokio::fs::metadata(path).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: path.to_owned(),
                source,
            }
            .into());
        }
    };
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        tracing::warn!(
            path = %path.display(),
            len = meta.len(),
            max_bytes,
            "吊销列表缓存文件类型不符或超过大小上限，忽略"
        );
        return Ok(None);
    }
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: path.to_owned(),
                source,
            }
            .into());
        }
    };
    if bytes.len() > max_bytes {
        tracing::warn!(
            path = %path.display(),
            len = bytes.len(),
            max_bytes,
            "吊销列表缓存文件读取后超过大小上限，忽略"
        );
        return Ok(None);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;

    const VALID_JSON: &[u8] = include_bytes!("../testdata/revocations/valid.json");
    const UNKNOWN_JSON: &[u8] =
        include_bytes!("../testdata/revocations/unknown-kind-and-action.json");
    const MALFORMED_JSON: &[u8] = include_bytes!("../testdata/revocations/malformed-entries.json");
    const BAD_FORMAT_JSON: &[u8] = include_bytes!("../testdata/revocations/bad-format.json");

    fn ver(text: &str) -> semver::Version {
        semver::Version::parse(text).unwrap()
    }

    fn facade(root: &Path) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("mc"),
        )
    }

    #[test]
    fn parses_valid_fixture_and_normalizes_hashes() {
        let list = parse_revocation_list(VALID_JSON).unwrap();
        assert_eq!(list.serial, 3);
        assert_eq!(list.issued_at, "2026-12-20T08:00:00Z");
        assert_eq!(
            list.projects,
            vec![RevokedProject {
                platform: Platform::Modrinth,
                project_id: "AANobbMI".into(),
            }]
        );
        assert_eq!(
            list.versions,
            vec![RevokedVersion {
                platform: Platform::CurseForge,
                project_id: "925200".into(),
                version_id: "5512345".into(),
            }]
        );
        assert_eq!(list.hashes.len(), 3);
        assert_eq!(
            list.hashes[0].sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(
            list.hashes[0].sha512.as_deref(),
            Some(
                "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
            )
        );
        assert_eq!(
            list.hashes[1],
            RevokedHash {
                sha1: Some("a".repeat(40)),
                sha512: None,
            }
        );
        assert_eq!(
            list.hashes[2],
            RevokedHash {
                sha1: None,
                sha512: Some("b".repeat(128)),
            }
        );
        assert_eq!(
            list.switches,
            vec![
                KillSwitch {
                    level: SwitchLevel::StopAuto,
                    from: Some(ver("1.0.0-beta.1")),
                    to: Some(ver("1.0.2")),
                },
                KillSwitch {
                    level: SwitchLevel::StopSource(Platform::CurseForge),
                    from: Some(ver("1.0.0")),
                    to: None,
                },
                KillSwitch {
                    level: SwitchLevel::StopApply,
                    from: None,
                    to: Some(ver("0.9.9")),
                },
            ]
        );
    }

    #[test]
    fn unknown_kind_is_skipped_and_unknown_actions_or_bounds_degrade_strictly() {
        let list = parse_revocation_list(UNKNOWN_JSON).unwrap();
        assert_eq!(list.serial, 4);
        assert_eq!(
            list.projects,
            vec![RevokedProject {
                platform: Platform::Modrinth,
                project_id: "ProjFuture".into(),
            }]
        );
        assert_eq!(
            list.versions,
            vec![RevokedVersion {
                platform: Platform::Modrinth,
                project_id: "ProjV".into(),
                version_id: "VerFuture".into(),
            }]
        );
        assert_eq!(
            list.hashes,
            vec![RevokedHash {
                sha1: Some("1".repeat(40)),
                sha512: None,
            }]
        );
        assert_eq!(
            list.switches,
            vec![
                KillSwitch {
                    level: SwitchLevel::StopApply,
                    from: None,
                    to: Some(ver("2.0.0")),
                },
                KillSwitch {
                    level: SwitchLevel::StopAuto,
                    from: Some(ver("1.0.0")),
                    to: None,
                },
            ]
        );
    }

    #[test]
    fn malformed_entries_are_skipped_without_rejecting_valid_ones() {
        let list = parse_revocation_list(MALFORMED_JSON).unwrap();
        assert_eq!(list.serial, 5);
        assert_eq!(
            list.projects,
            vec![RevokedProject {
                platform: Platform::CurseForge,
                project_id: "777777".into(),
            }]
        );
        assert!(list.versions.is_empty());
        assert!(list.hashes.is_empty());
        assert!(list.switches.is_empty());
    }

    #[test]
    fn top_level_errors_reject_the_whole_list() {
        let oversize = vec![b' '; REVOCATION_MAX_BYTES + 1];
        assert!(matches!(
            parse_revocation_list(&oversize),
            Err(RevocationParseError::TooLarge { size }) if size == REVOCATION_MAX_BYTES + 1
        ));
        assert!(matches!(
            parse_revocation_list(b"{not json"),
            Err(RevocationParseError::NotJson(_))
        ));
        assert!(matches!(
            parse_revocation_list(b"[]"),
            Err(RevocationParseError::MissingField("format"))
        ));
        assert!(matches!(
            parse_revocation_list(BAD_FORMAT_JSON),
            Err(RevocationParseError::WrongFormat { found }) if found == "some-other-format"
        ));
        assert!(matches!(
            parse_revocation_list(br#"{"format":"petalfall-revocations","serial":0,"issued_at":"2026-01-01T00:00:00Z","entries":[]}"#),
            Err(RevocationParseError::MissingField("serial"))
        ));
        assert!(matches!(
            parse_revocation_list(br#"{"format":"petalfall-revocations","serial":-1,"issued_at":"2026-01-01T00:00:00Z","entries":[]}"#),
            Err(RevocationParseError::MissingField("serial"))
        ));
        assert!(matches!(
            parse_revocation_list(
                br#"{"format":"petalfall-revocations","serial":1,"issued_at":"","entries":[]}"#
            ),
            Err(RevocationParseError::MissingField("issued_at"))
        ));
        assert!(matches!(
            parse_revocation_list(br#"{"format":"petalfall-revocations","serial":1,"issued_at":"2026-01-01T00:00:00Z","entries":{}}"#),
            Err(RevocationParseError::MissingField("entries"))
        ));
    }

    #[test]
    fn match_instance_prioritizes_project_then_version_then_file() {
        let list = parse_revocation_list(VALID_JSON).unwrap();
        let bad_file = LedgerFileHash {
            path: "mods/bad.jar".into(),
            sha1: Some("A".repeat(40)),
            sha512: None,
        };
        let bad_sha512_file = LedgerFileHash {
            path: "mods/bad512.jar".into(),
            sha1: None,
            sha512: Some("B".repeat(128)),
        };

        // 工程级与文件级同时命中时，先报工程级。
        let project_hit = list.match_instance(&InstancePackFacts {
            platform: Platform::Modrinth,
            project_id: "AANobbMI",
            version_id: Some("any"),
            files: std::slice::from_ref(&bad_file),
        });
        assert_eq!(project_hit, Some(RevocationHit::Project));

        // 版本级与文件级同时命中时，先报版本级。
        let version_hit = list.match_instance(&InstancePackFacts {
            platform: Platform::CurseForge,
            project_id: "925200",
            version_id: Some("5512345"),
            files: std::slice::from_ref(&bad_file),
        });
        assert_eq!(version_hit, Some(RevocationHit::Version));

        // 仅文件级命中（sha1 / sha512 不分大小写）。
        let file_hit = list.match_instance(&InstancePackFacts {
            platform: Platform::CurseForge,
            project_id: "925200",
            version_id: Some("9999999"),
            files: &[bad_file],
        });
        assert_eq!(
            file_hit,
            Some(RevocationHit::File {
                path: "mods/bad.jar".into(),
            })
        );

        let file_sha512_hit = list.match_instance(&InstancePackFacts {
            platform: Platform::Modrinth,
            project_id: "SafeProj",
            version_id: None,
            files: &[bad_sha512_file],
        });
        assert_eq!(
            file_sha512_hit,
            Some(RevocationHit::File {
                path: "mods/bad512.jar".into(),
            })
        );

        // 全部不命中。
        assert_eq!(
            list.match_instance(&InstancePackFacts {
                platform: Platform::Modrinth,
                project_id: "SafeProj",
                version_id: Some("v1"),
                files: &[LedgerFileHash {
                    path: "mods/ok.jar".into(),
                    sha1: Some("f".repeat(40)),
                    sha512: Some("e".repeat(128)),
                }],
            }),
            None
        );

        // is_version_revoked 与 is_hash_revoked 辅助接口。
        assert!(list.is_version_revoked(Platform::Modrinth, "AANobbMI", "any"));
        assert!(list.is_version_revoked(Platform::CurseForge, "925200", "5512345"));
        assert!(!list.is_version_revoked(Platform::CurseForge, "925200", "5512346"));
        assert!(list.is_hash_revoked(Some(&"A".repeat(40)), None));
        assert!(list.is_hash_revoked(None, Some(&"B".repeat(128))));
        assert!(!list.is_hash_revoked(None, None));
    }

    #[test]
    fn switches_use_inclusive_semver_order_and_ignore_build_metadata() {
        let list = parse_revocation_list(VALID_JSON).unwrap();

        // 0.9.9 命中 stop_apply（上界含 0.9.9），不命中 stop_auto。
        assert_eq!(
            list.switches_for(&ver("0.9.9")),
            SwitchState {
                stop_auto: false,
                stop_apply: true,
                stopped_sources: Vec::new(),
            }
        );

        // 1.0.0-beta.1+meta 命中 stop_auto（下界含 1.0.0-beta.1，忽略构建元数据）。
        assert_eq!(
            list.switches_for(&ver("1.0.0-beta.1+abc")),
            SwitchState {
                stop_auto: true,
                stop_apply: false,
                stopped_sources: Vec::new(),
            }
        );

        // 1.0.0-dev.5 在 beta.1 与 1.0.0 之间：命中 stop_auto，未到 stop_source(1.0.0)。
        assert_eq!(
            list.switches_for(&ver("1.0.0-dev.5")),
            SwitchState {
                stop_auto: true,
                stop_apply: false,
                stopped_sources: Vec::new(),
            }
        );

        // 1.0.2 同时命中 stop_auto（上界含 1.0.2）与 stop_source(curseforge)。
        assert_eq!(
            list.switches_for(&ver("1.0.2")),
            SwitchState {
                stop_auto: true,
                stop_apply: false,
                stopped_sources: vec![Platform::CurseForge],
            }
        );

        // 1.0.3 离开 stop_auto，仍命中无上界的 stop_source(curseforge)。
        assert_eq!(
            list.switches_for(&ver("1.0.3")),
            SwitchState {
                stop_auto: false,
                stop_apply: false,
                stopped_sources: vec![Platform::CurseForge],
            }
        );
    }

    #[tokio::test]
    async fn store_touch_and_load_preserve_raw_bytes_and_ignore_oversize() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path());

        assert_eq!(petalfall.stored_revocations().await.unwrap(), None);

        let raw_list = b"{\n  \"format\": \"petalfall-revocations\", \"serial\": 1, \"issued_at\": \"2026-12-20T00:00:00Z\", \"entries\": []\n}\n";
        let sig = "dW50cnVzdGVkIGNvbW1lbnQ6IGZha2U=";
        petalfall
            .store_revocations(raw_list, sig, 1_767_225_600_000)
            .await
            .unwrap();

        let stored = petalfall.stored_revocations().await.unwrap().unwrap();
        assert_eq!(stored.list, raw_list);
        assert_eq!(stored.signature, sig);
        assert_eq!(stored.fetched_at_ms, Some(1_767_225_600_000));

        // touch 只更新拉取时刻，不改变原始正文与签名。
        petalfall
            .touch_revocations(1_767_312_000_000)
            .await
            .unwrap();
        let touched = petalfall.stored_revocations().await.unwrap().unwrap();
        assert_eq!(touched.list, raw_list);
        assert_eq!(touched.signature, sig);
        assert_eq!(touched.fetched_at_ms, Some(1_767_312_000_000));

        // fetched.json 损坏时仍保留已签名列表，时间戳退回 None。
        let dir = tmp.path().join("data").join(REVOCATION_DIR);
        tokio::fs::write(dir.join(REVOCATION_FETCHED_FILE), b"{broken")
            .await
            .unwrap();
        let without_ts = petalfall.stored_revocations().await.unwrap().unwrap();
        assert_eq!(without_ts.list, raw_list);
        assert_eq!(without_ts.fetched_at_ms, None);

        // 签名文件非 UTF-8 时视为没有缓存。
        tokio::fs::write(dir.join(REVOCATION_SIG_FILE), [0xff, 0xfe])
            .await
            .unwrap();
        assert_eq!(petalfall.stored_revocations().await.unwrap(), None);

        // 恢复签名并写超限正文：大小超限当作没有。
        tokio::fs::write(dir.join(REVOCATION_SIG_FILE), sig)
            .await
            .unwrap();
        tokio::fs::write(
            dir.join(REVOCATION_LIST_FILE),
            vec![b'a'; REVOCATION_MAX_BYTES + 1],
        )
        .await
        .unwrap();
        assert_eq!(petalfall.stored_revocations().await.unwrap(), None);

        // store_revocations 拒绝写入超限内容。
        assert!(
            petalfall
                .store_revocations(&vec![b'a'; REVOCATION_MAX_BYTES + 1], sig, 1)
                .await
                .is_err()
        );
        assert!(
            petalfall
                .store_revocations(raw_list, &"x".repeat(REVOCATION_SIGNATURE_MAX_BYTES + 1), 1)
                .await
                .is_err()
        );
    }

    #[test]
    fn parses_signer_key_entries_and_matches_by_public_key_bytes() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;

        let revoked_b64 = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let revoked_key = SignerKey::from_base64(revoked_b64).unwrap();
        // 相同 32 字节公钥但不同 8 字节密钥号：仍应视为同一把签名密钥并命中吊销。
        let mut altered = STANDARD.decode(revoked_b64).unwrap();
        altered[2] ^= 0xff;
        let same_pubkey_diff_id = SignerKey::from_base64(&STANDARD.encode(&altered)).unwrap();
        assert_ne!(revoked_key.key_id_hex(), same_pubkey_diff_id.key_id_hex());

        let other_key = petalfall_base::minisign::generate_key("other")
            .unwrap()
            .public;
        let payload = serde_json::json!({
            "format": "petalfall-revocations",
            "serial": 9,
            "issued_at": "2026-12-20T00:00:00Z",
            "entries": [
                {
                    "kind": "signer_key",
                    "public_key": revoked_b64,
                    "action": "block"
                },
                {
                    "kind": "signer_key",
                    "public_key": other_key.as_base64(),
                    "action": "future_stricter_action"
                },
                {
                    "kind": "signer_key",
                    "public_key": "not-a-valid-key",
                    "action": "block"
                },
                {
                    "kind": "signer_key",
                    "public_key": revoked_b64
                },
                {
                    "kind": "signer_key",
                    "action": "block"
                }
            ]
        });

        let list = parse_revocation_list(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert_eq!(list.signer_keys.len(), 2);
        assert!(list.is_signer_revoked(&revoked_key));
        assert!(list.is_signer_revoked(&same_pubkey_diff_id));
        assert!(list.is_signer_revoked(&other_key));

        let innocent = petalfall_base::minisign::generate_key("innocent")
            .unwrap()
            .public;
        assert!(!list.is_signer_revoked(&innocent));
    }
}
