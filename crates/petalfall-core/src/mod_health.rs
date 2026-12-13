//! 实例的依赖体检：mods 目录扫描结果加卷宗，给 Mod 页与二期二分排查用。只读本地，不联网。
//!
//! 体检本身（缺前置、版本不符、重复、关系图）由 [`petalfall_modplatform::depcheck`] 按 jar 元数据算出；
//! 这里只补卷宗那一侧的事实：哪些文件是随别的 Mod 一同装进来的前置，以及其中已经没有 Mod 依赖的孤儿。
//! 没有 Mod 声明依赖的前置还要再过一道字节码引用检查（[`petalfall_modplatform::classrefs`]）：不少 Mod 不声明
//! 就直接调用前置的类，删掉游戏就起不来。

use petalfall_modplatform::depcheck::{DependencyIssue, ModNode, check_dependencies};
use petalfall_modplatform::{ClassIndex, InstalledMod, Platform, class_indexes, code_users};
use serde::Serialize;

use crate::connector;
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
    /// 孤儿前置：有 mod_id、`dependency_of` 不为空、`required_by` 为空，也没有别的文件的代码用到的文件名，
    /// 按文件名排序。
    pub orphans: Vec<String>,
}

impl Petalfall {
    /// 先以「使用」核对游戏目录记号（与 `list_mods` 同理，重扫会写元数据缓存），再 `resolved_dirs` →
    /// `scan_installed` → 读卷宗 → `report_from`；挑出了孤儿的候选时再取字节码索引（会写索引缓存）→
    /// `drop_used_in_code`。目录不存在返回空报告。
    pub async fn mod_dependency_report(&self, version_id: &str) -> Result<ModDependencyReport> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let installed = scan_installed(&dirs).await?;
        if installed.is_empty() {
            return Ok(report_from(&installed, &Ledger::default()));
        }
        let ledger = self.ledger_store(version_id).load().await?;
        let mut report = report_from(&installed, &ledger);
        if !report.orphans.is_empty() {
            let indexes = class_indexes(&installed, Some(&dirs.class_index_cache)).await?;
            drop_used_in_code(&mut report, &installed, indexes);
        }
        Ok(report)
    }
}

/// 从孤儿里拿掉仍有别的文件的代码在用的前置（判定见 [`code_users`]）。`indexes` 与 `installed` 同序；有文件这一轮
/// 读不出索引时整份不报孤儿：那个文件可能正用着它们，宁可漏报也不误报。
pub(crate) fn drop_used_in_code(
    report: &mut ModDependencyReport,
    installed: &[InstalledMod],
    indexes: Vec<Option<ClassIndex>>,
) {
    let Some(indexes) = indexes.into_iter().collect::<Option<Vec<ClassIndex>>>() else {
        tracing::warn!(
            orphans = ?report.orphans,
            "有文件这一轮读不出字节码索引，本次不报孤儿前置"
        );
        report.orphans.clear();
        return;
    };
    let candidates: Vec<usize> = installed
        .iter()
        .enumerate()
        .filter(|(_, file)| report.orphans.contains(&file.file_name))
        .map(|(i, _)| i)
        .collect();
    let users = code_users(installed, &indexes, &candidates);
    for (candidate, users) in &users {
        let users: Vec<&str> = users
            .iter()
            .map(|&i| installed[i].file_name.as_str())
            .collect();
        tracing::info!(
            file = %installed[*candidate].file_name,
            used_by = ?users,
            "前置没有 Mod 声明依赖，但仍被这些文件的代码引用，不算孤儿"
        );
    }
    report
        .orphans
        .retain(|name| !users.keys().any(|&i| installed[i].file_name == *name));
}

/// 把体检结果与卷宗对上，并按声明的依赖挑出孤儿前置的候选。Connector 一组运行环境另判，见下。
pub(crate) fn report_from(installed: &[InstalledMod], ledger: &Ledger) -> ModDependencyReport {
    let check = check_dependencies(installed);
    let bridge_runtime = |file_name: &str| {
        ledger.find(ledger_key(file_name)).is_some_and(|entry| {
            entry.platform == Platform::Modrinth
                && connector::RUNTIME_PROJECTS.contains(&entry.project_id.as_str())
        })
    };
    let runs_fabric_mods = installed.iter().any(|file| {
        file.enabled && connector::is_fabric_mod(file) && !bridge_runtime(&file.file_name)
    });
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
    // Connector 一组运行环境不被任何 Fabric Mod 声明为前置，照 required_by 判一装进来就是孤儿；实例里还有启用的
    // Fabric Mod 它们就一直有用，一个都不剩了才是孤儿。
    let mut orphans: Vec<String> = nodes
        .iter()
        .filter(|n| {
            n.node.mod_id.is_some()
                && n.dependency_of.is_some()
                && if bridge_runtime(&n.node.file_name) {
                    !runs_fabric_mods
                } else {
                    n.node.required_by.is_empty()
                }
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
                aliases: Vec::new(),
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

    /// Forge 实例经 Connector 跑 Fabric Mod：Connector 与 FFAPI 没有 Mod 声明依赖，还有启用的 Fabric Mod 时
    /// 不算孤儿，Fabric Mod 去掉或停用后才算；随带的普通前置照常按声明的依赖判。
    #[test]
    fn the_connector_runtime_is_an_orphan_only_once_no_enabled_fabric_mod_is_left() {
        let forge = |mut installed: InstalledMod| {
            let meta = installed.metadata.as_mut().unwrap();
            meta.loader = ModLoader::Forge;
            meta.format = MetadataFormat::ForgeToml;
            installed
        };
        let runtime = [
            forge(jar("connector.jar", "connectormod", &[])),
            forge(jar("ffapi.jar", "fabric_api", &[])),
            // 随同一个 Mod 带入、没人依赖的普通前置：一直是孤儿。
            forge(jar("architectury.jar", "architectury", &[])),
        ];
        let ledger = Ledger {
            entries: vec![
                entry(
                    "connector.jar",
                    connector::CONNECTOR_PROJECT,
                    Some("nvQzSEkH"),
                ),
                entry("ffapi.jar", connector::FFAPI_PROJECT, Some("nvQzSEkH")),
                entry("architectury.jar", "lhGA9TYQ", Some("nvQzSEkH")),
                entry("jade.jar", "nvQzSEkH", None),
            ],
        };
        let with = |fabric_mod: Option<InstalledMod>| {
            let mut installed = runtime.to_vec();
            installed.extend(fabric_mod);
            report_from(&installed, &ledger).orphans
        };

        assert_eq!(
            with(Some(jar("jade.jar", "jade", &[]))),
            ["architectury.jar"]
        );
        let all = ["architectury.jar", "connector.jar", "ffapi.jar"];
        assert_eq!(with(Some(jar("jade.jar.disabled", "jade", &[]))), all);
        assert_eq!(with(None), all);
    }

    /// 最小的 class 文件：常量池里只有这个类、父类 `java/lang/Object` 与它引用的类，没有字段与方法。
    fn class_file(this: &str, refs: &[&str]) -> Vec<u8> {
        let mut pool = Vec::new();
        let mut slots = 1u16;
        let mut class_slots = Vec::new();
        for name in [this, "java/lang/Object"].iter().chain(refs) {
            pool.push(1u8);
            pool.extend(u16::try_from(name.len()).unwrap().to_be_bytes());
            pool.extend(name.as_bytes());
            pool.push(7);
            pool.extend(slots.to_be_bytes());
            class_slots.push(slots + 1);
            slots += 2;
        }
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 61];
        out.extend(slots.to_be_bytes());
        out.extend(pool);
        out.extend(0x21u16.to_be_bytes());
        out.extend(class_slots[0].to_be_bytes());
        out.extend(class_slots[1].to_be_bytes());
        out.extend([0u8; 8]);
        out
    }

    /// 只在 mods.toml 里写 modId、不声明任何依赖的 Forge jar，外加若干 class。
    fn forge_jar(path: &std::path::Path, mod_id: &str, classes: &[(&str, &[&str])]) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("META-INF/mods.toml", options).unwrap();
        write!(
            zip,
            "modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"{mod_id}\"\nversion=\"1.0.0\"\n"
        )
        .unwrap();
        for (class, refs) in classes {
            zip.start_file(format!("{class}.class"), options).unwrap();
            zip.write_all(&class_file(class, refs)).unwrap();
        }
        zip.finish().unwrap();
    }

    /// Tide 不声明依赖、只在代码里调用 Cloth Config：Cloth Config 不算孤儿；没有任何文件用到的 Indium 仍是孤儿。
    /// Tide 移走之后 Cloth Config 才成为孤儿。
    #[tokio::test]
    async fn a_dependency_only_called_from_bytecode_is_not_an_orphan() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "forge-1.20.1";
        let version_dir = tmp.path().join("versions").join(id);
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join(format!("{id}.json")),
            format!(r#"{{"id":"{id}","type":"release","mainClass":"m"}}"#),
        )
        .unwrap();
        let mut petalfall = Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        );
        petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
        let dirs = petalfall.resolved_dirs(id).await.unwrap();
        std::fs::create_dir_all(&dirs.mods_dir).unwrap();
        forge_jar(
            &dirs.mods_dir.join("cloth-config.jar"),
            "cloth_config",
            &[
                ("me/shedaniel/autoconfig/AutoConfig", &[]),
                ("me/shedaniel/clothconfig2/ClothConfigForge", &[]),
            ],
        );
        forge_jar(
            &dirs.mods_dir.join("tide.jar"),
            "tide",
            &[(
                "com/li64/tide/Tide",
                &[
                    "me/shedaniel/autoconfig/AutoConfig",
                    "net/minecraft/world/item/Item",
                ],
            )],
        );
        forge_jar(
            &dirs.mods_dir.join("indium.jar"),
            "indium",
            &[("link/infra/indium/Indium", &[])],
        );
        petalfall
            .ledger_store(id)
            .save(&Ledger {
                entries: vec![
                    entry("cloth-config.jar", "9s6osm5g", Some("1660981")),
                    entry("indium.jar", "Orvt0mRa", Some("AANobbMI")),
                    entry("tide.jar", "tide0001", None),
                ],
            })
            .await
            .unwrap();

        let report = petalfall.mod_dependency_report(id).await.unwrap();
        assert_eq!(report.orphans, ["indium.jar"]);
        assert!(
            dirs.class_index_cache.exists(),
            "挑出候选时要落下字节码索引缓存"
        );

        std::fs::remove_file(dirs.mods_dir.join("tide.jar")).unwrap();
        let report = petalfall.mod_dependency_report(id).await.unwrap();
        assert_eq!(report.orphans, ["cloth-config.jar", "indium.jar"]);
    }

    /// Immersive Lanterns 的 1.20.1 版同时带两份描述文件，accessories 只在 NeoForge 那份里是必需的：Forge 实例读
    /// mods.toml，不报缺前置；1.21.1 的 NeoForge 读另一份，照报。
    #[tokio::test]
    async fn the_descriptor_read_by_the_instance_loader_decides_its_requirements() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let mut petalfall = Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        );
        petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
        for (id, mc, library) in [
            ("forge", "1.20.1", "net.minecraftforge:forge:1.20.1-47.4.10"),
            ("neoforge", "1.21.1", "net.neoforged:neoforge:21.1.77"),
        ] {
            let version_dir = tmp.path().join("versions").join(id);
            let mods_dir = version_dir.join("mods");
            std::fs::create_dir_all(&mods_dir).unwrap();
            std::fs::write(
                version_dir.join(format!("{id}.json")),
                format!(
                    r#"{{"id":"{id}","inheritsFrom":"{mc}","type":"release","mainClass":"m","libraries":[{{"name":"{library}"}}]}}"#
                ),
            )
            .unwrap();
            let mut zip = zip::ZipWriter::new(
                std::fs::File::create(mods_dir.join("immersivelanterns.jar")).unwrap(),
            );
            for (descriptor, mandatory) in [
                ("META-INF/mods.toml", false),
                ("META-INF/neoforge.mods.toml", true),
            ] {
                zip.start_file(descriptor, zip::write::SimpleFileOptions::default())
                    .unwrap();
                write!(
                    zip,
                    "modLoader=\"javafml\"\nloaderVersion=\"*\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"immersivelanterns\"\n[[dependencies.immersivelanterns]]\nmodId=\"accessories\"\nmandatory={mandatory}\n"
                )
                .unwrap();
            }
            zip.finish().unwrap();
        }

        let forge = petalfall.mod_dependency_report("forge").await.unwrap();
        assert_eq!(forge.issues, Vec::new());
        let neoforge = petalfall.mod_dependency_report("neoforge").await.unwrap();
        assert_eq!(
            neoforge.issues,
            vec![DependencyIssue::Missing {
                id: "accessories".to_owned(),
                required_by: vec!["immersivelanterns.jar".to_owned()],
                disabled_providers: Vec::new(),
            }]
        );
    }

    /// 有文件这一轮读不出字节码索引时，它可能正用着候选，整份不报孤儿。
    #[test]
    fn an_unreadable_index_reports_no_orphans() {
        let installed = [
            jar("indium.jar", "indium", &[]),
            jar("sodium.jar", "sodium", &[]),
        ];
        let ledger = Ledger {
            entries: vec![entry("indium.jar", "Orvt0mRa", Some("AANobbMI"))],
        };
        let mut report = report_from(&installed, &ledger);
        assert_eq!(report.orphans, ["indium.jar"]);

        drop_used_in_code(
            &mut report,
            &installed,
            vec![Some(ClassIndex::default()), None],
        );

        assert_eq!(report.orphans, Vec::<String>::new());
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
