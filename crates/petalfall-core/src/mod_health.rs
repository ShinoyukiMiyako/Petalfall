//! 实例的依赖体检：mods 目录扫描结果加卷宗，给 Mod 页与二期二分排查用。只读本地，不联网。
//!
//! 体检本身（缺前置、版本不符、重复、关系图）由 [`petalfall_modplatform::depcheck`] 按 jar 元数据算出；
//! 这里只补卷宗那一侧的事实：哪些文件是随别的 Mod 一同装进来的前置，以及其中已经没有 Mod 依赖的孤儿。

use petalfall_modplatform::InstalledMod;
use petalfall_modplatform::depcheck::{DependencyIssue, ModNode, check_dependencies};
use serde::Serialize;

use crate::data_format::GuardMode;
use crate::error::Result;
use crate::facade::Petalfall;
use crate::ledger::Ledger;
use crate::modfs::ledger_key;
use crate::mods::scan_installed;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModDependencyNode {
    #[serde(flatten)]
    pub node: ModNode,
    /// 卷宗记为被谁带入的前置（project_id，按 `ledger_key(file_name)` 查）；玩家主动装的与本地文件为 `None`。
    pub dependency_of: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModDependencyReport {
    pub nodes: Vec<ModDependencyNode>,
    pub issues: Vec<DependencyIssue>,
    /// 孤儿前置：有 mod_id、`dependency_of` 不为空、`required_by` 为空的文件名，按文件名排序。
    pub orphans: Vec<String>,
}

impl Petalfall {
    /// 先以「使用」核对游戏目录记号（与 `list_mods` 同理，重扫会写元数据缓存），再 `resolved_dirs` →
    /// `scan_installed` → 读卷宗 → `report_from`。目录不存在返回空报告。
    pub async fn mod_dependency_report(&self, version_id: &str) -> Result<ModDependencyReport> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let installed = scan_installed(&dirs).await?;
        if installed.is_empty() {
            return Ok(report_from(&installed, &Ledger::default()));
        }
        let ledger = self.ledger_store(version_id).load().await?;
        Ok(report_from(&installed, &ledger))
    }
}

/// 把体检结果与卷宗对上，并挑出孤儿前置。
pub(crate) fn report_from(installed: &[InstalledMod], ledger: &Ledger) -> ModDependencyReport {
    let check = check_dependencies(installed);
    let nodes: Vec<ModDependencyNode> = check
        .nodes
        .into_iter()
        .map(|node| ModDependencyNode {
            dependency_of: ledger
                .find(ledger_key(&node.file_name))
                .and_then(|entry| entry.installed_as_dependency_of.clone()),
            node,
        })
        .collect();
    // 读不出元数据的文件没有关系可言，required_by 恒为空，算进来会把还在用的前置当成孤儿。
    let mut orphans: Vec<String> = nodes
        .iter()
        .filter(|n| {
            n.node.mod_id.is_some() && n.dependency_of.is_some() && n.node.required_by.is_empty()
        })
        .map(|n| n.node.file_name.clone())
        .collect();
    orphans.sort();
    ModDependencyReport {
        nodes,
        issues: check.issues,
        orphans,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use petalfall_modplatform::{
        DISABLED_SUFFIX, MetadataFormat, ModLoader, ModMetadata, ModRequirement, Platform,
    };

    use super::*;
    use crate::ledger::LedgerEntry;

    fn jar(file_name: &str, mod_id: &str, requires: &[&str]) -> InstalledMod {
        InstalledMod {
            path: PathBuf::from("mods").join(file_name),
            file_name: file_name.to_owned(),
            enabled: !file_name.ends_with(DISABLED_SUFFIX),
            size: 1,
            modified_ms: 0,
            metadata: Some(ModMetadata {
                mod_id: mod_id.to_owned(),
                name: None,
                version: Some("1.0.0".to_owned()),
                description: None,
                authors: Vec::new(),
                depends: requires.iter().map(|id| (*id).to_owned()).collect(),
                minecraft_version: None,
                icon: None,
                loader: ModLoader::Fabric,
                format: MetadataFormat::Fabric,
                requires: requires
                    .iter()
                    .map(|id| ModRequirement {
                        id: (*id).to_owned(),
                        version: None,
                    })
                    .collect(),
                provides: Vec::new(),
                nested: Vec::new(),
                language_loader: None,
            }),
        }
    }

    fn entry(file_name: &str, project_id: &str, dependency_of: Option<&str>) -> LedgerEntry {
        LedgerEntry {
            file_name: file_name.to_owned(),
            platform: Platform::Modrinth,
            project_id: project_id.to_owned(),
            version_id: "v1".to_owned(),
            version_number: None,
            title: None,
            icon_url: None,
            sha1: None,
            installed_at: 0,
            installed_as_dependency_of: dependency_of.map(str::to_owned),
            update_hold: None,
        }
    }

    #[test]
    fn only_dependencies_brought_in_and_no_longer_required_are_orphans() {
        let installed = [
            // 随 sodium 装进来、此刻没人依赖：孤儿（停用态按去掉后缀的名字查卷宗）。
            jar("cloth-config.jar.disabled", "cloth-config", &[]),
            // 随 sodium 装进来、仍被停用的 REI 依赖：不算。
            jar("architectury.jar", "architectury", &[]),
            jar("rei.jar.disabled", "roughlyenoughitems", &["architectury"]),
            // 随 sodium 装进来、没人依赖：孤儿。
            jar("indium.jar", "indium", &[]),
            // 玩家主动装的、没人依赖：不算。
            jar("sodium.jar", "sodium", &[]),
            // 本地文件、卷宗里没有：不算。
            jar("handmade.jar", "handmade", &[]),
            // 卷宗记为被带入、但读不出元数据：不算。
            InstalledMod {
                metadata: None,
                ..jar("broken.jar", "broken", &[])
            },
        ];
        let ledger = Ledger {
            entries: vec![
                entry("cloth-config.jar", "9s6osm5g", Some("AANobbMI")),
                entry("architectury.jar", "lhGA9TYQ", Some("AANobbMI")),
                entry("indium.jar", "Orvt0mRa", Some("AANobbMI")),
                entry("sodium.jar", "AANobbMI", None),
                entry("rei.jar", "nfn13YXA", None),
                entry("broken.jar", "broken01", Some("AANobbMI")),
            ],
        };

        let report = report_from(&installed, &ledger);

        assert_eq!(report.orphans, ["cloth-config.jar.disabled", "indium.jar"]);
        let dependency_of: Vec<(&str, Option<&str>)> = report
            .nodes
            .iter()
            .map(|n| (n.node.file_name.as_str(), n.dependency_of.as_deref()))
            .collect();
        assert_eq!(
            dependency_of,
            [
                ("cloth-config.jar.disabled", Some("AANobbMI")),
                ("architectury.jar", Some("AANobbMI")),
                ("rei.jar.disabled", None),
                ("indium.jar", Some("AANobbMI")),
                ("sodium.jar", None),
                ("handmade.jar", None),
                ("broken.jar", Some("AANobbMI")),
            ]
        );
    }

    #[test]
    fn a_language_loader_still_in_use_is_not_an_orphan() {
        let on_kotlin = |mut installed: InstalledMod| {
            installed.metadata.as_mut().unwrap().language_loader =
                Some("kotlinforforge".to_owned());
            installed
        };
        let kff = on_kotlin(jar("kotlinforforge.jar", "kotlinforforge", &[]));
        // 只在文件头写 modLoader，依赖表里没有 kotlinforforge。
        let ipn = on_kotlin(jar("ipn.jar", "inventoryprofilesnext", &[]));
        let ledger = Ledger {
            entries: vec![
                entry("kotlinforforge.jar", "ordsPcFz", Some("O7RBXm3n")),
                entry("ipn.jar", "O7RBXm3n", None),
            ],
        };

        let report = report_from(&[kff.clone(), ipn], &ledger);
        assert_eq!(report.orphans, Vec::<String>::new());

        let report = report_from(&[kff], &ledger);
        assert_eq!(report.orphans, ["kotlinforforge.jar"]);
    }

    #[test]
    fn issues_pass_through_and_the_node_flattens_into_one_object() {
        let installed = [jar("rei.jar", "roughlyenoughitems", &["cloth-config"])];

        let report = report_from(&installed, &Ledger::default());

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "nodes": [{
                    "file_name": "rei.jar",
                    "enabled": true,
                    "mod_id": "roughlyenoughitems",
                    "requires": [],
                    "required_by": [],
                    "dependency_of": null,
                }],
                "issues": [{
                    "kind": "missing",
                    "id": "cloth-config",
                    "required_by": ["rei.jar"],
                    "disabled_providers": [],
                }],
                "orphans": [],
            })
        );
    }
}
