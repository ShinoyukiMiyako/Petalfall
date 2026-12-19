//! 经 Sinytra Connector 在 Forge、NeoForge 实例上运行 Fabric Mod（下称「桥接」）。
//!
//! Connector 是 Forge / NeoForge 上的一个 Mod：启动时把 Fabric Mod 转换后交给加载器，Fabric API 的位置由
//! Forgified Fabric API（FFAPI）顶替，26.x 起还要 Launchpad。它只是兜底：工程在实例的 MC 版本上有原生构建
//! （实例能跑的加载器的构建）时一律用原生构建，一份原生构建都用不上时才考虑 Fabric 构建。按发布择优（Quilt
//! 跑 Fabric 那样）会在 Fabric 构建传得更晚时，把好好的原生 Mod 换成经 Connector 跑的 Fabric 版，而
//! Connector 下能不能跑没有保证。
//!
//! 工程 id 只记了 Modrinth 的，桥接只对 Modrinth 来源的 Mod 提供。哪些 MC 版本与加载器能桥接不写死，按
//! Connector 在 Modrinth 上的版本列表判：它发了新版本线时不用跟着改代码。

use petalfall_modplatform::{InstalledMod, ModLoader, ModVersionInfo};

/// Sinytra Connector 的 Modrinth 工程 id。
pub(crate) const CONNECTOR_PROJECT: &str = "u58R1TMW";
/// Forgified Fabric API 的 Modrinth 工程 id：Forge / NeoForge 上顶替 Fabric API。
pub(crate) const FFAPI_PROJECT: &str = "Aqlf1Shp";
/// Launchpad 的 Modrinth 工程 id：Connector 26.x 的必需依赖。
pub(crate) const LAUNCHPAD_PROJECT: &str = "voWgQoWV";

/// 桥接带进来的运行环境（Modrinth 工程 id）。它们不被 Fabric Mod 声明为前置，实例里还有启用的 Fabric Mod
/// 就一直有用，孤儿判定要单独看。
pub(crate) const RUNTIME_PROJECTS: [&str; 3] =
    [CONNECTOR_PROJECT, FFAPI_PROJECT, LAUNCHPAD_PROJECT];

/// Connector 的 mod id：Forge 1.20.1 上是 `connectormod`，NeoForge 各版是 `connector`。
pub(crate) const CONNECTOR_MOD_IDS: [&str; 2] = ["connectormod", "connector"];

/// 实例能桥接时它自己的原生加载器（Forge 或 NeoForge）。装着 Fabric、Quilt 的实例本来就跑 Fabric Mod，
/// 没装 Mod 加载器的实例没有 Connector 可装，都为 `None`。
pub(crate) fn native_loader(installed: &[ModLoader]) -> Option<ModLoader> {
    if installed
        .iter()
        .any(|loader| matches!(loader, ModLoader::Fabric | ModLoader::Quilt))
    {
        return None;
    }
    [ModLoader::NeoForge, ModLoader::Forge]
        .into_iter()
        .find(|loader| installed.contains(loader))
}

/// 这份构建要经桥接才跑得起来：标着 Fabric，却不标 `runnable`（实例能原生跑的加载器）里的任何一家。
pub(crate) fn needs_bridge(version: &ModVersionInfo, runnable: &[ModLoader]) -> bool {
    version.loaders.contains(&ModLoader::Fabric)
        && !version
            .loaders
            .iter()
            .any(|loader| runnable.contains(loader))
}

/// Connector 有没有给这个 MC 版本与加载器的发布。`connector` 是 Connector 的版本列表。
pub(crate) fn connector_supports(
    connector: &[ModVersionInfo],
    mc: &str,
    loader: ModLoader,
) -> bool {
    connector.iter().any(|version| {
        version.loaders.contains(&loader) && version.game_versions.iter().any(|g| g == mc)
    })
}

/// 这个已装文件是不是 Connector（停用的也算：玩家停用了它，再装一份只会重复）。
pub(crate) fn is_connector(installed: &InstalledMod) -> bool {
    installed
        .metadata
        .as_ref()
        .is_some_and(|meta| CONNECTOR_MOD_IDS.contains(&meta.mod_id.as_str()))
}

/// 这个已装文件是不是 Fabric Mod：按描述文件认。jar 里同时有 Forge / NeoForge 描述文件的，扫描时取的是那一份，
/// 不算在内。
pub(crate) fn is_fabric_mod(installed: &InstalledMod) -> bool {
    installed
        .metadata
        .as_ref()
        .is_some_and(|meta| meta.loader == ModLoader::Fabric)
}

#[cfg(test)]
mod tests {
    use petalfall_modplatform::{Platform, ReleaseChannel};

    use super::*;

    fn build(loaders: &[ModLoader], games: &[&str]) -> ModVersionInfo {
        ModVersionInfo {
            version_id: "v".into(),
            project_id: "p".into(),
            platform: Platform::Modrinth,
            name: "n".into(),
            version_number: "1.0.0".into(),
            release_channel: ReleaseChannel::Beta,
            game_versions: games.iter().map(|g| (*g).to_owned()).collect(),
            loaders: loaders.to_vec(),
            kinds: Vec::new(),
            file_name: "f.jar".into(),
            file_size: None,
            sha1: None,
            download_url: None,
            date_published: String::new(),
            dependencies: Vec::new(),
        }
    }

    #[test]
    fn only_forge_and_neoforge_instances_have_a_native_loader_to_bridge_from() {
        use ModLoader::*;
        assert_eq!(native_loader(&[Forge]), Some(Forge));
        assert_eq!(native_loader(&[NeoForge]), Some(NeoForge));
        assert_eq!(native_loader(&[Fabric]), None);
        assert_eq!(native_loader(&[Quilt]), None);
        assert_eq!(native_loader(&[Forge, Fabric]), None);
        assert_eq!(native_loader(&[]), None);
    }

    #[test]
    fn a_build_needs_the_bridge_only_when_it_is_fabric_and_nothing_native() {
        use ModLoader::*;
        assert!(needs_bridge(&build(&[Fabric], &[]), &[Forge]));
        assert!(needs_bridge(&build(&[Fabric, Quilt], &[]), &[NeoForge]));
        assert!(!needs_bridge(&build(&[Fabric, Forge], &[]), &[Forge]));
        assert!(!needs_bridge(&build(&[Quilt], &[]), &[Forge]));
        assert!(!needs_bridge(&build(&[Forge], &[]), &[Forge]));
    }

    #[test]
    fn support_is_read_off_the_connector_releases() {
        use ModLoader::*;
        let releases = [
            build(&[Forge], &["1.20.1"]),
            build(&[NeoForge], &["1.21.1"]),
        ];
        assert!(connector_supports(&releases, "1.20.1", Forge));
        assert!(connector_supports(&releases, "1.21.1", NeoForge));
        assert!(!connector_supports(&releases, "1.20.1", NeoForge));
        assert!(!connector_supports(&releases, "1.21.4", NeoForge));
    }
}
