//! 依赖体检：已装 Mod 之间的必需依赖是否齐全、版本是否满足、有无重复，以及依赖关系图。纯函数，不读盘。
//!
//! 一个 id 由谁提供，看每个文件顶层的 `mod_id`、`provides` 与 `aliases`，再加上它内嵌的各个 Mod：fabric-api 的
//! 子模块、Forge 的 Jar-in-Jar 都是由外层文件带上的，玩家不需要另装。版本判定交给 [`crate::version_req`]，读不懂
//! 一律不报，宁可漏报也不误报。Forge/NeoForge 描述文件头声明的语言加载器（`modLoader="kotlinforforge"`）
//! 有文件提供时也连一条前置边，不然只靠它引用 Kotlin for Forge 的 Mod 在关系图里看不出这层依赖；没人提供
//! 时不报缺失。
//!
//! 照字面 id 找不到任何提供方的要求，再按折叠后的 id 找一遍（见 `fold`）：Forge/NeoForge 实例经 Sinytra
//! Connector 跑 Fabric Mod 时，Fabric Mod 写的 `fabric-api`、`cloth-config2` 由 Forge 构建的 `fabric_api`、
//! `cloth_config` 提供，Connector 运行时自己做这层别名，照字面比就是误报。这里不知道实例是什么加载器，纯
//! Fabric 实例上也会这样找，最坏是漏报一个折叠后撞名的缺失，同样按宁可漏报也不误报取舍。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;

use crate::local::{InstalledMod, MetadataFormat, ModMetadata};
use crate::version_req::{ConstraintSyntax, Satisfaction, satisfies};

/// 加载器与游戏自己提供的 id：不当成要另装的前置，不比版本，不算重复。
pub const PLATFORM_IDS: &[&str] = &[
    "minecraft",
    "java",
    "fabricloader",
    "quilt_loader",
    "forge",
    "neoforge",
    "fml",
    "javafml",
    "mixinextras",
];

/// 关系图里的一个已装文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModNode {
    /// 磁盘文件名（停用态带 `.disabled`）。
    pub file_name: String,
    pub enabled: bool,
    /// 没有可识别元数据为 `None`，不参与依赖关系。
    pub mod_id: Option<String>,
    /// 它的必需前置与语言加载器由哪些已装文件提供（启用与停用都算；由自己内嵌提供的不列），文件名排序去重。
    pub requires: Vec<String>,
    /// 哪些已装文件（启用与停用都算）以它为必需前置或语言加载器，文件名排序去重。
    pub required_by: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DependencyIssue {
    /// 已启用的 Mod 需要的前置没有任何已启用的文件提供。`disabled_providers` 是能提供它、但已停用的文件。
    Missing {
        id: String,
        required_by: Vec<String>,
        disabled_providers: Vec<String>,
    },
    /// 提供了，但约束与每个已启用提供方的版本都读得懂、且都不满足。`provider` 取第一个提供方（内嵌的取外层文件名）。
    VersionUnsatisfied {
        id: String,
        version: String,
        found: String,
        provider: String,
        required_by: String,
    },
    /// 同一个 id 由两个及以上已启用的文件在顶层提供（`mod_id` 或 `provides`，不看 `aliases` 与内嵌）。
    Duplicate { id: String, files: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DependencyCheck {
    /// 与入参同序。
    pub nodes: Vec<ModNode>,
    /// 缺前置在前（按 id），版本不符其次（按要求方文件名、id），重复在后（按 id）。
    pub issues: Vec<DependencyIssue>,
}

/// 某个 id 的一处提供。
#[derive(Clone, Copy)]
struct Provision<'a> {
    /// 提供它的已装文件在入参里的下标；内嵌提供的记外层文件。
    file: usize,
    /// 提供它的那一层的版本。
    version: Option<&'a str>,
}

/// 一条要另找文件提供的必需依赖：平台 id 与自己（含内嵌）提供的已去掉。
struct Requirement<'a> {
    /// 小写的 id。
    id: String,
    /// 版本约束原文。
    constraint: Option<&'a str>,
    /// 取自描述文件声明的语言加载器，不是依赖表；没有版本约束。没有任何文件提供它时不报缺失：语言加载器
    /// 的名字不一定是某个 Mod 的 id，报了会是误报。
    language_loader: bool,
}

/// 依赖体检：缺前置、版本不满足、重复 Mod，以及每个文件的前置与被谁依赖。
pub fn check_dependencies(mods: &[InstalledMod]) -> DependencyCheck {
    let mut providers: HashMap<String, Vec<Provision<'_>>> = HashMap::new();
    // 与 providers 同一趟按文件顺序填，各列表的先后与字面查找一致，版本不符报的「第一个提供方」才稳定。
    let mut folded: HashMap<String, Vec<Provision<'_>>> = HashMap::new();
    let mut own_ids: Vec<HashSet<String>> = Vec::with_capacity(mods.len());
    for (file, installed) in mods.iter().enumerate() {
        let mut own = HashSet::new();
        if let Some(meta) = &installed.metadata {
            for (id, version) in provisions(meta) {
                let provision = Provision { file, version };
                folded.entry(fold(&id)).or_default().push(provision);
                providers.entry(id.clone()).or_default().push(provision);
                own.insert(id);
            }
        }
        own_ids.push(own);
    }

    let requirements: Vec<Vec<Requirement<'_>>> = mods
        .iter()
        .zip(&own_ids)
        .map(|(installed, own)| {
            installed
                .metadata
                .iter()
                .flat_map(|meta| {
                    let declared = meta.requires.iter().map(|req| Requirement {
                        id: normalize(&req.id),
                        constraint: req.version.as_deref(),
                        language_loader: false,
                    });
                    let language_loader = meta.language_loader.iter().map(|id| Requirement {
                        id: normalize(id),
                        constraint: None,
                        language_loader: true,
                    });
                    declared.chain(language_loader)
                })
                .filter(|req| !is_platform(&req.id) && !own.contains(&req.id))
                .collect()
        })
        .collect();
    // 字面 id 有提供方（哪怕只是停用的）就只认它们：折叠只为 Connector 的别名兜底，不让字面上已经对上的
    // 前置再多连出别的文件。
    let providers_of = |id: &str| match providers.get(id) {
        Some(found) => found.as_slice(),
        None => folded.get(&fold(id)).map(Vec::as_slice).unwrap_or_default(),
    };

    let mut requires: Vec<BTreeSet<&str>> = vec![BTreeSet::new(); mods.len()];
    let mut required_by: Vec<BTreeSet<&str>> = vec![BTreeSet::new(); mods.len()];
    for (file, reqs) in requirements.iter().enumerate() {
        for req in reqs {
            for provision in providers_of(&req.id) {
                requires[file].insert(&mods[provision.file].file_name);
                required_by[provision.file].insert(&mods[file].file_name);
            }
        }
    }

    // 缺前置按 id 聚合成（要求方, 停用的提供方）。版本不符的元组按（要求方, id, 约束, 版本, 提供方）排，同时去重。
    let mut missing: BTreeMap<&str, (BTreeSet<&str>, BTreeSet<&str>)> = BTreeMap::new();
    let mut unsatisfied: BTreeSet<(&str, &str, &str, &str, &str)> = BTreeSet::new();
    for (file, reqs) in requirements.iter().enumerate() {
        let requirer = &mods[file];
        if !requirer.enabled {
            continue;
        }
        for req in reqs {
            let all = providers_of(&req.id);
            if req.language_loader && all.is_empty() {
                continue;
            }
            let enabled: Vec<&Provision<'_>> =
                all.iter().filter(|p| mods[p.file].enabled).collect();
            if enabled.is_empty() {
                let (by, disabled) = missing.entry(&req.id).or_default();
                by.insert(&requirer.file_name);
                disabled.extend(all.iter().map(|p| mods[p.file].file_name.as_str()));
                continue;
            }
            let (Some(constraint), Some(meta)) = (req.constraint, &requirer.metadata) else {
                continue;
            };
            if let Some((provider, found)) =
                all_unsatisfied(constraint, syntax_of(meta.format), &enabled)
            {
                unsatisfied.insert((
                    &requirer.file_name,
                    &req.id,
                    constraint,
                    found,
                    &mods[provider].file_name,
                ));
            }
        }
    }

    let mut top_level: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for installed in mods.iter().filter(|m| m.enabled) {
        let Some(meta) = &installed.metadata else {
            continue;
        };
        for id in std::iter::once(&meta.mod_id).chain(&meta.provides) {
            let id = normalize(id);
            if !is_platform(&id) {
                top_level
                    .entry(id)
                    .or_default()
                    .insert(&installed.file_name);
            }
        }
    }

    let issues = missing
        .into_iter()
        .map(|(id, (by, disabled))| DependencyIssue::Missing {
            id: id.to_owned(),
            required_by: owned(by),
            disabled_providers: owned(disabled),
        })
        .chain(
            unsatisfied
                .into_iter()
                .map(|(required_by, id, version, found, provider)| {
                    DependencyIssue::VersionUnsatisfied {
                        id: id.to_owned(),
                        version: version.to_owned(),
                        found: found.to_owned(),
                        provider: provider.to_owned(),
                        required_by: required_by.to_owned(),
                    }
                }),
        )
        .chain(
            top_level
                .into_iter()
                .filter(|(_, files)| files.len() >= 2)
                .map(|(id, files)| DependencyIssue::Duplicate {
                    id,
                    files: owned(files),
                }),
        )
        .collect();

    let nodes = mods
        .iter()
        .zip(requires)
        .zip(required_by)
        .map(|((installed, requires), required_by)| ModNode {
            file_name: installed.file_name.clone(),
            enabled: installed.enabled,
            mod_id: installed.metadata.as_ref().map(|m| m.mod_id.clone()),
            requires: owned(requires),
            required_by: owned(required_by),
        })
        .collect();

    DependencyCheck { nodes, issues }
}

impl DependencyCheck {
    /// `files` 及其传递前置的文件名（含 `files` 自己）。
    pub fn requires_closure<'a>(
        &self,
        files: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<String> {
        self.closure(files, |node| node.requires.as_slice())
    }

    /// `files` 及传递地以它们为前置的文件名（含 `files` 自己）。
    pub fn required_by_closure<'a>(
        &self,
        files: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<String> {
        self.closure(files, |node| node.required_by.as_slice())
    }

    /// 从 `files` 出发沿 `next` 给出的边走到底；边上有环也只走一遍。不在关系图里的起点原样收下。
    fn closure<'a>(
        &self,
        files: impl IntoIterator<Item = &'a str>,
        next: impl Fn(&ModNode) -> &[String],
    ) -> BTreeSet<String> {
        let by_name: HashMap<&str, &ModNode> = self
            .nodes
            .iter()
            .map(|node| (node.file_name.as_str(), node))
            .collect();
        let mut seen = BTreeSet::new();
        let mut pending: Vec<&str> = files.into_iter().collect();
        while let Some(file) = pending.pop() {
            if !seen.insert(file.to_owned()) {
                continue;
            }
            if let Some(node) = by_name.get(file) {
                pending.extend(next(node).iter().map(String::as_str));
            }
        }
        seen
    }
}

/// mod id 不分大小写：加载器各自要求小写，但描述文件里写错大小写的照样能被加载器认出来。
fn normalize(id: &str) -> String {
    id.to_ascii_lowercase()
}

fn is_platform(id: &str) -> bool {
    PLATFORM_IDS.contains(&id)
}

/// Sinytra Connector 内置的全局 Mod 别名（源码里的 DEFAULT_GLOBAL_MOD_ALIASES），按 [`fold`] 折过连字符后的
/// 写法记：左边是 Fabric 构建的 id，右边是 Forge 构建的。两边连字符折完仍对不上，只能逐条记。
const CONNECTOR_ALIASES: &[(&str, &str)] = &[
    ("cloth_config2", "cloth_config"),
    ("player_animator", "playeranimator"),
];

/// 小写 id 折叠后的写法：连字符当下划线（Forge 的 modId 不许连字符，同一个库的 Forge 构建多半把它换成下划线），
/// 再套 Connector 的内置别名。
fn fold(id: &str) -> String {
    let folded = id.replace('-', "_");
    CONNECTOR_ALIASES
        .iter()
        .find(|(fabric, _)| *fabric == folded)
        .map_or(folded, |(_, forge)| (*forge).to_owned())
}

/// 一个文件在各层提供的（小写 id, 版本）：顶层的 `mod_id`、`provides` 与 `aliases` 用顶层版本，内嵌的用各自那一层
/// 的版本。
fn provisions(meta: &ModMetadata) -> impl Iterator<Item = (String, Option<&str>)> {
    let top = std::iter::once(&meta.mod_id)
        .chain(&meta.provides)
        .chain(&meta.aliases)
        .map(move |id| (id, meta.version.as_deref()));
    let nested = meta.nested.iter().flat_map(|nested| {
        std::iter::once(&nested.mod_id)
            .chain(&nested.provides)
            .map(move |id| (id, nested.version.as_deref()))
    });
    top.chain(nested)
        .map(|(id, version)| (normalize(id), version))
}

/// 约束的写法跟着要求方的描述文件走：Fabric/Quilt 写谓词，Forge/NeoForge 写 Maven 区间。
fn syntax_of(format: MetadataFormat) -> ConstraintSyntax {
    match format {
        MetadataFormat::Fabric | MetadataFormat::QuiltModJson => ConstraintSyntax::Fabric,
        MetadataFormat::ForgeToml | MetadataFormat::NeoForgeToml => ConstraintSyntax::Maven,
    }
}

/// 每个已启用提供方都确定不满足时返回第一个提供方的（文件下标, 版本）；有一个满足、读不懂或没写版本都不报。
fn all_unsatisfied<'a>(
    constraint: &str,
    syntax: ConstraintSyntax,
    enabled: &[&Provision<'a>],
) -> Option<(usize, &'a str)> {
    let mut first = None;
    for provision in enabled {
        let version = provision.version?;
        if satisfies(constraint, version, syntax) != Satisfaction::Unsatisfied {
            return None;
        }
        first.get_or_insert((provision.file, version));
    }
    first
}

fn owned(names: BTreeSet<&str>) -> Vec<String> {
    names.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::local::{DISABLED_SUFFIX, ModRequirement, NestedMod};
    use crate::model::ModLoader;

    fn jar(file_name: &str, mod_id: &str, version: &str) -> InstalledMod {
        InstalledMod {
            path: PathBuf::from("mods").join(file_name),
            file_name: file_name.to_owned(),
            enabled: !file_name.ends_with(DISABLED_SUFFIX),
            size: 1,
            modified_ms: 0,
            metadata: Some(ModMetadata {
                mod_id: mod_id.to_owned(),
                name: None,
                version: Some(version.to_owned()),
                description: None,
                authors: Vec::new(),
                depends: Vec::new(),
                minecraft_version: None,
                icon: None,
                loader: ModLoader::Fabric,
                format: MetadataFormat::Fabric,
                requires: Vec::new(),
                provides: Vec::new(),
                aliases: Vec::new(),
                nested: Vec::new(),
                language_loader: None,
            }),
        }
    }

    fn unreadable(file_name: &str) -> InstalledMod {
        InstalledMod {
            metadata: None,
            ..jar(file_name, "unused", "0")
        }
    }

    fn meta(installed: &mut InstalledMod) -> &mut ModMetadata {
        installed.metadata.as_mut().unwrap()
    }

    fn requiring(mut installed: InstalledMod, reqs: &[(&str, Option<&str>)]) -> InstalledMod {
        meta(&mut installed).requires = reqs
            .iter()
            .map(|(id, version)| ModRequirement {
                id: (*id).to_owned(),
                version: version.map(str::to_owned),
            })
            .collect();
        installed
    }

    fn providing(mut installed: InstalledMod, ids: &[&str]) -> InstalledMod {
        meta(&mut installed).provides = ids.iter().map(|id| (*id).to_owned()).collect();
        installed
    }

    fn nesting(mut installed: InstalledMod, nested: &[(&str, &str, &[&str])]) -> InstalledMod {
        meta(&mut installed).nested = nested
            .iter()
            .map(|(mod_id, version, provides)| NestedMod {
                path: format!("META-INF/jars/{mod_id}.jar"),
                mod_id: (*mod_id).to_owned(),
                version: Some((*version).to_owned()),
                provides: provides.iter().map(|id| (*id).to_owned()).collect(),
            })
            .collect();
        installed
    }

    fn forge(mut installed: InstalledMod) -> InstalledMod {
        let meta = meta(&mut installed);
        meta.loader = ModLoader::Forge;
        meta.format = MetadataFormat::ForgeToml;
        installed
    }

    fn node<'c>(check: &'c DependencyCheck, file_name: &str) -> &'c ModNode {
        check
            .nodes
            .iter()
            .find(|node| node.file_name == file_name)
            .unwrap()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn set(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn fabric_api() -> InstalledMod {
        nesting(
            providing(jar("fabric-api.jar", "fabric-api", "0.92.2"), &["fabric"]),
            &[
                ("fabric-api-base", "0.4.31", &[]),
                (
                    "fabric-networking-api-v1",
                    "1.3.11",
                    &["fabric-networking-v0"],
                ),
            ],
        )
    }

    #[test]
    fn submodules_nested_in_fabric_api_and_its_provides_count_as_installed() {
        let sodium = requiring(
            jar("sodium.jar", "sodium", "0.5.3"),
            &[
                ("fabric-api-base", Some(">=0.4.0")),
                ("Fabric", None),
                ("fabric-networking-v0", None),
            ],
        );
        let check = check_dependencies(&[fabric_api(), sodium]);

        assert_eq!(check.issues, Vec::new());
        assert_eq!(
            node(&check, "sodium.jar").requires,
            names(&["fabric-api.jar"])
        );
        assert_eq!(
            node(&check, "fabric-api.jar").required_by,
            names(&["sodium.jar"])
        );
    }

    #[test]
    fn a_requirement_nobody_provides_is_missing_and_names_the_requirers() {
        let check = check_dependencies(&[
            requiring(
                jar("rei.jar", "roughlyenoughitems", "12.0"),
                &[("cloth-config", None)],
            ),
            requiring(
                jar("modmenu.jar", "modmenu", "7.2"),
                &[("cloth-config", None)],
            ),
            jar("sodium.jar", "sodium", "0.5.3"),
        ]);

        assert_eq!(
            check.issues,
            vec![DependencyIssue::Missing {
                id: "cloth-config".to_owned(),
                required_by: names(&["modmenu.jar", "rei.jar"]),
                disabled_providers: Vec::new(),
            }]
        );
        assert_eq!(node(&check, "rei.jar").requires, Vec::<String>::new());
    }

    #[test]
    fn a_disabled_provider_is_named_and_still_linked_in_the_graph() {
        let check = check_dependencies(&[
            jar("cloth-config.jar.disabled", "cloth-config", "11.1"),
            requiring(
                jar("rei.jar", "roughlyenoughitems", "12.0"),
                &[("cloth-config", None)],
            ),
        ]);

        assert_eq!(
            check.issues,
            vec![DependencyIssue::Missing {
                id: "cloth-config".to_owned(),
                required_by: names(&["rei.jar"]),
                disabled_providers: names(&["cloth-config.jar.disabled"]),
            }]
        );
        assert_eq!(
            node(&check, "rei.jar").requires,
            names(&["cloth-config.jar.disabled"])
        );
        assert_eq!(
            node(&check, "cloth-config.jar.disabled").required_by,
            names(&["rei.jar"])
        );
    }

    #[test]
    fn a_version_below_the_constraint_is_reported_and_an_unreadable_one_is_not() {
        let requirer = requiring(jar("addon.jar", "addon", "1.0"), &[("lib", Some(">=2.0"))]);

        let low = check_dependencies(&[requirer.clone(), jar("lib-1.5.0.jar", "lib", "1.5.0")]);
        assert_eq!(
            low.issues,
            vec![DependencyIssue::VersionUnsatisfied {
                id: "lib".to_owned(),
                version: ">=2.0".to_owned(),
                found: "1.5.0".to_owned(),
                provider: "lib-1.5.0.jar".to_owned(),
                required_by: "addon.jar".to_owned(),
            }]
        );

        for version in ["${file.jarVersion}", "1.20.1-1.3.2", "2.1.0"] {
            let check = check_dependencies(&[requirer.clone(), jar("lib.jar", "lib", version)]);
            assert_eq!(check.issues, Vec::new(), "版本 {version}");
        }
    }

    #[test]
    fn a_version_is_reported_only_when_every_enabled_provider_fails_it() {
        let requirer = requiring(jar("addon.jar", "addon", "1.0"), &[("lib", Some(">=2.0"))]);
        let check = check_dependencies(&[
            requirer,
            jar("lib-old.jar", "lib", "1.5.0"),
            providing(jar("bundle.jar", "bundle", "2.3.0"), &["lib"]),
        ]);

        assert!(
            !check
                .issues
                .iter()
                .any(|issue| matches!(issue, DependencyIssue::VersionUnsatisfied { .. })),
            "{:?}",
            check.issues
        );
    }

    #[test]
    fn a_nested_provider_is_judged_by_its_own_version_and_reported_as_the_outer_file() {
        let create = forge(nesting(
            jar("create.jar", "create", "0.5.1.f"),
            &[("flywheel", "0.6.10", &[])],
        ));
        let addon = forge(requiring(
            jar("addon.jar", "addon", "1.0"),
            &[("flywheel", Some("[0.6.11,0.7)"))],
        ));
        let check = check_dependencies(&[addon, create]);

        assert_eq!(
            check.issues,
            vec![DependencyIssue::VersionUnsatisfied {
                id: "flywheel".to_owned(),
                version: "[0.6.11,0.7)".to_owned(),
                found: "0.6.10".to_owned(),
                provider: "create.jar".to_owned(),
                required_by: "addon.jar".to_owned(),
            }]
        );
    }

    #[test]
    fn a_mod_that_nests_its_own_requirement_does_not_depend_on_anyone() {
        let create = forge(requiring(
            nesting(
                jar("create.jar", "create", "0.5.1"),
                &[("flywheel", "0.6.10", &[])],
            ),
            &[("flywheel", Some("[0.6.10,0.7)"))],
        ));
        let check = check_dependencies(&[create, jar("flywheel.jar", "flywheel", "0.6.10")]);

        assert_eq!(check.issues, Vec::new());
        assert_eq!(node(&check, "create.jar").requires, Vec::<String>::new());
        assert_eq!(
            node(&check, "flywheel.jar").required_by,
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_language_loader_links_to_its_provider_and_is_not_missing_when_nobody_provides_it() {
        let on_kotlin = |mut installed: InstalledMod| {
            meta(&mut installed).language_loader = Some("kotlinforforge".to_owned());
            forge(installed)
        };
        // 只在文件头写 modLoader，依赖表里没有 kotlinforforge。
        let ipn = || on_kotlin(jar("ipn.jar", "inventoryprofilesnext", "2.2.5"));
        // Kotlin for Forge 自己的描述文件也写着这个语言加载器。
        let kff = |file_name: &str| on_kotlin(jar(file_name, "kotlinforforge", "4.11.0"));

        let check = check_dependencies(&[ipn(), kff("kff.jar")]);
        assert_eq!(check.issues, Vec::new());
        assert_eq!(node(&check, "kff.jar").required_by, names(&["ipn.jar"]));
        assert_eq!(node(&check, "ipn.jar").requires, names(&["kff.jar"]));
        assert_eq!(node(&check, "kff.jar").requires, Vec::<String>::new());

        let check = check_dependencies(&[ipn()]);
        assert_eq!(check.issues, Vec::new());

        // 提供方只是停用了：照普通前置报缺失，指出可以启用它。
        let check = check_dependencies(&[ipn(), kff("kff.jar.disabled")]);
        assert_eq!(
            check.issues,
            vec![DependencyIssue::Missing {
                id: "kotlinforforge".to_owned(),
                required_by: names(&["ipn.jar"]),
                disabled_providers: names(&["kff.jar.disabled"]),
            }]
        );
        assert_eq!(
            node(&check, "kff.jar.disabled").required_by,
            names(&["ipn.jar"])
        );
    }

    /// Forge 实例经 Connector 跑 Fabric Mod：Fabric Mod 写的前置由 Forge 构建按下划线或别名提供。
    #[test]
    fn a_fabric_mod_finds_forge_builds_of_its_requirements_under_folded_ids() {
        let fabric_mod = |constraint: &str| {
            requiring(
                jar("emotecraft.jar", "emotecraft", "2.4.0"),
                &[
                    ("fabric-api", Some(constraint)),
                    ("cloth-config2", None),
                    ("player-animator", None),
                ],
            )
        };
        let forge_libs = || {
            [
                forge(jar("ffapi.jar", "fabric_api", "0.92.2")),
                forge(jar("cloth-config-forge.jar", "cloth_config", "11.1.136")),
                forge(jar("playeranimator.jar", "playeranimator", "1.0.2")),
            ]
        };

        let mut mods = vec![fabric_mod(">=0.90.0")];
        mods.extend(forge_libs());
        let check = check_dependencies(&mods);
        assert_eq!(check.issues, Vec::new());
        assert_eq!(
            node(&check, "emotecraft.jar").requires,
            names(&["cloth-config-forge.jar", "ffapi.jar", "playeranimator.jar"])
        );
        for lib in ["ffapi.jar", "cloth-config-forge.jar", "playeranimator.jar"] {
            assert_eq!(
                node(&check, lib).required_by,
                names(&["emotecraft.jar"]),
                "{lib}"
            );
        }

        // 版本照样按折叠找到的提供方判，报出的 id 仍是要求方写的那个。
        let mut mods = vec![fabric_mod(">=0.95.0")];
        mods.extend(forge_libs());
        assert_eq!(
            check_dependencies(&mods).issues,
            vec![DependencyIssue::VersionUnsatisfied {
                id: "fabric-api".to_owned(),
                version: ">=0.95.0".to_owned(),
                found: "0.92.2".to_owned(),
                provider: "ffapi.jar".to_owned(),
                required_by: "emotecraft.jar".to_owned(),
            }]
        );
    }

    /// Forgified Fabric API 的 Forge 构建以别名声明自己顶替 `fabric` 与 `fabric-api`。原版 Fabric API 也装着时，
    /// Connector 只加载前者，不是重复的 Mod。
    #[test]
    fn declared_aliases_satisfy_requirements_but_are_not_duplicates() {
        let mut ffapi = forge(jar("ffapi.jar", "fabric_api", "0.92.6"));
        meta(&mut ffapi).aliases = vec!["fabric".to_owned(), "fabric-api".to_owned()];
        let owo = |constraint| {
            requiring(
                jar("owo-lib.jar", "owo", "0.11.2"),
                &[("fabric", Some(constraint))],
            )
        };

        let check = check_dependencies(&[
            owo(">=0.83.0"),
            ffapi.clone(),
            jar("fabric-api.jar", "fabric-api", "0.92.6"),
        ]);
        assert_eq!(check.issues, Vec::new());
        assert_eq!(node(&check, "owo-lib.jar").requires, names(&["ffapi.jar"]));
        assert_eq!(
            node(&check, "ffapi.jar").required_by,
            names(&["owo-lib.jar"])
        );

        assert_eq!(
            check_dependencies(&[owo(">=0.95.0"), ffapi]).issues,
            vec![DependencyIssue::VersionUnsatisfied {
                id: "fabric".to_owned(),
                version: ">=0.95.0".to_owned(),
                found: "0.92.6".to_owned(),
                provider: "ffapi.jar".to_owned(),
                required_by: "owo-lib.jar".to_owned(),
            }]
        );
    }

    #[test]
    fn an_exact_provider_keeps_the_folded_ones_out_of_the_graph() {
        let check = check_dependencies(&[
            requiring(
                jar("sodium.jar", "sodium", "0.5.3"),
                &[("fabric-api", None)],
            ),
            jar("fabric-api.jar", "fabric-api", "0.92.2"),
            forge(jar("ffapi.jar", "fabric_api", "0.92.2")),
        ]);

        assert_eq!(check.issues, Vec::new());
        assert_eq!(
            node(&check, "sodium.jar").requires,
            names(&["fabric-api.jar"])
        );
        assert_eq!(node(&check, "ffapi.jar").required_by, Vec::<String>::new());
    }

    #[test]
    fn two_enabled_files_with_one_id_are_duplicates_unless_one_is_disabled() {
        let check = check_dependencies(&[
            jar("sodium-0.5.3.jar", "sodium", "0.5.3"),
            jar("Sodium-0.5.8.jar", "Sodium", "0.5.8"),
        ]);
        assert_eq!(
            check.issues,
            vec![DependencyIssue::Duplicate {
                id: "sodium".to_owned(),
                files: names(&["Sodium-0.5.8.jar", "sodium-0.5.3.jar"]),
            }]
        );

        let check = check_dependencies(&[
            jar("sodium-0.5.3.jar.disabled", "sodium", "0.5.3"),
            jar("sodium-0.5.8.jar", "sodium", "0.5.8"),
        ]);
        assert_eq!(check.issues, Vec::new());
    }

    #[test]
    fn a_provided_id_clashing_with_another_file_is_a_duplicate_but_nested_ones_are_not() {
        let check = check_dependencies(&[
            providing(jar("bundle.jar", "bundle", "1.0"), &["cloth-config"]),
            jar("cloth-config.jar", "cloth-config", "11.1"),
            nesting(
                jar("other.jar", "other", "1.0"),
                &[("cloth-config", "11.0", &[])],
            ),
        ]);

        assert_eq!(
            check.issues,
            vec![DependencyIssue::Duplicate {
                id: "cloth-config".to_owned(),
                files: names(&["bundle.jar", "cloth-config.jar"]),
            }]
        );
    }

    #[test]
    fn platform_ids_are_never_missing_compared_or_duplicated() {
        let check = check_dependencies(&[
            requiring(
                jar("a.jar", "a", "1.0"),
                &[
                    ("minecraft", Some("~1.20.1")),
                    ("fabricloader", Some(">=99.0")),
                    ("java", Some(">=17")),
                ],
            ),
            jar("mixinextras-a.jar", "mixinextras", "0.3.5"),
            jar("mixinextras-b.jar", "mixinextras", "0.3.6"),
        ]);

        assert_eq!(check.issues, Vec::new());
        assert_eq!(node(&check, "a.jar").requires, Vec::<String>::new());
    }

    #[test]
    fn a_disabled_requirer_raises_nothing_but_stays_in_the_graph() {
        let check = check_dependencies(&[
            requiring(
                jar("rei.jar.disabled", "roughlyenoughitems", "12.0"),
                &[("cloth-config", None), ("architectury", Some(">=99.0"))],
            ),
            jar("architectury.jar", "architectury", "9.1.12"),
        ]);

        assert_eq!(check.issues, Vec::new());
        assert_eq!(
            node(&check, "rei.jar.disabled").requires,
            names(&["architectury.jar"])
        );
        assert_eq!(
            node(&check, "architectury.jar").required_by,
            names(&["rei.jar.disabled"])
        );
    }

    #[test]
    fn issues_come_missing_first_then_versions_then_duplicates() {
        let check = check_dependencies(&[
            requiring(
                jar("a.jar", "a", "1.0"),
                &[("zeta", None), ("lib", Some(">=2.0"))],
            ),
            jar("dup-1.jar", "dup", "1.0"),
            jar("dup-2.jar", "dup", "1.0"),
            jar("lib.jar", "lib", "1.0"),
            requiring(jar("b.jar", "b", "1.0"), &[("alpha", None)]),
        ]);

        let kinds: Vec<(&str, &str)> = check
            .issues
            .iter()
            .map(|issue| match issue {
                DependencyIssue::Missing { id, .. } => ("missing", id.as_str()),
                DependencyIssue::VersionUnsatisfied { id, .. } => ("version", id.as_str()),
                DependencyIssue::Duplicate { id, .. } => ("duplicate", id.as_str()),
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("missing", "alpha"),
                ("missing", "zeta"),
                ("version", "lib"),
                ("duplicate", "dup"),
            ]
        );
    }

    #[test]
    fn nodes_keep_input_order_and_unreadable_jars_have_no_relations() {
        let check = check_dependencies(&[
            jar("b.jar", "b", "1.0"),
            unreadable("a.jar"),
            requiring(jar("c.jar", "c", "1.0"), &[("b", None)]),
        ]);

        let order: Vec<&str> = check.nodes.iter().map(|n| n.file_name.as_str()).collect();
        assert_eq!(order, ["b.jar", "a.jar", "c.jar"]);
        assert_eq!(
            node(&check, "a.jar"),
            &ModNode {
                file_name: "a.jar".to_owned(),
                enabled: true,
                mod_id: None,
                requires: Vec::new(),
                required_by: Vec::new(),
            }
        );
    }

    #[test]
    fn closures_follow_chains_in_both_directions() {
        // c 依赖 b，b 依赖 a；d 独立。
        let check = check_dependencies(&[
            jar("a.jar", "a", "1.0"),
            requiring(jar("b.jar", "b", "1.0"), &[("a", None)]),
            requiring(jar("c.jar", "c", "1.0"), &[("b", None)]),
            jar("d.jar", "d", "1.0"),
        ]);

        assert_eq!(
            check.requires_closure(["c.jar"]),
            set(&["a.jar", "b.jar", "c.jar"])
        );
        assert_eq!(
            check.requires_closure(["b.jar", "d.jar"]),
            set(&["a.jar", "b.jar", "d.jar"])
        );
        assert_eq!(
            check.required_by_closure(["a.jar"]),
            set(&["a.jar", "b.jar", "c.jar"])
        );
        assert_eq!(check.required_by_closure(["c.jar"]), set(&["c.jar"]));
    }

    #[test]
    fn closures_stop_on_cycles() {
        let check = check_dependencies(&[
            requiring(jar("a.jar", "a", "1.0"), &[("b", None)]),
            requiring(jar("b.jar", "b", "1.0"), &[("c", None)]),
            requiring(jar("c.jar", "c", "1.0"), &[("a", None)]),
            requiring(jar("d.jar", "d", "1.0"), &[("a", None)]),
        ]);

        assert_eq!(
            check.requires_closure(["a.jar"]),
            set(&["a.jar", "b.jar", "c.jar"])
        );
        assert_eq!(
            check.required_by_closure(["b.jar"]),
            set(&["a.jar", "b.jar", "c.jar", "d.jar"])
        );
    }
}
