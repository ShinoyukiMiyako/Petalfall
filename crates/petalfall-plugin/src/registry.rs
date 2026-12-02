//! 插件登记表 `plugins/plugins.json`：装了哪些插件、启用与否、用户授予了什么。
//!
//! 表自带格式版本，未知键原样保留、枚举一律存字符串，所以新版本加的字段与取值经旧版本读写一遍不会丢。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 相对数据目录。
pub const REGISTRY_RELATIVE_PATH: &str = "plugins/plugins.json";
/// 自带的格式版本，值为 1 且永不升；只加可选字段。
pub const REGISTRY_VERSION: u64 = 1;

/// 插件登记表。未知键原样保留；里面的枚举一律存字符串，不认识的取值原样写回。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub registry_version: u64,
    #[serde(default)]
    pub plugins: BTreeMap<String, RegistryEntry>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub version: String,
    pub enabled: bool,
    /// index、sideload、dev_folder；存字符串。
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher_key: Option<String>,
    #[serde(default)]
    pub granted: Vec<GrantRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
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

impl Registry {
    pub fn empty() -> Self {
        Self {
            registry_version: REGISTRY_VERSION,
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
