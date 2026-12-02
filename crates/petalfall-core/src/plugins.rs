//! 门面给插件系统的几样东西：插件可见的实例概况与插件在实例里的私有键值目录。
//!
//! 只交 id、版本、加载器与 Mod 的公开信息；路径、账户、设置与启动参数一概不交（见插件权限模型的「永远不给」）。
//! 实例私有键值目录只交给插件系统自己读写，插件拿不到它。

use std::path::PathBuf;

use petalfall_instance::PETALFALL_META_DIR;
use petalfall_modplatform::Platform;
use petalfall_version::LoaderInfo;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::instances::{InstanceSummary, InstanceVersion};
use crate::mods::InstanceMod;
use crate::plugin;
use crate::{InstanceError, LoaderKind};

/// 编译时是否为官方构建（流水线设了 PETALFALL_OFFICIAL_BUILD）。
pub const OFFICIAL_BUILD: bool = option_env!("PETALFALL_OFFICIAL_BUILD").is_some();

/// 实例元数据目录下放插件私有键值的子目录。
const PLUGIN_STORE_DIR: &str = "plugins";

impl Petalfall {
    /// 插件可见的实例概况：取 list_instances，只留 id、InstanceVersion::Ready 的游戏版本与加载器；
    /// 版本 JSON 坏了的给 None 与 Unknown。
    pub async fn plugin_instances(&self) -> Result<Vec<plugin::InstanceInfo>> {
        Ok(self
            .list_instances()
            .await?
            .iter()
            .map(instance_info)
            .collect())
    }

    /// 概况加 list_mods 的结果（文件名、是否启用、元数据里的名称与版本、平台来源）；实例不存在为 None。
    pub async fn plugin_instance_detail(&self, id: &str) -> Result<Option<plugin::InstanceDetail>> {
        let instances = self.list_instances().await?;
        let Some(summary) = instances.iter().find(|summary| summary.id == id) else {
            return Ok(None);
        };
        let mods = self.list_mods(id).await?;
        Ok(Some(plugin::InstanceDetail {
            info: instance_info(summary),
            mods: mods.iter().map(mod_info).collect(),
        }))
    }

    /// 返回已存在实例的 `(实例根目录, 插件私有键值目录)`；id 不合法或实例不存在为 None。
    pub async fn plugin_instance_store_paths(
        &self,
        id: &str,
    ) -> Result<Option<(PathBuf, PathBuf)>> {
        match self.existing_instance_dir(id).await {
            Ok(root) => {
                let store = root.join(PETALFALL_META_DIR).join(PLUGIN_STORE_DIR);
                Ok(Some((root, store)))
            }
            Err(CoreError::Instance(InstanceError::InvalidId { .. }))
            | Err(CoreError::VersionNotInstalled { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }

    /// existing_instance_dir(id)/PETALFALL_META_DIR/plugins；id 不合法或实例不存在为 None。
    pub async fn plugin_instance_store_dir(&self, id: &str) -> Result<Option<PathBuf>> {
        Ok(self
            .plugin_instance_store_paths(id)
            .await?
            .map(|(_, store)| store))
    }
}

fn instance_info(summary: &InstanceSummary) -> plugin::InstanceInfo {
    let (game_version, loader, loader_version) = match &summary.version {
        InstanceVersion::Ready(ready) => match primary_loader(&ready.loaders) {
            Some((kind, version)) => (ready.mc_version.clone(), kind, version),
            None if ready.loaders.is_empty() => {
                (ready.mc_version.clone(), plugin::LoaderKind::Vanilla, None)
            }
            None => (ready.mc_version.clone(), plugin::LoaderKind::Unknown, None),
        },
        InstanceVersion::Broken(_) => (None, plugin::LoaderKind::Unknown, None),
    };
    plugin::InstanceInfo {
        id: summary.id.clone(),
        // 实例名就是版本目录名，没有另外的显示名。
        name: summary.id.clone(),
        game_version,
        loader,
        loader_version,
    }
}

/// 版本 JSON 上探测出的加载器里第一个插件认识的（探测顺序 Forge、NeoForge、Fabric、Quilt 在前）。
/// 只有 OptiFine、LiteLoader 这类插件契约里没有的，由调用方记成 Unknown。
fn primary_loader(loaders: &[LoaderInfo]) -> Option<(plugin::LoaderKind, Option<String>)> {
    loaders.iter().find_map(|info| {
        let kind = match info.kind {
            LoaderKind::Forge => plugin::LoaderKind::Forge,
            LoaderKind::NeoForge => plugin::LoaderKind::Neoforge,
            LoaderKind::Fabric => plugin::LoaderKind::Fabric,
            LoaderKind::Quilt => plugin::LoaderKind::Quilt,
            LoaderKind::OptiFine | LoaderKind::LiteLoader => return None,
        };
        Some((kind, info.version.clone()))
    })
}

fn mod_info(item: &InstanceMod) -> plugin::ModInfo {
    let metadata = item.installed.metadata.as_ref();
    plugin::ModInfo {
        file_name: item.installed.file_name.clone(),
        enabled: item.installed.enabled,
        name: metadata.and_then(|meta| meta.name.clone()),
        version: metadata.and_then(|meta| meta.version.clone()),
        source: item.source.as_ref().map(|source| plugin::ModSourceInfo {
            platform: match source.platform {
                Platform::Modrinth => plugin::ModPlatform::Modrinth,
                Platform::CurseForge => plugin::ModPlatform::Curseforge,
            },
            project_id: source.project_id.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};

    fn fabric_json(id: &str, parent: &str) -> String {
        format!(
            r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release",
                "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.10"}}]}}"#
        )
    }

    /// 序列化后的 JSON 里任何一层都不能出现路径一类的键。
    fn assert_no_path_keys(value: &Value) {
        match value {
            Value::Object(map) => {
                for (key, inner) in map {
                    let lower = key.to_ascii_lowercase();
                    assert!(
                        !lower.contains("dir") && !lower.contains("path"),
                        "插件可见的数据里出现了 {key}"
                    );
                    assert_no_path_keys(inner);
                }
            }
            Value::Array(items) => items.iter().for_each(assert_no_path_keys),
            _ => {}
        }
    }

    #[tokio::test]
    async fn instances_expose_versions_and_loaders_but_no_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        let modded = write_version(&game, "模组", &fabric_json("模组", "1.21.1"));
        std::fs::create_dir_all(game.join("versions").join("Broken")).unwrap();
        std::fs::create_dir_all(modded.join("mods")).unwrap();
        std::fs::write(modded.join("mods").join("a.jar.disabled"), b"x").unwrap();

        let instances = petalfall.plugin_instances().await.unwrap();
        let value = serde_json::to_value(&instances).unwrap();

        assert_eq!(
            value,
            json!([
                {"id": "1.21.1", "name": "1.21.1", "gameVersion": "1.21.1", "loader": "vanilla", "loaderVersion": null},
                {"id": "Broken", "name": "Broken", "gameVersion": null, "loader": "unknown", "loaderVersion": null},
                {"id": "模组", "name": "模组", "gameVersion": "1.21.1", "loader": "fabric", "loaderVersion": "0.16.10"},
            ])
        );
        assert_no_path_keys(&value);

        let detail = petalfall
            .plugin_instance_detail("模组")
            .await
            .unwrap()
            .expect("实例存在");
        let value = serde_json::to_value(&detail).unwrap();
        assert_eq!(
            value["mods"],
            json!([{"fileName": "a.jar.disabled", "enabled": false, "name": null, "version": null, "source": null}])
        );
        assert_no_path_keys(&value);
        assert_eq!(
            petalfall.plugin_instance_detail("不存在").await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn store_dir_is_under_the_instance_metadata_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let dir = write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));

        assert_eq!(
            petalfall
                .plugin_instance_store_paths("1.21.1")
                .await
                .unwrap(),
            Some((dir.clone(), dir.join(PETALFALL_META_DIR).join("plugins")))
        );
        assert_eq!(
            petalfall.plugin_instance_store_dir("1.21.1").await.unwrap(),
            Some(dir.join(PETALFALL_META_DIR).join("plugins"))
        );
        assert_eq!(
            petalfall.plugin_instance_store_dir("不存在").await.unwrap(),
            None
        );
        assert_eq!(
            petalfall
                .plugin_instance_store_dir("../escape")
                .await
                .unwrap(),
            None
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            petalfall
                .plugin_instance_store_paths("1.21.1")
                .await
                .unwrap(),
            None
        );
    }
}
