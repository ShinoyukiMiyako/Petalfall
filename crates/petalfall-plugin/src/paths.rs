//! 插件系统在数据目录下的落点，根为 `<数据目录>/plugins`。各模块只经这里拼路径。
//!
//! 插件 id 与版本号只收校验过的类型（[`PluginId`]、[`semver::Version`]）：它们直接成为目录名，
//! 手改过的登记表里的 `..` 之类走不到这里。

use std::path::{Path, PathBuf};

use crate::manifest::PluginId;
use crate::registry::REGISTRY_RELATIVE_PATH;

/// 相对数据目录。
const ROOT: &str = "plugins";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPaths {
    data_dir: PathBuf,
    root: PathBuf,
}

impl PluginPaths {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
            root: data_dir.join(ROOT),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `plugins.json`。
    pub fn registry(&self) -> PathBuf {
        self.data_dir.join(REGISTRY_RELATIVE_PATH)
    }

    /// `packages/<id>/<version>/`：解开的包，只留当前与上一版。
    pub fn package_dir(&self, id: &PluginId, version: &semver::Version) -> PathBuf {
        self.root
            .join("packages")
            .join(id.as_str())
            .join(version.to_string())
    }

    /// `icons/<id>/<version>.png`：安装时重编码的规范 PNG。
    pub fn icon(&self, id: &PluginId, version: &semver::Version) -> PathBuf {
        self.root
            .join("icons")
            .join(id.as_str())
            .join(format!("{version}.png"))
    }

    /// `data/<id>/storage.json`：全局键值。
    pub fn storage(&self, id: &PluginId) -> PathBuf {
        self.root
            .join("data")
            .join(id.as_str())
            .join("storage.json")
    }

    /// `logs/<id>.log`：单份写到 512 KiB 改名 `<id>.log.1`（替换上一份）再写新的，两份合计不超过 1 MiB。
    pub fn log(&self, id: &PluginId) -> PathBuf {
        self.root.join("logs").join(format!("{}.log", id.as_str()))
    }

    /// `cache/index.json`。
    pub fn index_cache(&self) -> PathBuf {
        self.root.join("cache").join("index.json")
    }

    /// `cache/index.json.minisig`。
    pub fn index_cache_sig(&self) -> PathBuf {
        self.root.join("cache").join("index.json.minisig")
    }

    /// `cache/shapes.json`：面板形状缓存，派生数据。
    pub fn shapes(&self) -> PathBuf {
        self.root.join("cache").join("shapes.json")
    }

    /// `staging/`：预览暂存，启动时与每次新预览前清掉超过 10 分钟的。
    pub fn staging(&self) -> PathBuf {
        self.root.join("staging")
    }

    /// `<store_dir>/<id>.json`：插件在某个实例上的私有键值，`store_dir` 取自 `LauncherServices::instance_store_dir`。
    pub fn instance_store_file(store_dir: &Path, id: &PluginId) -> PathBuf {
        store_dir.join(format!("{}.json", id.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_location_sits_under_the_plugins_directory() {
        let data = Path::new("D:/Data/Petalfall");
        let paths = PluginPaths::new(data);
        let id = PluginId::parse("org.example.notice-board").unwrap();
        let version = semver::Version::parse("1.4.0").unwrap();
        let root = data.join("plugins");

        assert_eq!(paths.root(), root);
        assert_eq!(paths.registry(), root.join("plugins.json"));
        assert_eq!(
            paths.package_dir(&id, &version),
            root.join("packages/org.example.notice-board/1.4.0")
        );
        assert_eq!(
            paths.icon(&id, &version),
            root.join("icons/org.example.notice-board/1.4.0.png")
        );
        assert_eq!(
            paths.storage(&id),
            root.join("data/org.example.notice-board/storage.json")
        );
        assert_eq!(
            paths.log(&id),
            root.join("logs/org.example.notice-board.log")
        );
        assert_eq!(paths.index_cache(), root.join("cache/index.json"));
        assert_eq!(
            paths.index_cache_sig(),
            root.join("cache/index.json.minisig")
        );
        assert_eq!(paths.shapes(), root.join("cache/shapes.json"));
        assert_eq!(paths.staging(), root.join("staging"));
        assert_eq!(
            PluginPaths::instance_store_file(Path::new("D:/mc/versions/a/.petalfall/plugins"), &id),
            Path::new("D:/mc/versions/a/.petalfall/plugins/org.example.notice-board.json")
        );
    }
}
