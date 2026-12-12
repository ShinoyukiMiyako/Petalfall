//! 插件登记表 `plugins/plugins.json`：装了哪些插件、启用与否、用户授予了什么。
//!
//! 表自带格式版本，未知键原样保留、枚举一律存字符串，所以新版本加的字段与取值经旧版本读写一遍不会丢。
//! 新加的字段一律可缺省，取默认值时不写出：没用到新字段的表与加字段之前的写法逐字相同。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::permission::{Grants, HostPattern, PermissionKind};

/// 相对数据目录。
pub const REGISTRY_RELATIVE_PATH: &str = "plugins/plugins.json";
/// 自带的格式版本，值为 1 且永不升；只加可选字段。
pub const REGISTRY_VERSION: u64 = 1;
/// 读不出的登记表改名留存用的后缀前缀，后面接本地时间 `YYYYMMDD-HHMMSS`，与 `config.json.broken-` 同一写法。
pub const BROKEN_SUFFIX: &str = ".broken-";

/// 插件登记表。未知键原样保留；里面的枚举一律存字符串，不认识的取值原样写回。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub registry_version: u64,
    /// 用户在「插件」分区里开了插件系统。关着时不激活、不联网。
    #[serde(default, skip_serializing_if = "is_false")]
    pub system_enabled: bool,
    /// 开发者模式：允许旁加载 `.pfplugin` 与未打包的文件夹。
    #[serde(default, skip_serializing_if = "is_false")]
    pub developer_mode: bool,
    #[serde(default)]
    pub plugins: BTreeMap<String, RegistryEntry>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub version: String,
    pub enabled: bool,
    /// [`source`] 里的取值；不认识的取值读到时按停用处理、原样写回。
    pub source: String,
    /// 固定的发布者公钥（minisign 公钥的 base64 行）；文件夹来源与未签名包为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher_key: Option<String>,
    /// 已授予的权限。不认识的 kind 不算授予、原样写回。
    #[serde(default)]
    pub granted: Vec<GrantRecord>,
    /// [`disabled`] 里的取值；None 表示没有被宿主停用（用户自己关掉看 `enabled`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    /// 来源为 [`source::FOLDER`] 时的文件夹绝对路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// 当前版本包的 sha256（十六进制小写）；文件夹来源为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_sha256: Option<String>,
    /// 5 分钟内的崩溃时刻（Unix 毫秒）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crashes: Vec<u64>,
    /// 清单声明的设置项的取值；没有的取清单默认值。
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update: Option<PendingUpdate>,
    /// 安装时刻（Unix 毫秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// 下载好、等用户确认新增权限的新版本（包已解在 packages/<id>/<version>/ 下）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub version: String,
    pub package_sha256: String,
    /// 相对已授予集合新增的权限：network、open_url 只列新增的主机。
    pub added: Vec<GrantRecord>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// [`RegistryEntry::source`] 的取值。
pub mod source {
    /// 从插件索引安装。
    pub const INDEX: &str = "index";
    /// 开发者模式下旁加载的 `.pfplugin` 包（签名的照样验签、固定发布者）。
    pub const PACKAGE: &str = "package";
    /// 开发者模式下加载的未打包文件夹，不验签。
    pub const FOLDER: &str = "folder";
}

/// [`RegistryEntry::disabled_reason`] 的取值。
pub mod disabled {
    /// 5 分钟内崩溃 3 次。用户可以重新启用。
    pub const CRASHED: &str = "crashed";
    /// 吊销列表标为恶意：不可重新启用。
    pub const REVOKED_MALICIOUS: &str = "revoked_malicious";
    /// 吊销列表标为有缺陷：用户可以自担风险重新启用。
    pub const REVOKED_DEFECT: &str = "revoked_defect";
    /// 要求的接口级别高于本机，或用了本构建不认的实验接口。
    pub const NEEDS_NEWER_LAUNCHER: &str = "needs_newer_launcher";
    /// 文件夹来源而开发者模式已关。
    pub const DEVELOPER_MODE_OFF: &str = "developer_mode_off";
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrantRecord {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("无法读写插件登记表 {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("插件登记表 {path} 无法解析：{reason}")]
    Malformed { path: PathBuf, reason: String },
    #[error("插件登记表 {path} 的格式版本 {found} 不受支持")]
    UnsupportedVersion { path: PathBuf, found: u64 },
    #[error("无法写入插件登记表")]
    Write(#[from] petalfall_base::Error),
}

/// 格式版本先于完整结构单独读：别的版本的表形状可以不同，直接按这一版的结构解析会报出误导人的字段错误。
#[derive(Deserialize)]
struct VersionProbe {
    registry_version: u64,
}

fn malformed(path: &Path, err: &serde_json::Error) -> RegistryError {
    RegistryError::Malformed {
        path: path.to_owned(),
        reason: err.to_string(),
    }
}

impl GrantRecord {
    pub fn new(kind: PermissionKind, hosts: &[HostPattern]) -> Self {
        Self {
            kind: kind.as_str().to_owned(),
            hosts: hosts.iter().map(host_text).collect(),
            extra: Map::new(),
        }
    }
}

/// 主机模式在清单与登记表里的写法：精确主机原样，后缀加回「*.」。
pub fn host_text(pattern: &HostPattern) -> String {
    match pattern {
        HostPattern::Exact(host) => host.clone(),
        HostPattern::Suffix(suffix) => format!("*.{suffix}"),
    }
}

/// 登记表里的授权换成运行时判定用的 [`Grants`]。不认识的 kind 与解析不了的主机不算授予：
/// 它们是更新的版本写下的，这一版不知道该放行什么。
pub fn grants_from_records(records: &[GrantRecord]) -> Grants {
    let mut grants = Grants::default();
    for record in records {
        let Some(kind) = PermissionKind::parse(&record.kind) else {
            continue;
        };
        let hosts = || {
            record
                .hosts
                .iter()
                .filter_map(|host| HostPattern::parse(host).ok())
        };
        match kind {
            PermissionKind::Network => grants.network.extend(hosts()),
            PermissionKind::OpenUrl => grants.open_url.extend(hosts()),
            PermissionKind::InstancesRead => grants.instances_read = true,
            PermissionKind::Notify => grants.notify = true,
        }
    }
    grants
}

/// [`load_or_recover`] 的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub registry: Registry,
    /// 原有的表读不出来，已改名留存，这次按空表继续。
    pub recovered: bool,
}

/// 启动时读登记表：不存在给空表；不是合法 JSON、类型不对或格式版本不是 1 时改名为
/// `plugins.json.broken-<本地时间>` 留作现场，按空表继续。读文件本身失败、改名失败仍然报错：
/// 这时继续的话，下一次保存会把用户的文件覆盖掉。同步读，理由同 [`Registry::load`]。
pub fn load_or_recover(data_dir: &Path) -> Result<Loaded, RegistryError> {
    let error = match Registry::load(data_dir) {
        Ok(registry) => {
            return Ok(Loaded {
                registry,
                recovered: false,
            });
        }
        Err(err @ (RegistryError::Malformed { .. } | RegistryError::UnsupportedVersion { .. })) => {
            err
        }
        Err(other) => return Err(other),
    };
    let path = data_dir.join(REGISTRY_RELATIVE_PATH);
    let preserved = preserve_broken(&path)?;
    tracing::error!(
        path = %path.display(),
        preserved = %preserved.display(),
        error = %error,
        "插件登记表读不出来，已改名留存，按空表继续"
    );
    Ok(Loaded {
        registry: Registry::empty(),
        recovered: true,
    })
}

/// 改名到同目录下一个还没被占用的留存名，返回新路径。
fn preserve_broken(path: &Path) -> Result<PathBuf, RegistryError> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let base = format!("{}{BROKEN_SUFFIX}{stamp}", path.display());
    let mut candidate = PathBuf::from(&base);
    let mut attempt = 1u32;
    // 同一秒里再坏一次（极少见）也不能覆盖上一份留存。
    while candidate.try_exists().map_err(|source| RegistryError::Io {
        path: candidate.clone(),
        source,
    })? {
        attempt += 1;
        candidate = PathBuf::from(format!("{base}-{attempt}"));
    }
    std::fs::rename(path, &candidate).map_err(|source| RegistryError::Io {
        path: path.to_owned(),
        source,
    })?;
    Ok(candidate)
}

impl Registry {
    pub fn empty() -> Self {
        Self {
            registry_version: REGISTRY_VERSION,
            system_enabled: false,
            developer_mode: false,
            plugins: BTreeMap::new(),
            extra: Map::new(),
        }
    }

    /// 同步读：启动时只做这一件事。文件不存在返回空表，不建文件。
    pub fn load(data_dir: &Path) -> Result<Self, RegistryError> {
        let path = data_dir.join(REGISTRY_RELATIVE_PATH);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            // 从没装过插件。不在这里建文件：只读一次的启动路径不该有写盘的副作用，第一次 save 时自然会建。
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::empty()),
            Err(source) => return Err(RegistryError::Io { path, source }),
        };
        let probe: VersionProbe =
            serde_json::from_slice(&bytes).map_err(|err| malformed(&path, &err))?;
        if probe.registry_version != REGISTRY_VERSION {
            return Err(RegistryError::UnsupportedVersion {
                path,
                found: probe.registry_version,
            });
        }
        serde_json::from_slice(&bytes).map_err(|err| malformed(&path, &err))
    }

    /// 经 petalfall_base::fs::atomic_write 写回，保留未知键。
    pub async fn save(&self, data_dir: &Path) -> Result<(), RegistryError> {
        // 键全是字符串、值全是 JSON 值，序列化不会失败。
        let bytes = serde_json::to_vec_pretty(self).expect("插件登记表总能序列化成 JSON");
        // atomic_write 会按需建 plugins 目录。
        petalfall_base::fs::atomic_write(data_dir.join(REGISTRY_RELATIVE_PATH), &bytes).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_registry(data_dir: &Path, bytes: &[u8]) -> PathBuf {
        let path = data_dir.join(REGISTRY_RELATIVE_PATH);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn broken_or_other_version_registry_is_preserved_and_replaced_by_an_empty_one() {
        for bytes in [
            b"{ not json".as_slice(),
            br#"{"registry_version": 2, "plugins": {}}"#.as_slice(),
            br#"{"registry_version": 1, "system_enabled": "yes"}"#.as_slice(),
        ] {
            let data = tempfile::tempdir().unwrap();
            let path = write_registry(data.path(), bytes);

            let loaded = load_or_recover(data.path()).unwrap();

            assert!(loaded.recovered);
            assert_eq!(loaded.registry, Registry::empty());
            assert!(!path.exists());
            let names = file_names(path.parent().unwrap());
            assert_eq!(names.len(), 1, "{names:?}");
            let stamp = names[0]
                .strip_prefix("plugins.json.broken-")
                .unwrap_or_else(|| panic!("留存名不对：{}", names[0]));
            assert_eq!(stamp.len(), "YYYYMMDD-HHMMSS".len(), "{stamp}");
            assert_eq!(
                std::fs::read(path.parent().unwrap().join(&names[0])).unwrap(),
                bytes
            );
        }
    }

    #[test]
    fn preserving_twice_in_the_same_second_keeps_both() {
        let data = tempfile::tempdir().unwrap();
        let path = write_registry(data.path(), b"[]");
        let first = preserve_broken(&path).unwrap();
        write_registry(data.path(), b"{}");
        let second = preserve_broken(&path).unwrap();

        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"[]");
        assert_eq!(std::fs::read(&second).unwrap(), b"{}");
    }

    #[test]
    fn missing_or_valid_registry_is_not_recovered() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(
            load_or_recover(data.path()).unwrap(),
            Loaded {
                registry: Registry::empty(),
                recovered: false
            }
        );
        write_registry(
            data.path(),
            br#"{"registry_version": 1, "system_enabled": true, "plugins": {}}"#,
        );
        let loaded = load_or_recover(data.path()).unwrap();
        assert!(!loaded.recovered);
        assert!(loaded.registry.system_enabled);
    }

    #[test]
    fn unknown_kinds_and_unparsable_hosts_are_not_granted() {
        let record = |kind: &str, hosts: &[&str]| GrantRecord {
            kind: kind.to_owned(),
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
            extra: Map::new(),
        };
        let grants = grants_from_records(&[
            record(
                "network",
                &["api.example.org", "*.cdn.example.org", "127.0.0.1"],
            ),
            record("clipboard.read", &[]),
            record("notify", &[]),
        ]);
        assert_eq!(
            grants,
            Grants {
                network: vec![
                    HostPattern::Exact("api.example.org".into()),
                    HostPattern::Suffix("cdn.example.org".into()),
                ],
                open_url: vec![],
                instances_read: false,
                notify: true,
            }
        );
        assert_eq!(
            GrantRecord::new(PermissionKind::Network, &grants.network).hosts,
            ["api.example.org", "*.cdn.example.org"]
        );
    }
}
