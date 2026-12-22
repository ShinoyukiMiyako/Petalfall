use super::*;
use crate::config::PetalfallConfig;
use crate::data_format::testing::with_fixture;
use crate::instances::tests::{NEWER_STAMP, NEWER_WRITER, disk_state, own_format, write_stamp};
use crate::ledger::{Ledger, LedgerEntry, LedgerStore};
use petalfall_modplatform::ReleaseChannel;
use petalfall_release::data_format::{StampFile, StampRead, parse_stamp};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn version(loaders: &[ModLoader], game_versions: &[&str]) -> ModVersionInfo {
    ModVersionInfo {
        version_id: "IZskiJmZ".to_owned(),
        project_id: "AANobbMI".to_owned(),
        platform: Platform::Modrinth,
        name: "Sodium 0.5.3".to_owned(),
        version_number: "mc1.20.1-0.5.3".to_owned(),
        release_channel: ReleaseChannel::Release,
        game_versions: game_versions.iter().map(|v| (*v).to_owned()).collect(),
        loaders: loaders.to_vec(),
        kinds: Vec::new(),
        file_name: "sodium.jar".to_owned(),
        file_size: Some(204_800),
        sha1: Some("aabbcc".to_owned()),
        download_url: None,
        date_published: "2026-01-02T03:04:05Z".to_owned(),
        dependencies: Vec::new(),
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn unknown(reason: CompatReason) -> Compatibility {
    Compatibility::Unknown { reason }
}

fn mismatch(reason: CompatReason) -> Compatibility {
    Compatibility::Mismatch { reason }
}

/// 版本只给 `needed` 用、实例装的是 `installed` 的判定。
fn needs(needed: &[ModLoader], installed: &[ModLoader]) -> Compatibility {
    mismatch(CompatReason::LoaderMismatch {
        needed: needed.to_vec(),
        installed: installed.to_vec(),
    })
}

/// 不支持这个 MC 版本的判定。
fn off_version(mc_version: &str) -> Compatibility {
    mismatch(CompatReason::GameVersionMismatch {
        mc_version: mc_version.to_owned(),
    })
}

#[test]
fn full_metadata_hit_is_match() {
    let v = version(&[ModLoader::Fabric], &["1.20.1", "1.20.2"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["fabric"])),
        Compatibility::Match
    );
}

#[test]
fn loader_name_comparison_is_case_insensitive() {
    let v = version(&[ModLoader::NeoForge], &["1.21"]);
    assert_eq!(
        classify(&v, Some("1.21"), &names(&["NeoForge"])),
        Compatibility::Match
    );
    assert_eq!(
        classify(&v, Some("1.21"), &names(&["neo-forge"])),
        Compatibility::Match
    );
}

#[test]
fn multi_loader_version_matches_on_any_overlap() {
    // 版本同时支持 Fabric 与 Quilt，实例只有 Quilt：交集非空即通过。
    let v = version(&[ModLoader::Fabric, ModLoader::Quilt], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["quilt"])),
        Compatibility::Match
    );
}

/// Quilt 能跑 Fabric Mod：平台上只标 fabric 的版本不能因此判成不兼容。
#[test]
fn quilt_instance_runs_fabric_only_version() {
    let v = version(&[ModLoader::Fabric], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["quilt"])),
        Compatibility::Match
    );
}

/// 放行只到 Fabric：Forge 的版本照旧不兼容，原因也只说实例真正装的加载器。
#[test]
fn quilt_instance_still_rejects_forge_only_version() {
    let v = version(&[ModLoader::Forge], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["quilt"])),
        needs(&[ModLoader::Forge], &[ModLoader::Quilt])
    );
}

/// 放行是单向的：Fabric 跑不了 Quilt Mod。
#[test]
fn fabric_instance_still_rejects_quilt_only_version() {
    let v = version(&[ModLoader::Quilt], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["fabric"])),
        needs(&[ModLoader::Quilt], &[ModLoader::Fabric])
    );
}

/// 1.20.1 的 NeoForge 能跑 Forge Mod：平台上只标 forge 的版本不能因此判成不兼容，标 neoforge 的照常兼容。
#[test]
fn neoforge_1_20_1_instance_runs_forge_only_version() {
    let forge_only = version(&[ModLoader::Forge], &["1.20.1"]);
    assert_eq!(
        classify(&forge_only, Some("1.20.1"), &names(&["neoforge"])),
        Compatibility::Match
    );
    let neoforge = version(&[ModLoader::NeoForge], &["1.20.1"]);
    assert_eq!(
        classify(&neoforge, Some("1.20.1"), &names(&["neoforge"])),
        Compatibility::Match
    );
}

/// 放行只到 Forge：Fabric 的版本照旧不兼容，原因只说实例真正装的 NeoForge，不把借来的 Forge 也列进去。
#[test]
fn neoforge_1_20_1_instance_still_rejects_fabric_only_version() {
    let v = version(&[ModLoader::Fabric], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["neoforge"])),
        needs(&[ModLoader::Fabric], &[ModLoader::NeoForge])
    );
}

/// 20.2 起 NeoForge 与 Forge 分道，之后的 NeoForge 不认 Forge 的 jar。
#[test]
fn later_neoforge_instances_still_reject_forge_only_versions() {
    for mc in ["1.20.2", "1.20.4", "1.21.1"] {
        let v = version(&[ModLoader::Forge], &[mc]);
        assert_eq!(
            classify(&v, Some(mc), &names(&["neoforge"])),
            needs(&[ModLoader::Forge], &[ModLoader::NeoForge]),
            "MC {mc}"
        );
    }
}

/// 认不出 MC 版本就不知道是不是 1.20.1，不放行 Forge 的版本。
#[test]
fn neoforge_instance_of_unknown_game_version_rejects_forge_only_version() {
    let v = version(&[ModLoader::Forge], &["1.20.1"]);
    assert_eq!(
        classify(&v, None, &names(&["neoforge"])),
        needs(&[ModLoader::Forge], &[ModLoader::NeoForge])
    );
}

/// 同时装着 Forge 与 NeoForge 的实例照它自己装的判，不算借：两家的版本都兼容，Fabric 的照旧不兼容。
#[test]
fn forge_and_neoforge_instance_is_judged_by_what_it_has() {
    let both = names(&["forge", "neoforge"]);
    for loader in [ModLoader::Forge, ModLoader::NeoForge] {
        let v = version(&[loader], &["1.20.1"]);
        assert_eq!(classify(&v, Some("1.20.1"), &both), Compatibility::Match);
    }
    assert_eq!(
        classify(
            &version(&[ModLoader::Fabric], &["1.20.1"]),
            Some("1.20.1"),
            &both
        ),
        needs(
            &[ModLoader::Fabric],
            &[ModLoader::Forge, ModLoader::NeoForge]
        )
    );
    assert_eq!(
        runnable_loaders(&[ModLoader::Forge, ModLoader::NeoForge], Some("1.20.1")),
        RunnableLoaders {
            all: vec![ModLoader::Forge, ModLoader::NeoForge],
            borrowed: Vec::new(),
        }
    );
}

#[test]
fn neoforge_reads_mods_toml_until_1_20_4() {
    use ForgeDescriptor::*;
    for (loaders, mc, expected) in [
        (&["forge"][..], Some("1.20.1"), ModsToml),
        (&["forge", "optifine"], Some("1.21.1"), ModsToml),
        (&["neoforge"], Some("1.20.1"), ModsToml),
        (&["neoforge"], Some("1.20.4"), ModsToml),
        (&["neoforge"], Some("1.20.6"), NeoForgeModsToml),
        (&["neoforge"], Some("1.21.1"), NeoForgeModsToml),
        (&["neoforge"], None, NeoForgeModsToml),
        (&["fabric"], Some("1.20.1"), NeoForgeModsToml),
    ] {
        assert_eq!(
            forge_descriptor(&names(loaders), mc),
            expected,
            "{loaders:?} {mc:?}"
        );
    }
}

#[test]
fn vanilla_instance_rejects_loader_requiring_version() {
    let v = version(&[ModLoader::Forge], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &[]),
        mismatch(CompatReason::NoModLoader)
    );
}

#[test]
fn optifine_only_instance_counts_as_no_mod_loader() {
    // OptiFine 不是 Mod 加载器：应给「未安装 Mod 加载器」，而不是列出它做对比。
    let v = version(&[ModLoader::Forge], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["optifine"])),
        mismatch(CompatReason::NoModLoader)
    );
}

#[test]
fn disjoint_loaders_name_both_sides_in_reason() {
    let v = version(&[ModLoader::Fabric, ModLoader::Quilt], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["forge"])),
        needs(&[ModLoader::Fabric, ModLoader::Quilt], &[ModLoader::Forge])
    );
}

#[test]
fn loader_mismatch_wins_over_game_version_mismatch() {
    // 两维都对不上时先报加载器：加载器是更硬的门槛，换个 Mod 版本也解决不了。
    let v = version(&[ModLoader::Forge], &["1.19.2"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["fabric"])),
        needs(&[ModLoader::Forge], &[ModLoader::Fabric])
    );
}

#[test]
fn game_version_miss_reports_instance_version() {
    let v = version(&[ModLoader::Fabric], &["1.19.2", "1.19.4"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["fabric"])),
        off_version("1.20.1")
    );
}

#[test]
fn game_version_match_is_exact_not_prefix() {
    // "1.20" 与 "1.20.1" 是两个 MC 版本，前缀相同不等于兼容。
    let v = version(&[ModLoader::Fabric], &["1.20"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["fabric"])),
        off_version("1.20.1")
    );
    let snapshot = version(&[ModLoader::Fabric], &["24w14a"]);
    assert_eq!(
        classify(&snapshot, Some("24w14a"), &names(&["fabric"])),
        Compatibility::Match
    );
}

#[test]
fn missing_game_versions_is_unknown_with_reason() {
    let v = version(&[ModLoader::Fabric], &[]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["fabric"])),
        unknown(CompatReason::GameVersionsUnlisted)
    );
}

#[test]
fn missing_loaders_is_unknown_even_on_vanilla_instance() {
    // 平台没标加载器时不能反推「这是原版 Mod」，也不能反推「装不了」，只能说不知道。
    let v = version(&[], &["1.20.1"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["forge"])),
        unknown(CompatReason::LoadersUnlisted)
    );
    assert_eq!(
        classify(&v, Some("1.20.1"), &[]),
        unknown(CompatReason::LoadersUnlisted)
    );
}

#[test]
fn missing_loaders_still_rejects_wrong_game_version() {
    // 加载器缺失不该让 MC 版本这一维也失效：能判的仍要判。
    let v = version(&[], &["1.19.2"]);
    assert_eq!(
        classify(&v, Some("1.20.1"), &names(&["forge"])),
        off_version("1.20.1")
    );
}

#[test]
fn both_dimensions_missing_is_unknown() {
    let v = version(&[], &[]);
    assert!(matches!(
        classify(&v, Some("1.20.1"), &[]),
        Compatibility::Unknown { .. }
    ));
}

/// 认不出版本时只判加载器，版本维度归 Unknown——绝不拿没把握的版本号造出「不支持 MC X」。
#[test]
fn classify_without_instance_mc_version_falls_back_to_unknown() {
    let v = version(&[ModLoader::Fabric], &["1.20.1"]);
    assert_eq!(
        classify(&v, None, &names(&["fabric"])),
        unknown(CompatReason::InstanceVersionUnknown)
    );
    // 加载器仍然照判：这一维不依赖 MC 版本。
    assert!(matches!(
        classify(&v, None, &names(&["forge"])),
        Compatibility::Mismatch { .. }
    ));
}

#[test]
fn compatibility_and_state_serialize_with_ipc_shape() {
    assert_eq!(
        serde_json::to_value(Compatibility::Match).unwrap(),
        serde_json::json!({ "kind": "match" })
    );
    assert_eq!(
        serde_json::to_value(unknown(CompatReason::LoadersUnlisted)).unwrap(),
        serde_json::json!({ "kind": "unknown", "reason": { "kind": "loaders_unlisted" } })
    );
    assert_eq!(
        serde_json::to_value(off_version("1.20.1")).unwrap(),
        serde_json::json!({
            "kind": "mismatch",
            "reason": { "kind": "game_version_mismatch", "mc_version": "1.20.1" }
        })
    );
    assert_eq!(
        serde_json::to_value(needs(
            &[ModLoader::Fabric, ModLoader::Quilt],
            &[ModLoader::NeoForge]
        ))
        .unwrap(),
        serde_json::json!({
            "kind": "mismatch",
            "reason": {
                "kind": "loader_mismatch",
                "needed": ["fabric", "quilt"],
                "installed": ["neoforge"]
            }
        })
    );
    for (state, name) in [
        (MatchState::Compatible, "compatible"),
        (MatchState::Maybe, "maybe"),
        (MatchState::Installed, "installed"),
        (MatchState::Incompatible, "incompatible"),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), name);
    }
}

#[test]
fn instance_match_serializes_with_ipc_field_names() {
    let entry = InstanceMatch {
        version_id: "1.20.1-fabric".to_owned(),
        mc_version: Some("1.20.1".to_owned()),
        loaders: names(&["fabric"]),
        state: MatchState::Installed,
        compatibility: Compatibility::Match,
        best_version: Some(version(&[ModLoader::Fabric], &["1.20.1"])),
        installed: Some(InstalledCopy {
            file_name: "sodium.jar".to_owned(),
            version_id: "old".to_owned(),
            version_number: None,
            world: None,
        }),
        world_copies: None,
        shader_loader: None,
        bridge: None,
    };
    let json = serde_json::to_value(&entry).unwrap();
    assert_eq!(json["version_id"], "1.20.1-fabric");
    assert_eq!(json["mc_version"], "1.20.1");
    assert_eq!(json["loaders"][0], "fabric");
    assert_eq!(json["state"], "installed");
    assert_eq!(json["compatibility"]["kind"], "match");
    assert_eq!(json["best_version"]["version_id"], "IZskiJmZ");
    assert_eq!(json["installed"]["file_name"], "sodium.jar");
    assert_eq!(json["installed"]["version_id"], "old");
    assert_eq!(json["installed"]["version_number"], serde_json::Value::Null);
    assert_eq!(json["shader_loader"], serde_json::Value::Null);
    // 键始终在：Mod 没有存档，给 null 而不是省掉。
    assert_eq!(json["installed"]["world"], serde_json::Value::Null);
    assert!(json["installed"].as_object().unwrap().contains_key("world"));
}

// ---- 择优与实例事实抽取 ----

/// 造一个指定发布年份的版本，其余维度由调用方给定。择优只关心相对新旧，年份足以区分。
fn dated(id: &str, year: u16, loaders: &[ModLoader], mc: &[&str]) -> ModVersionInfo {
    ModVersionInfo {
        version_id: id.to_owned(),
        date_published: format!("{year}-06-01T00:00:00Z"),
        file_name: format!("{id}.jar"),
        ..version(loaders, mc)
    }
}

#[test]
fn pick_best_takes_newest_matching_version_not_merely_first_compatible() {
    let versions = vec![
        dated("newest", 2026, &[ModLoader::Fabric], &["1.20.1"]),
        dated("older", 2025, &[ModLoader::Fabric], &["1.20.1"]),
    ];
    let (compat, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.20.1"),
        &names(&["fabric"]),
    );
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "newest");
}

/// 带版本号的 [`dated`]：两个版本是不是同一发布的不同构建，看的就是版本号。
fn release(
    id: &str,
    number: &str,
    year: u16,
    loaders: &[ModLoader],
    mc: &[&str],
) -> ModVersionInfo {
    ModVersionInfo {
        version_number: number.to_owned(),
        ..dated(id, year, loaders, mc)
    }
}

/// 落位矩阵给这个实例挑中的版本。
fn best_for(versions: &[ModVersionInfo], mc: &str, loader: &str) -> Option<String> {
    pick_best(ResourceType::Mod, versions, Some(mc), &names(&[loader]))
        .1
        .map(|version| version.version_id)
}

/// 真实数据：AppleSkin 在 1.20.1 上只有最老的 2.5.0 还标着 quilt。带 quilt 标不是优先的理由，否则
/// Quilt 实例永远退回这个旧版。
#[test]
fn quilt_instance_takes_the_newest_fabric_build_over_an_older_quilt_tagged_release() {
    use ModLoader::{Fabric, Forge, Quilt};
    let versions = vec![
        release("2.5.2", "2.5.2+mc1.20.1", 2026, &[Fabric], &["1.20.1"]),
        release(
            "2.5.1",
            "2.5.1+mc1.20",
            2025,
            &[Fabric],
            &["1.20", "1.20.1"],
        ),
        release("forge", "2.5.1+mc1.20.1", 2024, &[Forge], &["1.20.1"]),
        release(
            "2.5.0",
            "2.5.0+mc1.20",
            2023,
            &[Fabric, Quilt],
            &["1.20", "1.20.1"],
        ),
    ];
    assert_eq!(
        best_for(&versions, "1.20.1", "quilt").as_deref(),
        Some("2.5.2")
    );
}

/// 同一发布分加载器各传一份时 Quilt 实例拿 quilt 那份，哪怕 fabric 那份传得晚。版本号的写法都取自
/// 平台上的真实工程。更旧的发布不受影响。
#[test]
fn quilt_instance_takes_the_quilt_build_of_the_same_release() {
    use ModLoader::{Fabric, Quilt};
    for (fabric, quilt) in [
        ("3.11.8", "3.11.8"),
        ("3.2.0-fabric", "3.2.0-quilt"),
        ("1.16.1_fabric", "1.16.1_quilt"),
        ("fabric-2.6.27+26.3", "quilt-2.6.27+26.3"),
        ("1.20-0.8.6-fabric", "1.20-0.8.6-quilt"),
        ("6.3.29+1.19.2+fabric", "6.3.29+1.19.2+quilt"),
        ("1.1.0+1.20.1", "1.1.0+1.20.1-quilt"),
        ("7.5.3+1.20.1-Fabric", "7.5.3+1.20.1-Quilt"),
        // CurseForge 的版本号是文件名，字样在末尾时连着扩展名。
        ("examplemod-2.1.0-fabric.jar", "examplemod-2.1.0-quilt.jar"),
        ("examplemod-2.1.0.jar", "examplemod-2.1.0-quilt.jar"),
        ("ExampleMod-2.1.0-Fabric.JAR", "ExampleMod-2.1.0-Quilt.JAR"),
    ] {
        let versions = vec![
            release("fabric", fabric, 2026, &[Fabric], &["1.20.1"]),
            release("quilt", quilt, 2025, &[Quilt], &["1.20.1"]),
            release("older", "0.9.0", 2024, &[Fabric], &["1.20.1"]),
        ];
        assert_eq!(
            best_for(&versions, "1.20.1", "quilt").as_deref(),
            Some("quilt"),
            "{fabric} 与 {quilt} 是同一发布"
        );
    }
}

/// 版本号不同就是两个发布：更新的 fabric 构建不让位给旧发布的 quilt 构建。
#[test]
fn quilt_preference_stops_at_the_release_boundary() {
    use ModLoader::{Fabric, Quilt};
    let versions = vec![
        release("fabric", "2.0.1+fabric", 2026, &[Fabric], &["1.20.1"]),
        release("quilt", "2.0.0+quilt", 2025, &[Quilt], &["1.20.1"]),
    ];
    assert_eq!(
        best_for(&versions, "1.20.1", "quilt").as_deref(),
        Some("fabric")
    );
}

/// 两者都标的那份同样是 quilt 构建；Fabric 实例不受影响，照旧取最新。
#[test]
fn quilt_preference_counts_multi_loader_builds_and_leaves_fabric_instances_alone() {
    use ModLoader::{Fabric, Quilt};
    let versions = vec![
        release("fabric", "2.0.0+fabric", 2026, &[Fabric], &["1.20.1"]),
        release("both", "2.0.0+quilt", 2025, &[Fabric, Quilt], &["1.20.1"]),
    ];
    assert_eq!(
        best_for(&versions, "1.20.1", "quilt").as_deref(),
        Some("both")
    );
    assert_eq!(
        best_for(&versions, "1.20.1", "fabric").as_deref(),
        Some("fabric")
    );
}

/// quilt 构建不支持实例的 MC 版本时顶替不了：fabric 构建仍是这个实例能用的最新版。
#[test]
fn quilt_build_for_another_game_version_leaves_the_fabric_build_in_place() {
    use ModLoader::{Fabric, Quilt};
    let versions = vec![
        release(
            "fabric",
            "2.0.0+fabric",
            2026,
            &[Fabric],
            &["1.20.1", "1.20.2"],
        ),
        release("quilt", "2.0.0+quilt", 2025, &[Quilt], &["1.20.1"]),
    ];
    assert_eq!(
        best_for(&versions, "1.20.2", "quilt").as_deref(),
        Some("fabric")
    );
}

/// 1.20.1 的 NeoForge 实例上，同一发布分 forge、neoforge 各传一份时拿 neoforge 那份，哪怕 forge 那份传得晚。
#[test]
fn neoforge_1_20_1_instance_takes_the_neoforge_build_of_the_same_release() {
    use ModLoader::{Forge, NeoForge};
    for (forge, neoforge) in [
        ("1.4.0-forge", "1.4.0-neoforge"),
        ("forge-1.20.1-2.1.0", "neoforge-1.20.1-2.1.0"),
        ("2.1.0+1.20.1", "2.1.0+1.20.1-neoforge"),
        ("1.20.1-Forge-3.2.0", "1.20.1-NeoForge-3.2.0"),
        (
            "jei-1.20.1-forge-15.2.0.27.jar",
            "jei-1.20.1-neoforge-15.2.0.27.jar",
        ),
        (
            "examplemod-2.1.0-forge.jar",
            "examplemod-2.1.0-neoforge.jar",
        ),
        (
            "ExampleMod-2.1.0-Forge.JAR",
            "ExampleMod-2.1.0-NeoForge.jar",
        ),
    ] {
        let versions = vec![
            release("forge", forge, 2026, &[Forge], &["1.20.1"]),
            release("neoforge", neoforge, 2025, &[NeoForge], &["1.20.1"]),
            release("older", "0.9.0", 2024, &[Forge], &["1.20.1"]),
        ];
        assert_eq!(
            best_for(&versions, "1.20.1", "neoforge").as_deref(),
            Some("neoforge"),
            "{forge} 与 {neoforge} 是同一发布"
        );
    }
}

/// 偏好只在同一发布内：更新的 forge 构建不让位给旧发布的 neoforge 构建，只有 forge 构建时就用它。
#[test]
fn neoforge_1_20_1_instance_keeps_the_newest_release_and_falls_back_to_forge_builds() {
    use ModLoader::{Forge, NeoForge};
    let versions = vec![
        release("forge", "2.0.1-forge", 2026, &[Forge], &["1.20.1"]),
        release("neoforge", "2.0.0-neoforge", 2025, &[NeoForge], &["1.20.1"]),
    ];
    assert_eq!(
        best_for(&versions, "1.20.1", "neoforge").as_deref(),
        Some("forge")
    );
    let forge_only = vec![
        release("newer", "2.0.1-forge", 2026, &[Forge], &["1.20.1"]),
        release("older", "2.0.0-forge", 2025, &[Forge], &["1.20.1"]),
    ];
    assert_eq!(
        best_for(&forge_only, "1.20.1", "neoforge").as_deref(),
        Some("newer")
    );
}

/// 同时装着 Forge 与 NeoForge 的实例不算借 Forge，不换位：照旧取最新的那份。
#[test]
fn neoforge_preference_leaves_forge_and_neoforge_instances_alone() {
    use ModLoader::{Forge, NeoForge};
    let versions = vec![
        release("forge", "1.4.0-forge", 2026, &[Forge], &["1.20.1"]),
        release("neoforge", "1.4.0-neoforge", 2025, &[NeoForge], &["1.20.1"]),
    ];
    let (_, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.20.1"),
        &names(&["forge", "neoforge"]),
    );
    assert_eq!(best.unwrap().version_id, "forge");
}

/// 指定发布时间的 [`release`]，标的 MC 版本是 1.20.1。
fn uploaded(id: &str, date: &str, loaders: &[ModLoader]) -> ModVersionInfo {
    ModVersionInfo {
        date_published: date.to_owned(),
        ..release(id, id, 2026, loaders, &["1.20.1"])
    }
}

fn ids(versions: &[&ModVersionInfo]) -> Vec<String> {
    versions.iter().map(|v| v.version_id.clone()).collect()
}

/// 作者先发了新版、回头给旧发布补传被借那一家的构建：补传那份排回它的自家构建后面，不把旧发布的自家构建提到
/// 更新的发布前面，挑中的是更新的发布。
#[test]
fn a_late_upload_for_an_older_release_does_not_outrank_a_newer_release() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    for (borrowed, own, instance) in [(Forge, NeoForge, "neoforge"), (Fabric, Quilt, "quilt")] {
        let (b, o) = (borrowed.modrinth_facet(), own.modrinth_facet());
        let late = format!("1.5.0-{b}");
        let newer = format!("1.6.0-{o}");
        let older = format!("1.5.0-{o}");
        let versions = vec![
            uploaded(&late, "2026-04-01T00:00:00Z", &[borrowed]),
            uploaded(&newer, "2026-03-01T00:00:00Z", &[own]),
            uploaded(&older, "2026-02-01T00:00:00Z", &[own]),
        ];
        assert_eq!(best_for(&versions, "1.20.1", instance), Some(newer.clone()));

        let mut ordered: Vec<&ModVersionInfo> = versions.iter().collect();
        prefer_own_builds(
            &mut ordered,
            &runnable_loaders(&[own], Some("1.20.1")).borrowed,
        );
        assert_eq!(ids(&ordered), [newer, older, late]);
    }
}

/// 没有孪生的构建保持传入的先后；同一发布的两份构建排在一起，按最早传上来的那份定位置。
#[test]
fn prefer_own_builds_keeps_unrelated_builds_in_place() {
    use ModLoader::{Forge, NeoForge};
    let versions = [
        uploaded("2.0.0-forge", "2026-05-01T00:00:00Z", &[Forge]),
        uploaded("1.4.0-forge", "2026-04-01T00:00:00Z", &[Forge]),
        uploaded("1.9.0-neoforge", "2026-03-01T00:00:00Z", &[NeoForge]),
        uploaded("1.8.0-forge", "2026-02-01T00:00:00Z", &[Forge]),
        uploaded("1.4.0-neoforge", "2026-01-01T00:00:00Z", &[NeoForge]),
        uploaded("undated-forge", "", &[Forge]),
    ];
    let mut ordered: Vec<&ModVersionInfo> = versions.iter().collect();
    prefer_own_builds(
        &mut ordered,
        &runnable_loaders(&[NeoForge], Some("1.20.1")).borrowed,
    );
    assert_eq!(
        ids(&ordered),
        [
            "2.0.0-forge",
            "1.9.0-neoforge",
            "1.8.0-forge",
            "1.4.0-neoforge",
            "1.4.0-forge",
            "undated-forge",
        ]
    );

    // 没借的实例不动。
    let mut untouched: Vec<&ModVersionInfo> = versions.iter().collect();
    prefer_own_builds(
        &mut untouched,
        &runnable_loaders(&[Forge, NeoForge], Some("1.20.1")).borrowed,
    );
    assert_eq!(ids(&untouched), ids(&versions.iter().collect::<Vec<_>>()));
}

/// 认同一发布要去掉字样后各段相同，且其中有一段像 Mod 自己的版本号：只剩 MC 版本、或什么都不剩的不算，
/// 那是每个发布都一样的几段。
#[test]
fn twins_need_a_mod_version_besides_the_game_version() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    let build = |loader: ModLoader, number: &str, mc: &[&str]| ModVersionInfo {
        version_number: number.to_owned(),
        ..version(&[loader], mc)
    };
    let mc = ["1.20.1"];
    for (borrowed, own, twin) in [
        ((Fabric, "1.4.0-fabric"), (Quilt, "1.4.0-quilt"), true),
        ((Fabric, "fabric-1.4.0"), (Quilt, "quilt-1.4.0"), true),
        ((Fabric, "1.4.0"), (Quilt, "1.4.0+quilt"), true),
        ((Fabric, "1.16.1_fabric"), (Quilt, "1.16.1_quilt"), true),
        ((Forge, "1.4.0-forge"), (NeoForge, "1.4.0-neoforge"), true),
        ((Forge, "v1.4.0-forge"), (NeoForge, "v1.4.0-neoforge"), true),
        (
            (Forge, "examplemod-2.1.0-forge.jar"),
            (NeoForge, "examplemod-2.1.0-neoforge.jar"),
            true,
        ),
        (
            (Forge, "examplemod-1.20.1-2.1.0-forge.jar"),
            (NeoForge, "examplemod-1.20.1-2.1.0-neoforge.jar"),
            true,
        ),
        (
            (Forge, "examplemod-1.20.1-forge.jar"),
            (NeoForge, "examplemod-1.20.1-neoforge.jar"),
            false,
        ),
        (
            (Fabric, "examplemod-1.20.1-fabric.jar"),
            (Quilt, "examplemod-1.20.1-quilt.jar"),
            false,
        ),
        (
            (Forge, "examplemod-1.20-forge.jar"),
            (NeoForge, "examplemod-1.20-neoforge.jar"),
            false,
        ),
        (
            (Forge, "examplemod-1.20.x-forge.jar"),
            (NeoForge, "examplemod-1.20.X-neoforge.jar"),
            false,
        ),
        (
            (Forge, "examplemod-mc1.20.1-forge.jar"),
            (NeoForge, "examplemod-mc1.20.1-neoforge.jar"),
            false,
        ),
        (
            (Forge, "examplemod-forge.jar"),
            (NeoForge, "examplemod-neoforge.jar"),
            false,
        ),
        (
            (Forge, "examplemod-7-forge.jar"),
            (NeoForge, "examplemod-7-neoforge.jar"),
            false,
        ),
        ((Forge, "1.4.0-forge"), (NeoForge, "1.5.0-neoforge"), false),
    ] {
        let (other, own_build) = (build(borrowed.0, borrowed.1, &mc), build(own.0, own.1, &mc));
        assert_eq!(
            is_borrowed_twin(&other, &own_build),
            twin,
            "{} 与 {}",
            borrowed.1,
            own.1
        );
        assert!(
            !is_borrowed_twin(&own_build, &other),
            "{} 不是给被借那一家传的",
            own.1
        );
    }

    // 只有其中一份声明了的 MC 版本同样不算 Mod 版本号；两份都没声明时它就是 Mod 版本号。
    let wider = |loader: ModLoader, number: &str| build(loader, number, &["1.20.1", "1.20.2"]);
    let fabric = build(Fabric, "1.20.2-fabric", &mc);
    let quilt = build(Quilt, "1.20.2-quilt", &mc);
    assert!(!is_borrowed_twin(&wider(Fabric, "1.20.2-fabric"), &quilt));
    assert!(!is_borrowed_twin(&fabric, &wider(Quilt, "1.20.2-quilt")));
    assert!(is_borrowed_twin(&fabric, &quilt));
}

/// 版本号与 MC 版本都由调用方给的 [`uploaded`]：同一版本号的几份构建靠 `id` 区分。
fn uploaded_for(
    id: &str,
    number: &str,
    date: &str,
    loaders: &[ModLoader],
    mc: &[&str],
) -> ModVersionInfo {
    ModVersionInfo {
        version_number: number.to_owned(),
        game_versions: mc.iter().map(|v| (*v).to_owned()).collect(),
        ..uploaded(id, date, loaders)
    }
}

/// 版本号不带 MC 版本的工程：只支持 1.21.1 的 2.0.0 自家构建与回移到 1.20.1 的 2.0.0 被借构建跑不到同一个 MC
/// 版本上，不算同一发布。回移那份照它自己的上传时间排在 1.9.1 前面，1.20.1 的实例挑中它。
#[test]
fn a_same_numbered_build_for_another_game_version_is_not_a_twin() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    for (borrowed, own, instance) in [(Forge, NeoForge, "neoforge"), (Fabric, Quilt, "quilt")] {
        let (b, o) = (borrowed.modrinth_facet(), own.modrinth_facet());
        let build = |number: String, date: &str, loader: ModLoader, mc: &str| {
            uploaded_for(&number, &number, date, &[loader], &[mc])
        };
        let versions = vec![
            build(
                format!("2.0.0-{b}"),
                "2026-03-01T00:00:00Z",
                borrowed,
                "1.20.1",
            ),
            build(
                format!("1.9.1-{b}"),
                "2026-02-01T00:00:00Z",
                borrowed,
                "1.20.1",
            ),
            build(format!("2.0.0-{o}"), "2026-01-15T00:00:00Z", own, "1.21.1"),
        ];
        assert_eq!(
            best_for(&versions, "1.20.1", instance),
            Some(format!("2.0.0-{b}"))
        );
        assert!(!is_borrowed_twin(&versions[0], &versions[2]));
        assert_eq!(
            release_dates(&versions),
            [
                "2026-03-01T00:00:00Z",
                "2026-02-01T00:00:00Z",
                "2026-01-15T00:00:00Z"
            ]
        );
    }
}

/// 两份构建声明的 MC 版本有交集、或有一份没声明时照旧是同一发布：补传那份取它自家构建的时间。
#[test]
fn twins_sharing_a_game_version_or_missing_one_still_pair() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    let none: &[&str] = &[];
    for (borrowed, own) in [(Forge, NeoForge), (Fabric, Quilt)] {
        let (b, o) = (borrowed.modrinth_facet(), own.modrinth_facet());
        for (borrowed_mc, own_mc) in [
            (&["1.20.1", "1.20.2"][..], &["1.20.1"][..]),
            (&["1.20.1"][..], &["1.19.4", "1.20.1"][..]),
            (none, &["1.20.1"][..]),
            (&["1.20.1"][..], none),
        ] {
            let late = uploaded_for(
                "late",
                &format!("1.5.0-{b}"),
                "2026-04-01T00:00:00Z",
                &[borrowed],
                borrowed_mc,
            );
            let own_build = uploaded_for(
                "own",
                &format!("1.5.0-{o}"),
                "2026-02-01T00:00:00Z",
                &[own],
                own_mc,
            );
            assert!(
                is_borrowed_twin(&late, &own_build),
                "{borrowed_mc:?} 与 {own_mc:?}"
            );
            assert_eq!(
                release_dates(&[late, own_build]),
                ["2026-02-01T00:00:00Z"; 2],
                "{borrowed_mc:?} 与 {own_mc:?}"
            );
        }
    }
}

/// 每个发布都叫 1.0 时版本号认不出哪两份是同一发布，六份构建各按自己的上传时间算。全配上的话三个发布的时间都
/// 塌到最早那份上，装着 2 月那份自家构建时，3 月的新发布比不出更新。
#[test]
fn builds_sharing_one_number_across_releases_keep_their_own_times() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    let dates = [
        "2026-03-01T00:01:00Z",
        "2026-03-01T00:00:00Z",
        "2026-02-01T00:01:00Z",
        "2026-02-01T00:00:00Z",
        "2026-01-01T00:01:00Z",
        "2026-01-01T00:00:00Z",
    ];
    for (borrowed, own) in [(Forge, NeoForge), (Fabric, Quilt)] {
        let versions: Vec<ModVersionInfo> = dates
            .iter()
            .enumerate()
            .map(|(at, date)| {
                let loader = if at % 2 == 0 { borrowed } else { own };
                let number = format!("1.0-{}", loader.modrinth_facet());
                uploaded_for(&format!("r{at}"), &number, date, &[loader], &["1.20.1"])
            })
            .collect();
        assert_eq!(release_dates(&versions), dates);
    }
}

/// 作者用同一个版本号重传了修正构建：被借那份能配上两份自家构建，认不出哪份与它同一发布，三份各按自己的上传时间
/// 算，重传的那份比先传的新。只有一对一时照旧取最早的那份。
#[test]
fn a_reuploaded_build_keeps_its_own_time() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    for (borrowed, own) in [(Forge, NeoForge), (Fabric, Quilt)] {
        let (b, o) = (borrowed.modrinth_facet(), own.modrinth_facet());
        let build = |id: &str, number: String, date: &str, loader: ModLoader| {
            uploaded_for(id, &number, date, &[loader], &["1.20.1"])
        };
        let reupload = build(
            "reupload",
            format!("2.1.0-{o}"),
            "2026-01-10T00:00:00Z",
            own,
        );
        let first = build("first", format!("2.1.0-{o}"), "2026-01-01T00:01:00Z", own);
        let other = build(
            "other",
            format!("2.1.0-{b}"),
            "2026-01-01T00:00:00Z",
            borrowed,
        );
        assert_eq!(
            release_dates(&[reupload, first.clone(), other.clone()]),
            [
                "2026-01-10T00:00:00Z",
                "2026-01-01T00:01:00Z",
                "2026-01-01T00:00:00Z"
            ]
        );
        assert_eq!(release_dates(&[first, other]), ["2026-01-01T00:00:00Z"; 2]);
    }
}

/// 同号的自家构建分属不同 MC 版本时，数的只是能配的：被借构建只能与同在 1.20.1 上的那份配，照旧是同一发布，
/// 与按 1.20.1 筛过的列表配得一样，1.20.1 的实例拿自家那份。
#[test]
fn a_same_numbered_build_for_another_game_version_does_not_block_a_twin() {
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    for (borrowed, own, instance) in [(Forge, NeoForge, "neoforge"), (Fabric, Quilt, "quilt")] {
        let (b, o) = (borrowed.modrinth_facet(), own.modrinth_facet());
        let late = uploaded_for(
            "late",
            &format!("2.0.0-{b}"),
            "2026-03-01T00:00:00Z",
            &[borrowed],
            &["1.20.1"],
        );
        let own_build = uploaded_for(
            "own",
            &format!("2.0.0-{o}"),
            "2026-02-01T00:00:00Z",
            &[own],
            &["1.20.1"],
        );
        let newer_game = uploaded_for(
            "newer-game",
            &format!("2.0.0-{o}"),
            "2026-01-15T00:00:00Z",
            &[own],
            &["1.21.1"],
        );
        let all = [late.clone(), own_build.clone(), newer_game];
        assert_eq!(
            release_dates(&all),
            [
                "2026-02-01T00:00:00Z",
                "2026-02-01T00:00:00Z",
                "2026-01-15T00:00:00Z"
            ]
        );
        assert_eq!(
            release_dates(&[late, own_build]),
            ["2026-02-01T00:00:00Z"; 2]
        );
        assert_eq!(best_for(&all, "1.20.1", instance).as_deref(), Some("own"));
    }
}

/// 工程压根没有这个 MC 版本的文件时，说「需要 NeoForge」等于让玩家去换加载器，换了也没得装。
#[test]
fn pick_best_reports_the_game_version_when_the_project_never_covers_it() {
    let versions = vec![
        dated("newest", 2026, &[ModLoader::NeoForge], &["1.21.1"]),
        dated("older", 2025, &[ModLoader::Fabric], &["1.20.1"]),
    ];
    let (compat, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.12.2"),
        &names(&["forge"]),
    );
    assert_eq!(compat, off_version("1.12.2"));
    assert_eq!(best, None);
}

/// 这个 MC 版本有文件、只是加载器不对：换加载器才有用，原因仍说加载器。
#[test]
fn pick_best_keeps_the_loader_reason_when_another_loader_covers_the_game_version() {
    let versions = vec![
        dated("newest", 2026, &[ModLoader::NeoForge], &["1.21.1"]),
        dated("older", 2025, &[ModLoader::Fabric], &["1.12.2"]),
    ];
    let (compat, _) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.12.2"),
        &names(&["forge"]),
    );
    assert_eq!(compat, needs(&[ModLoader::NeoForge], &[ModLoader::Forge]));
}

/// 平台没标 MC 版本的不算「确实没有」：版本维度说不准，就别改口。
#[test]
fn pick_best_does_not_claim_a_game_version_gap_from_unlabelled_versions() {
    let versions = vec![dated("newest", 2026, &[ModLoader::NeoForge], &[])];
    let (compat, _) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.12.2"),
        &names(&["forge"]),
    );
    assert_eq!(compat, needs(&[ModLoader::NeoForge], &[ModLoader::Forge]));
}

#[test]
fn pick_best_skips_newer_mismatches_to_reach_a_match() {
    let versions = vec![
        dated("too-new", 2026, &[ModLoader::Fabric], &["1.21"]),
        dated("fits", 2025, &[ModLoader::Fabric], &["1.20.1"]),
    ];
    let (compat, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.20.1"),
        &names(&["fabric"]),
    );
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "fits");
}

#[test]
fn pick_best_prefers_certain_match_over_newer_unknown() {
    // 元数据缺失的新版只是「可能可行」，确定能装的旧版才是更该默认选中的那个。
    let versions = vec![
        dated("no-metadata", 2026, &[], &[]),
        dated("certain", 2025, &[ModLoader::Fabric], &["1.20.1"]),
    ];
    let (compat, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.20.1"),
        &names(&["fabric"]),
    );
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "certain");
}

#[test]
fn pick_best_falls_back_to_newest_unknown_with_its_reason() {
    let versions = vec![
        dated("wrong-mc", 2026, &[ModLoader::Fabric], &["1.21"]),
        dated("no-loaders", 2025, &[], &["1.20.1"]),
        dated("older-unknown", 2024, &[ModLoader::Fabric], &[]),
    ];
    let (compat, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.20.1"),
        &names(&["fabric"]),
    );
    assert_eq!(compat, unknown(CompatReason::LoadersUnlisted));
    // 软提示也要给最新的那个候选。
    assert_eq!(best.unwrap().version_id, "no-loaders");
}

#[test]
fn pick_best_reports_newest_versions_reason_when_all_mismatch() {
    let versions = vec![
        dated("newest", 2026, &[ModLoader::Fabric], &["1.21"]),
        dated("ancient", 2019, &[ModLoader::Forge], &["1.12.2"]),
    ];
    let (compat, best) = pick_best(
        ResourceType::Mod,
        &versions,
        Some("1.20.1"),
        &names(&["fabric"]),
    );
    assert_eq!(compat, off_version("1.20.1"));
    // 不兼容时不给候选版本：让 UI 无从把一个装不上的版本渲染成可安装项。
    assert!(best.is_none());
}

#[test]
fn pick_best_on_empty_version_list_states_the_project_has_none() {
    let (compat, best) = pick_best(ResourceType::Mod, &[], Some("1.20.1"), &names(&["fabric"]));
    assert_eq!(compat, mismatch(CompatReason::NoVersions));
    assert!(best.is_none());
}

#[test]
fn resources_are_judged_by_game_version_alone() {
    // 标了 Forge 的资源包文件：原版实例、Fabric 实例照样能用
    let tagged = version(&[ModLoader::Forge], &["1.20.1"]);
    for loaders in [names(&[]), names(&["fabric"]), names(&["optifine"])] {
        for kind in [
            ResourceType::ResourcePack,
            ResourceType::Shader,
            ResourceType::DataPack,
        ] {
            assert_eq!(
                judge(kind, &tagged, Some("1.20.1"), &loaders),
                Compatibility::Match
            );
        }
    }
    // 没标加载器不是「拿不准」：资源根本不看这一维
    let bare = version(&[], &["1.20.1"]);
    assert_eq!(
        judge(ResourceType::ResourcePack, &bare, Some("1.20.1"), &[]),
        Compatibility::Match
    );
    assert_eq!(
        judge(
            ResourceType::Mod,
            &bare,
            Some("1.20.1"),
            &names(&["fabric"])
        ),
        unknown(CompatReason::LoadersUnlisted)
    );
    // 同一个版本按 Mod 判仍然要加载器对上
    assert_eq!(
        judge(
            ResourceType::Mod,
            &tagged,
            Some("1.20.1"),
            &names(&["fabric"])
        ),
        needs(&[ModLoader::Forge], &[ModLoader::Fabric])
    );
}

#[test]
fn game_version_dimension_keeps_its_three_outcomes() {
    assert_eq!(
        classify_game_version(&version(&[], &["1.20.1", "1.20.2"]), Some("1.20.2")),
        Compatibility::Match
    );
    assert_eq!(
        classify_game_version(&version(&[], &["1.20.1"]), Some("1.19.2")),
        off_version("1.19.2")
    );
    assert_eq!(
        classify_game_version(&version(&[], &[]), Some("1.20.1")),
        unknown(CompatReason::GameVersionsUnlisted)
    );
    assert_eq!(
        classify_game_version(&version(&[], &["1.20.1"]), None),
        unknown(CompatReason::InstanceVersionUnknown)
    );
}

#[test]
fn pick_best_for_resource_takes_newest_fitting_game_version() {
    let versions = vec![
        dated("too-new", 2026, &[], &["1.21"]),
        dated("fits", 2025, &[], &["1.20.1"]),
        dated("older", 2024, &[], &["1.20.1"]),
    ];
    let (compat, best) = pick_best(ResourceType::Shader, &versions, Some("1.20.1"), &[]);
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "fits");
}

/// 同一工程下平台标明是别种资源的版本不是候选：数据包不挑更新的资源包版本，反过来也一样；只有别种资源的版本时
/// 没有可装的。没标种类的（CurseForge）照常算。
#[test]
fn pick_best_skips_versions_tagged_as_another_kind() {
    let tagged = |id: &str, year: u16, kinds: &[ResourceType]| ModVersionInfo {
        kinds: kinds.to_vec(),
        ..dated(id, year, &[], &["1.20.1"])
    };
    let versions = vec![
        tagged("resource-pack", 2026, &[ResourceType::ResourcePack]),
        tagged("data-pack", 2025, &[ResourceType::DataPack]),
        tagged("mod", 2024, &[ResourceType::Mod]),
    ];
    let best_of = |resource_type| {
        let (compat, best) = pick_best(resource_type, &versions, Some("1.20.1"), &[]);
        (compat, best.map(|version| version.version_id))
    };
    assert_eq!(
        best_of(ResourceType::DataPack),
        (Compatibility::Match, Some("data-pack".to_owned()))
    );
    assert_eq!(
        best_of(ResourceType::ResourcePack),
        (Compatibility::Match, Some("resource-pack".to_owned()))
    );
    assert_eq!(
        best_of(ResourceType::Shader),
        (mismatch(CompatReason::NoVersions), None)
    );

    let untagged = vec![dated("untagged", 2026, &[], &["1.20.1"])];
    let (compat, best) = pick_best(ResourceType::DataPack, &untagged, Some("1.20.1"), &[]);
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "untagged");
}

#[test]
fn pinned_version_is_judged_alone() {
    let v = dated("pinned", 2020, &[ModLoader::Forge], &["1.20.1"]);
    let (compat, best) = judge_pinned(ResourceType::Mod, &v, Some("1.20.1"), &names(&["fabric"]));
    assert_eq!(compat, needs(&[ModLoader::Forge], &[ModLoader::Fabric]));
    assert!(best.is_none());
    let (compat, best) = judge_pinned(ResourceType::Mod, &v, Some("1.20.1"), &names(&["forge"]));
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "pinned");
}

/// 用一段版本 JSON 造出发现结果（路径不参与本组断言，取占位值）。
fn discovered(id: &str, json: &str) -> DiscoveredVersion {
    let parsed = petalfall_version::VersionJson::from_json_str(json).expect("测试版本 JSON 合法");
    let loaders = petalfall_version::detect_loaders(&parsed);
    let dir = std::path::PathBuf::from("versions").join(id);
    DiscoveredVersion {
        id: id.to_owned(),
        json_path: dir.join(format!("{id}.json")),
        jar_path: dir.join(format!("{id}.jar")),
        dir,
        json: parsed,
        loaders,
    }
}

/// 真实 NeoForge 实例的库里有 net.minecraftforge 组的工具库：Forge 专用的版本仍要判不兼容，同一版本
/// 三个加载器各发一个文件时也只能选 NeoForge 那个。NeoForge 跳过 Forge 的 jar，前置就等于没装。
#[test]
fn neoforge_instance_with_forge_group_libs_never_takes_forge_files() {
    let instance = discovered(
        "nf",
        r#"{"id":"nf","type":"release","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                "arguments":{"game":["--fml.neoForgeVersion","21.1.265"],"jvm":[]},
                "libraries":[{"name":"net.neoforged:bus:8.0.5"},
                             {"name":"net.minecraftforge:srgutils:0.4.15"}]}"#,
    );
    let loaders = instance_loaders(&instance);
    assert_eq!(loaders, names(&["neoforge"]));

    let forge_only = version(&[ModLoader::Forge], &["1.21.1"]);
    assert!(matches!(
        classify(&forge_only, Some("1.21.1"), &loaders),
        Compatibility::Mismatch { .. }
    ));

    // 发布时间上 Forge 那个更新：真机上 mezz_config 就是这样被选成 Forge 版的。
    let versions = vec![
        dated("forge", 2026, &[ModLoader::Forge], &["1.21.1"]),
        dated("neoforge", 2025, &[ModLoader::NeoForge], &["1.21.1"]),
    ];
    let (compat, best) = pick_best(ResourceType::Mod, &versions, Some("1.21.1"), &loaders);
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "neoforge");
}

#[test]
fn instance_mc_version_prefers_inherits_from() {
    let v = discovered(
        "fabric-loader-0.15.11-1.20.1",
        r#"{"id":"fabric-loader-0.15.11-1.20.1","inheritsFrom":"1.20.1","type":"release",
                "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#,
    );
    assert_eq!(instance_mc_version(&v).as_deref(), Some("1.20.1"));
}

#[test]
fn instance_mc_version_reads_plain_and_blank_inherits() {
    let vanilla = discovered("1.21", r#"{"id":"1.21","type":"release"}"#);
    assert_eq!(instance_mc_version(&vanilla).as_deref(), Some("1.21"));

    // 空串不能当成有效父版本，否则该实例的 MC 版本会变成空串。
    let blank = discovered(
        "24w14a",
        r#"{"id":"24w14a","inheritsFrom":"","type":"snapshot"}"#,
    );
    assert_eq!(instance_mc_version(&blank).as_deref(), Some("24w14a"));
}

/// 自包含的整合版本 JSON（没有 inheritsFrom），实例名还带中文与括号。必须从库坐标里认出
/// 1.20.1，而不是把整个实例名当版本号：认错版本会让落位矩阵里每个实例都判「不兼容」。
#[test]
fn instance_mc_version_identifies_self_contained_forge_json() {
    let v = discovered(
        "1.20.1-Forge_47.4.20(方块日志)",
        r#"{"id":"1.20.1-Forge_47.4.20(方块日志)","type":"release",
                "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.4.20"}]}"#,
    );
    assert_eq!(instance_mc_version(&v).as_deref(), Some("1.20.1"));
}

#[test]
fn instance_loaders_are_lowercase_kind_names() {
    let v = discovered(
        "1.20.1-forge-optifine",
        r#"{"id":"1.20.1-forge-optifine","inheritsFrom":"1.20.1","type":"release",
                "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"},
                             {"name":"optifine:OptiFine:1.20.1_HD_U_I6"}]}"#,
    );
    // 探测顺序固定为 Forge 先于 OptiFine；非 Mod 加载器也如实列出，取舍交给 classify。
    assert_eq!(instance_loaders(&v), names(&["forge", "optifine"]));
    // Mod 加载器视图剔除 OptiFine。
    assert_eq!(instance_mod_loaders(&v).all, vec![ModLoader::Forge]);

    let vanilla = discovered("1.21", r#"{"id":"1.21","type":"release"}"#);
    assert!(instance_loaders(&vanilla).is_empty());
}

/// 下推过滤要带上 Fabric，否则平台先把只标 fabric 的版本筛掉，判定根本见不到它们；实例事实仍只有 quilt。
#[test]
fn quilt_instance_pushes_fabric_down_alongside_quilt() {
    let v = discovered(
        "1.20.1-quilt",
        r#"{"id":"1.20.1-quilt","inheritsFrom":"1.20.1","type":"release",
                "libraries":[{"name":"org.quiltmc:quilt-loader:0.26.0"}]}"#,
    );
    assert_eq!(
        instance_mod_loaders(&v).all,
        vec![ModLoader::Quilt, ModLoader::Fabric]
    );
    assert_eq!(instance_loaders(&v), names(&["quilt"]));
}

/// 1.20.1 的 NeoForge 47.1.106 安装器实际写出的版本 JSON：没有 `net.neoforged:forge` 坐标，也不写
/// `--fml.forgeGroup`，库清单里是 NeoForge 自己的 FML。
const NEOFORGE_1_20_1_JSON: &str = r#"{"id":"我的整合包",
        "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
        "arguments":{"game":["--launchTarget","forgeclient","--fml.forgeVersion","47.1.106",
                             "--fml.fmlVersion","47.2.2","--fml.mcVersion","1.20.1",
                             "--fml.mcpVersion","20230612.114412"],"jvm":[]},
        "libraries":[{"name":"net.neoforged.fancymodloader:loader:47.2.2"},
                     {"name":"net.neoforged.fancymodloader:earlydisplay:47.2.2"},
                     {"name":"net.minecraftforge:accesstransformers:8.0.4"},
                     {"name":"net.minecraftforge:JarJarSelector:0.3.19"}]}"#;

/// 下推过滤要带上 Forge、排在 NeoForge 后面，否则平台先把只标 forge 的版本筛掉；实例事实仍只有 neoforge。
/// 落位矩阵取的是同一份实例事实，只标 forge 的版本在这里判兼容，只标 fabric 的照旧不兼容。
#[test]
fn neoforge_1_20_1_instance_pushes_forge_down_after_neoforge() {
    let v = discovered("我的整合包", NEOFORGE_1_20_1_JSON);
    let mc = instance_mc_version(&v);
    assert_eq!(mc.as_deref(), Some("1.20.1"));
    let loaders = instance_loaders(&v);
    assert_eq!(loaders, names(&["neoforge"]));
    assert_eq!(
        instance_mod_loaders(&v).all,
        vec![ModLoader::NeoForge, ModLoader::Forge]
    );

    let versions = vec![
        dated("fabric", 2026, &[ModLoader::Fabric], &["1.20.1"]),
        dated("forge", 2025, &[ModLoader::Forge], &["1.20.1"]),
    ];
    let (compat, best) = pick_best(ResourceType::Mod, &versions, mc.as_deref(), &loaders);
    assert_eq!(compat, Compatibility::Match);
    assert_eq!(best.unwrap().version_id, "forge");
    let (compat, best) = pick_best(ResourceType::Mod, &versions[..1], mc.as_deref(), &loaders);
    assert_eq!(compat, needs(&[ModLoader::Fabric], &[ModLoader::NeoForge]));
    assert!(best.is_none());
}

/// 20.2 以后的 NeoForge、认不出 MC 版本的 NeoForge 都只下推 neoforge。
#[test]
fn other_neoforge_instances_push_down_only_neoforge() {
    let later = discovered(
        "nf-21.1.265",
        r#"{"id":"nf-21.1.265","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                "arguments":{"game":["--fml.neoForgeVersion","21.1.265","--fml.mcVersion","1.21.1",
                                     "--launchTarget","forgeclient"],"jvm":[]},
                "libraries":[{"name":"net.neoforged.fancymodloader:loader:4.0.45"},
                             {"name":"net.neoforged:bus:8.0.5"},
                             {"name":"net.minecraftforge:srgutils:0.4.15"}]}"#,
    );
    assert_eq!(instance_mc_version(&later).as_deref(), Some("1.21.1"));
    assert_eq!(instance_mod_loaders(&later).all, vec![ModLoader::NeoForge]);

    let unknown = discovered(
        "nf",
        &NEOFORGE_1_20_1_JSON
            .replace(r#""--fml.mcVersion","1.20.1","#, "")
            .replace("我的整合包", "nf"),
    );
    assert_eq!(instance_mc_version(&unknown), None);
    assert_eq!(instance_loaders(&unknown), names(&["neoforge"]));
    assert_eq!(
        instance_mod_loaders(&unknown).all,
        vec![ModLoader::NeoForge]
    );
}

// ---- 实例匹配矩阵（端到端，平台走本地 mock）----

/// 各加载器的特征库坐标，[`petalfall_version::detect_loaders`] 据此识别实例装了什么。
const FABRIC_LIB: &str = "net.fabricmc:fabric-loader:0.15.11";
const QUILT_LIB: &str = "org.quiltmc:quilt-loader:0.26.0";
const FORGE_LIB: &str = "net.minecraftforge:forge:1.20.1-47.2.0";

/// 在 versions/<id>/<id>.json 落一份带指定父版本与加载器库的版本 JSON。
async fn put_instance(mc: &std::path::Path, id: &str, inherits: &str, library: &str) {
    let dir = mc.join("versions").join(id);
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(
        dir.join(format!("{id}.json")),
        format!(
            r#"{{"id":"{id}","inheritsFrom":"{inherits}","type":"release","mainClass":"m",
                     "libraries":[{{"name":"{library}"}}]}}"#
        ),
    )
    .await
    .unwrap();
}

/// 给某实例写一条 sodium 的安装记录，并在其 mods 目录里落下 `disk_files` 指定的文件。
async fn put_ledger_and_disk(mc: &std::path::Path, id: &str, disk_files: &[&str]) {
    let version_dir = mc.join("versions").join(id);
    let mut ledger = Ledger::default();
    ledger.upsert(LedgerEntry {
        file_name: "sodium-0.5.jar".to_owned(),
        platform: Platform::Modrinth,
        project_id: "sodium".to_owned(),
        version_id: "new".to_owned(),
        version_number: Some("0.5".to_owned()),
        title: Some("Sodium".to_owned()),
        icon_url: None,
        sha1: None,
        installed_at: 1_754_000_000,
        installed_as_dependency_of: None,
        update_hold: None,
    });
    LedgerStore::for_version_dir(&version_dir)
        .save(&ledger)
        .await
        .unwrap();

    let mods_dir = version_dir.join("mods");
    tokio::fs::create_dir_all(&mods_dir).await.unwrap();
    for name in disk_files {
        tokio::fs::write(mods_dir.join(name), b"jar").await.unwrap();
    }
}

/// 两个版本的工程：新版支持 Fabric/Quilt + 1.20.1，旧版没标加载器、只标 1.19.2。
const SODIUM_VERSIONS: &str = r#"[
        {"id":"new","project_id":"sodium","name":"Sodium 0.5","version_number":"0.5",
         "version_type":"release","date_published":"2026-02-01T00:00:00Z",
         "game_versions":["1.20.1"],"loaders":["fabric","quilt"],
         "files":[{"hashes":{"sha1":"aa"},"url":"https://example.invalid/sodium-0.5.jar",
                   "filename":"sodium-0.5.jar","primary":true,"size":3}]},
        {"id":"old","project_id":"sodium","name":"Sodium 0.4","version_number":"0.4",
         "version_type":"release","date_published":"2025-01-01T00:00:00Z",
         "game_versions":["1.19.2"],
         "files":[{"hashes":{"sha1":"bb"},"url":"https://example.invalid/sodium-0.4.jar",
                   "filename":"sodium-0.4.jar","primary":true,"size":3}]}
    ]"#;

async fn matrix_fixture(mc: &std::path::Path) {
    // id 刻意让「不兼容/可能可行」的字典序排在「兼容」之前，逼出档位优先于字典序。
    put_instance(mc, "a-fabric-1.19.2", "1.19.2", FABRIC_LIB).await;
    put_instance(mc, "a-quilt-1.20.1", "1.20.1", QUILT_LIB).await;
    put_instance(mc, "b-fabric-1.20.1", "1.20.1", FABRIC_LIB).await;
    put_instance(mc, "c-forge-1.20.1", "1.20.1", FORGE_LIB).await;
    put_instance(mc, "d-forge-1.18.2", "1.18.2", FORGE_LIB).await;

    // 卷宗有、磁盘没有：磁盘是权威，判为未安装。
    put_ledger_and_disk(mc, "a-quilt-1.20.1", &["other.jar"]).await;
    // 卷宗与磁盘都有：已安装。
    put_ledger_and_disk(mc, "b-fabric-1.20.1", &["sodium-0.5.jar"]).await;
    // 禁用态仍算已装，只是被关掉了。
    put_ledger_and_disk(mc, "c-forge-1.20.1", &["sodium-0.5.jar.disabled"]).await;
}

fn isolated(mc: &std::path::Path, base: String) -> Petalfall {
    let mut petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        mc.to_path_buf(),
        mc.to_path_buf(),
    );
    petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
    petalfall.with_modrinth_base(base)
}

/// 真实数据的形状：新版只标 fabric，只有旧版还标着 quilt。
const APPLESKIN_VERSIONS: &str = r#"[
        {"id":"new","project_id":"appleskin","name":"AppleSkin 2.5.2","version_number":"2.5.2+mc1.20.1",
         "version_type":"release","date_published":"2026-01-24T00:00:00Z",
         "game_versions":["1.20.1"],"loaders":["fabric"],
         "files":[{"hashes":{"sha1":"aa"},"url":"https://example.invalid/appleskin-2.5.2.jar",
                   "filename":"appleskin-2.5.2.jar","primary":true,"size":3}]},
        {"id":"old","project_id":"appleskin","name":"AppleSkin 2.5.0","version_number":"2.5.0+mc1.20",
         "version_type":"release","date_published":"2023-06-08T00:00:00Z",
         "game_versions":["1.20","1.20.1"],"loaders":["fabric","quilt"],
         "files":[{"hashes":{"sha1":"bb"},"url":"https://example.invalid/appleskin-2.5.0.jar",
                   "filename":"appleskin-2.5.0.jar","primary":true,"size":3}]}
    ]"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_puts_the_fabric_only_version_on_quilt_instances() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/appleskin/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(APPLESKIN_VERSIONS))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "a-forge", "1.20.1", FORGE_LIB).await;
    put_instance(&mc, "b-quilt", "1.20.1", QUILT_LIB).await;

    let matches = isolated(&mc, server.uri())
        .match_instances(Platform::Modrinth, "appleskin", ResourceType::Mod, None)
        .await
        .unwrap();

    assert_eq!(matches[0].version_id, "b-quilt");
    assert_eq!(matches[0].state, MatchState::Compatible);
    assert_eq!(matches[0].compatibility, Compatibility::Match);
    assert_eq!(matches[0].loaders, names(&["quilt"]));
    assert_eq!(matches[0].best_version.as_ref().unwrap().version_id, "new");

    assert_eq!(matches[1].version_id, "a-forge");
    assert_eq!(matches[1].state, MatchState::Incompatible);
    assert_eq!(
        matches[1].compatibility,
        needs(&[ModLoader::Fabric], &[ModLoader::Forge])
    );
}

/// 安装目标与实例库同一口径：只给别的实例当基底的加载器版本、导入记下的依赖版本都不出现在矩阵里，
/// 别的原版基底照常出现。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_leaves_out_natural_loader_versions() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/sodium/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SODIUM_VERSIONS))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    let base = mc.join("versions").join("1.20.1");
    tokio::fs::create_dir_all(&base).await.unwrap();
    tokio::fs::write(
        base.join("1.20.1.json"),
        r#"{"id":"1.20.1","type":"release","mainClass":"m"}"#,
    )
    .await
    .unwrap();
    let natural = "fabric-loader-0.15.11-1.20.1";
    put_instance(&mc, natural, "1.20.1", FABRIC_LIB).await;
    put_instance(&mc, "叠在上面的实例", natural, FABRIC_LIB).await;
    let recorded = mc.join("versions").join("1.19.2");
    tokio::fs::create_dir_all(&recorded).await.unwrap();
    tokio::fs::write(
        recorded.join("1.19.2.json"),
        r#"{"id":"1.19.2","type":"release","mainClass":"m"}"#,
    )
    .await
    .unwrap();
    crate::instances::tests::write_base_record(&mc, &["1.19.2"]);

    let matches = isolated(&mc, server.uri())
        .match_instances(Platform::Modrinth, "sodium", ResourceType::Mod, None)
        .await
        .unwrap();

    let mut ids: Vec<&str> = matches.iter().map(|m| m.version_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["1.20.1", "叠在上面的实例"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_yields_four_states_and_joins_ledger_against_disk() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/sodium/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SODIUM_VERSIONS))
        // 版本列表整场只能拉一次：改成逐实例发请求，这条期望即挂（五个实例会打五次）。
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    matrix_fixture(&mc).await;

    let matches = isolated(&mc, server.uri())
        .match_instances(Platform::Modrinth, "sodium", ResourceType::Mod, None)
        .await
        .unwrap();

    let ids: Vec<(&str, MatchState)> = matches
        .iter()
        .map(|m| (m.version_id.as_str(), m.state))
        .collect();
    assert_eq!(
        ids,
        vec![
            ("a-quilt-1.20.1", MatchState::Compatible),
            ("a-fabric-1.19.2", MatchState::Maybe),
            ("b-fabric-1.20.1", MatchState::Installed),
            ("c-forge-1.20.1", MatchState::Installed),
            ("d-forge-1.18.2", MatchState::Incompatible),
        ]
    );

    // 兼容：Quilt 实例命中新版（工程同时支持 Fabric/Quilt），卷宗有而磁盘无仍算没装。
    assert_eq!(matches[0].compatibility, Compatibility::Match);
    assert_eq!(matches[0].mc_version.as_deref(), Some("1.20.1"));
    assert_eq!(matches[0].loaders, names(&["quilt"]));
    assert_eq!(matches[0].best_version.as_ref().unwrap().version_id, "new");
    assert_eq!(matches[0].installed, None);

    // 可能可行：1.19.2 实例只有旧版能沾边，而旧版没标加载器 -> 软提示放行并说明原因。
    assert_eq!(
        matches[1].compatibility,
        unknown(CompatReason::LoadersUnlisted)
    );
    assert_eq!(matches[1].best_version.as_ref().unwrap().version_id, "old");

    // 已安装：卷宗与磁盘 join，带出已装版本号；禁用态也算。
    let installed = matches[2].installed.as_ref().unwrap();
    assert_eq!(installed.file_name, "sodium-0.5.jar");
    assert_eq!(installed.version_id, "new");
    assert_eq!(installed.version_number.as_deref(), Some("0.5"));
    assert_eq!(
        matches[3].installed.as_ref().unwrap().file_name,
        "sodium-0.5.jar"
    );
    // 已装但判定不兼容：判定照实保留，结论按「已安装」。
    assert_eq!(
        matches[3].compatibility,
        needs(&[ModLoader::Fabric, ModLoader::Quilt], &[ModLoader::Forge])
    );

    // 不兼容：工程在 1.18.2 上一个文件都没有，说版本不说加载器，不给候选版本。
    assert_eq!(matches[4].compatibility, off_version("1.18.2"));
    assert!(matches[4].best_version.is_none());
    assert_eq!(matches[4].installed, None);
}

/// 指定了具体版本：只拉这一个版本（单版本端点），整个矩阵按它判定。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_with_pinned_version_judges_only_that_version() {
    let server = MockServer::start().await;
    let old: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(SODIUM_VERSIONS).unwrap()[1].clone();
    Mock::given(method("GET"))
        .and(path("/version/old"))
        .respond_with(ResponseTemplate::new(200).set_body_json(old))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "fabric-1.20.1", "1.20.1", FABRIC_LIB).await;
    put_instance(&mc, "fabric-1.19.2", "1.19.2", FABRIC_LIB).await;

    let matches = isolated(&mc, server.uri())
        .match_instances(Platform::Modrinth, "sodium", ResourceType::Mod, Some("old"))
        .await
        .unwrap();
    assert_eq!(matches[0].version_id, "fabric-1.19.2");
    assert_eq!(matches[0].state, MatchState::Maybe);
    assert_eq!(matches[0].best_version.as_ref().unwrap().version_id, "old");
    assert_eq!(matches[1].version_id, "fabric-1.20.1");
    assert_eq!(matches[1].state, MatchState::Incompatible);
    assert_eq!(matches[1].compatibility, off_version("1.20.1"));
}

/// 发现页的「已装入 n 个实例」一次取齐全部实例的已装来源：卷宗与 mods 目录 join，禁用态也算，
/// 不联网；某个实例的卷宗读不出时只让它那一项带错误。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_mod_sources_cover_every_instance_in_one_call() {
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    matrix_fixture(&mc).await;
    put_instance(&mc, "e-broken-ledger", "1.20.1", FABRIC_LIB).await;
    put_file(
        mc.join("versions/e-broken-ledger")
            .join(petalfall_instance::PETALFALL_META_DIR)
            .join("ledger.json"),
        b"{",
    )
    .await;
    // 同一工程两份文件（换过文件名的两个版本都还在）：来源只算一次。
    put_ledger_and_disk(&mc, "f-two-copies", &["sodium-0.5.jar", "sodium-0.4.jar"]).await;
    put_instance(&mc, "f-two-copies", "1.20.1", FABRIC_LIB).await;
    let store = LedgerStore::for_version_dir(&mc.join("versions/f-two-copies"));
    let mut ledger = store.load().await.unwrap();
    let mut older = ledger.entries[0].clone();
    older.file_name = "sodium-0.4.jar".to_owned();
    older.version_id = "old".to_owned();
    ledger.upsert(older);
    store.save(&ledger).await.unwrap();

    // 不该有任何请求：给一个连不上的平台地址，真去联网就会失败。
    let petalfall = isolated(&mc, "http://127.0.0.1:9".to_owned());
    let all = petalfall.installed_mod_sources().await.unwrap();
    let ids: Vec<&str> = all.iter().map(|i| i.version_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "a-fabric-1.19.2",
            "a-quilt-1.20.1",
            "b-fabric-1.20.1",
            "c-forge-1.20.1",
            "d-forge-1.18.2",
            "e-broken-ledger",
            "f-two-copies",
        ]
    );
    let sodium = vec![InstalledSource {
        platform: Platform::Modrinth,
        project_id: "sodium".to_owned(),
    }];
    let sources = |id: &str| {
        all.iter()
            .find(|i| i.version_id == id)
            .unwrap()
            .sources
            .as_ref()
            .map(Clone::clone)
            .map_err(ToString::to_string)
    };
    // 卷宗有、盘上没有：不算。
    assert_eq!(sources("a-quilt-1.20.1"), Ok(Vec::new()));
    assert_eq!(sources("a-fabric-1.19.2"), Ok(Vec::new()));
    assert_eq!(sources("b-fabric-1.20.1"), Ok(sodium.clone()));
    // 禁用态也算装着。
    assert_eq!(sources("c-forge-1.20.1"), Ok(sodium.clone()));
    assert_eq!(sources("f-two-copies"), Ok(sodium));
    let broken = all
        .iter()
        .find(|i| i.version_id == "e-broken-ledger")
        .unwrap();
    assert!(
        matches!(&broken.sources, Err(CoreError::ConfigParse { path, .. }) if path.ends_with("ledger.json")),
        "{:?}",
        broken.sources
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_without_any_instance_skips_the_network_entirely() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/sodium/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SODIUM_VERSIONS))
        // 没有实例就没有判定对象，一次请求都不该发。
        .expect(0)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    let petalfall = isolated(&mc, server.uri());
    assert!(
        petalfall
            .match_instances(Platform::Modrinth, "sodium", ResourceType::Mod, None)
            .await
            .unwrap()
            .is_empty()
    );
}

/// 第 `k` 个 1.20.1 的 JEI 文件，`k` 越大越新。
fn jei_1201(k: u64) -> serde_json::Value {
    serde_json::json!({
        "id": 5000 + k, "modId": 238222, "displayName": format!("JEI 15.{k}"),
        "fileName": format!("jei-1.20.1-15.{k}.jar"), "releaseType": 1,
        "fileDate": format!("2026-03-01T{:02}:{:02}:00Z", k / 60 % 24, k % 60),
        "gameVersions": ["1.20.1", "Forge"]
    })
}

fn jei_1122() -> serde_json::Value {
    serde_json::json!({
        "id": 2001, "modId": 238222, "displayName": "JEI 4.16",
        "fileName": "jei_1.12.2-4.16.1.jar", "releaseType": 1,
        "fileDate": "2020-06-01T00:00:00Z", "gameVersions": ["1.12.2", "Forge"]
    })
}

fn files_page(files: Vec<serde_json::Value>, index: u64, total: u64) -> ResponseTemplate {
    let count = files.len();
    ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "data": files,
        "pagination": {"index": index, "pageSize": 50, "resultCount": count, "totalCount": total}
    }))
}

/// 不过滤的文件列表按请求里的 `index` 一页页给：`all` 是平台上的全部文件，新的在前。
async fn mount_unfiltered_files(server: &MockServer, all: Vec<serde_json::Value>, expected: u64) {
    let total = all.len() as u64;
    Mock::given(method("GET"))
        .and(path("/v1/mods/238222/files"))
        .and(query_param_is_missing("gameVersion"))
        .and(query_param("pageSize", "50"))
        .respond_with(move |request: &wiremock::Request| {
            let index: u64 = request
                .url
                .query_pairs()
                .find(|(key, _)| key == "index")
                .expect("翻页请求带 index")
                .1
                .parse()
                .unwrap();
            let page = all.iter().skip(index as usize).take(50).cloned().collect();
            files_page(page, index, total)
        })
        .expect(expected)
        .mount(server)
        .await;
}

async fn mount_files_for(
    server: &MockServer,
    mc: &str,
    files: Vec<serde_json::Value>,
    expected: u64,
) {
    let total = files.len() as u64;
    Mock::given(method("GET"))
        .and(path("/v1/mods/238222/files"))
        .and(query_param("gameVersion", mc))
        .and(query_param("index", "0"))
        .respond_with(files_page(files, 0, total))
        .expect(expected)
        .mount(server)
        .await;
}

async fn curseforge_matrix(server: &MockServer) -> (Petalfall, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "老整合", "1.12.2", FORGE_LIB).await;
    put_instance(&mc, "新整合", "1.20.1", FORGE_LIB).await;
    let petalfall = isolated(&mc, server.uri())
        .with_curseforge_base(server.uri())
        .with_curseforge_key("test-key");
    (petalfall, tmp)
}

/// 文件多到翻满页数上限还没完：老 MC 版本的文件全在页外，矩阵按实例用到的 MC 版本各补拉一份，
/// 1.12.2 实例照样认得出对得上的文件，不能只看翻到的那几页就判不兼容。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_files_beyond_the_page_cap_still_match_older_instances() {
    let server = MockServer::start().await;
    let mut all: Vec<serde_json::Value> = (0..1200).rev().map(jei_1201).collect();
    all.push(jei_1122());
    mount_unfiltered_files(&server, all, 10).await;
    mount_files_for(
        &server,
        "1.20.1",
        (1150..1200).rev().map(jei_1201).collect(),
        1,
    )
    .await;
    mount_files_for(&server, "1.12.2", vec![jei_1122()], 1).await;
    let (petalfall, _tmp) = curseforge_matrix(&server).await;

    let matches = petalfall
        .match_instances(Platform::CurseForge, "238222", ResourceType::Mod, None)
        .await
        .unwrap();
    let by_id = |id: &str| matches.iter().find(|m| m.version_id == id).unwrap();
    assert_eq!(by_id("老整合").state, MatchState::Compatible);
    assert_eq!(
        by_id("老整合").best_version.as_ref().unwrap().version_id,
        "2001"
    );
    assert_eq!(by_id("新整合").state, MatchState::Compatible);
    assert_eq!(
        by_id("新整合").best_version.as_ref().unwrap().version_id,
        "6199"
    );

    // 同一场里再开一次走版本列表缓存，不再发请求（上面的 expect 在服务器析构时核对）。
    petalfall
        .match_instances(Platform::CurseForge, "238222", ResourceType::Mod, None)
        .await
        .unwrap();
}

/// 文件列表翻得完（没截断）时它已是全量：第三页上的 1.12.2 文件直接认出来，不按 MC 版本补拉。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_complete_listing_needs_no_per_version_fetches() {
    let server = MockServer::start().await;
    let mut all: Vec<serde_json::Value> = (0..119).rev().map(jei_1201).collect();
    all.push(jei_1122());
    mount_unfiltered_files(&server, all, 3).await;
    mount_files_for(&server, "1.20.1", Vec::new(), 0).await;
    mount_files_for(&server, "1.12.2", Vec::new(), 0).await;
    let (petalfall, _tmp) = curseforge_matrix(&server).await;

    let matches = petalfall
        .match_instances(Platform::CurseForge, "238222", ResourceType::Mod, None)
        .await
        .unwrap();
    let by_id = |id: &str| matches.iter().find(|m| m.version_id == id).unwrap();
    assert_eq!(by_id("老整合").state, MatchState::Compatible);
    assert_eq!(
        by_id("老整合").best_version.as_ref().unwrap().version_id,
        "2001"
    );
    assert_eq!(
        by_id("新整合").best_version.as_ref().unwrap().version_id,
        "5118"
    );
}

/// Modrinth 给资源包版本标的加载器是 `minecraft`，不是 Mod 加载器。
const FAITHFUL_VERSIONS: &str = r#"[
        {"id":"f32","project_id":"faithful","name":"Faithful 1.20.1","version_number":"1.20.1-r5",
         "version_type":"release","date_published":"2026-02-01T00:00:00Z",
         "game_versions":["1.20.1"],"loaders":["minecraft"],
         "files":[{"hashes":{"sha1":"cc"},"url":"https://example.invalid/faithful.zip",
                   "filename":"faithful.zip","primary":true,"size":3}]}
    ]"#;

/// 资源包由游戏本体读取：不论实例装没装、装的哪种 Mod 加载器，MC 版本对上就是兼容。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_pack_matrix_judges_game_version_only() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/faithful/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(FAITHFUL_VERSIONS))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "fabric-1.20.1", "1.20.1", FABRIC_LIB).await;
    put_instance(&mc, "forge-1.20.1", "1.20.1", FORGE_LIB).await;
    put_instance(&mc, "fabric-1.19.2", "1.19.2", FABRIC_LIB).await;
    let vanilla = mc.join("versions").join("1.20.1");
    tokio::fs::create_dir_all(&vanilla).await.unwrap();
    tokio::fs::write(
        vanilla.join("1.20.1.json"),
        r#"{"id":"1.20.1","type":"release","mainClass":"m","libraries":[]}"#,
    )
    .await
    .unwrap();

    let matches = isolated(&mc, server.uri())
        .match_instances(
            Platform::Modrinth,
            "faithful",
            ResourceType::ResourcePack,
            None,
        )
        .await
        .unwrap();
    let rows: Vec<(&str, MatchState, &Compatibility)> = matches
        .iter()
        .map(|m| (m.version_id.as_str(), m.state, &m.compatibility))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("1.20.1", MatchState::Compatible, &Compatibility::Match),
            (
                "fabric-1.20.1",
                MatchState::Compatible,
                &Compatibility::Match
            ),
            (
                "forge-1.20.1",
                MatchState::Compatible,
                &Compatibility::Match
            ),
            (
                "fabric-1.19.2",
                MatchState::Incompatible,
                &off_version("1.19.2")
            ),
        ]
    );
    assert_eq!(matches[0].best_version.as_ref().unwrap().version_id, "f32");
}

/// 一个 Modrinth 版本：文件名、大小与 sha1 是在盘上认出已装文件的依据。
fn pack_version(
    id: &str,
    project: &str,
    published: &str,
    loader: &str,
    file_name: &str,
    sha1: &str,
    size: u64,
) -> serde_json::Value {
    serde_json::json!({
        "id": id, "project_id": project, "name": id, "version_number": format!("v-{id}"),
        "version_type": "release", "date_published": published,
        "game_versions": ["1.20.1"], "loaders": [loader],
        "files": [{"hashes": {"sha1": sha1}, "url": format!("https://example.invalid/{file_name}"),
                   "filename": file_name, "primary": true, "size": size}]
    })
}

async fn put_file(path: std::path::PathBuf, bytes: &[u8]) {
    tokio::fs::create_dir_all(path.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(path, bytes).await.unwrap();
}

async fn mount_project(server: &MockServer, project: &str, versions: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!("/project/{project}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(versions))
        .mount(server)
        .await;
}

fn state_of<'m>(matches: &'m [InstanceMatch], id: &str) -> &'m InstanceMatch {
    matches
        .iter()
        .find(|m| m.version_id == id)
        .unwrap_or_else(|| panic!("矩阵里没有 {id}"))
}

/// 资源包、光影没有卷宗：在游戏读取它们的目录里按平台给的文件名与大小认出装的是哪个版本，
/// 装的是旧版时照样算已装（前端据此判「可更新」）；放错目录、同名但大小不对都不算。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_packs_and_shaders_are_found_in_the_directories_the_game_reads() {
    let server = MockServer::start().await;
    mount_project(
        &server,
        "faithful",
        serde_json::json!([
            pack_version(
                "r5",
                "faithful",
                "2026-02-01T00:00:00Z",
                "minecraft",
                "faithful-r5.zip",
                "55",
                5
            ),
            pack_version(
                "r4",
                "faithful",
                "2025-02-01T00:00:00Z",
                "minecraft",
                "faithful-r4.zip",
                "44",
                4
            ),
        ]),
    )
    .await;
    mount_project(
        &server,
        "complementary",
        serde_json::json!([pack_version(
            "s1",
            "complementary",
            "2026-01-01T00:00:00Z",
            "iris",
            "Complementary_r5.3.zip",
            "66",
            6
        )]),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    for id in ["a-old", "b-latest", "c-wrong-size", "d-in-mods", "e-none"] {
        put_instance(&mc, id, "1.20.1", FABRIC_LIB).await;
    }
    let dir = |id: &str| mc.join("versions").join(id);
    put_file(dir("a-old").join("resourcepacks/faithful-r4.zip"), b"rrrr").await;
    put_file(
        dir("b-latest").join("resourcepacks/faithful-r5.zip"),
        b"rrrrr",
    )
    .await;
    put_file(
        dir("c-wrong-size").join("resourcepacks/faithful-r5.zip"),
        b"rrr",
    )
    .await;
    put_file(dir("d-in-mods").join("mods/faithful-r5.zip"), b"rrrrr").await;
    // 同名的目录（解压开的资源包）不是这份文件。
    tokio::fs::create_dir_all(dir("e-none").join("resourcepacks/faithful-r5.zip"))
        .await
        .unwrap();
    put_file(
        dir("b-latest").join("shaderpacks/Complementary_r5.3.zip"),
        b"ssssss",
    )
    .await;
    put_file(
        dir("a-old").join("resourcepacks/Complementary_r5.3.zip"),
        b"ssssss",
    )
    .await;

    let petalfall = isolated(&mc, server.uri());
    let packs = petalfall
        .match_instances(
            Platform::Modrinth,
            "faithful",
            ResourceType::ResourcePack,
            None,
        )
        .await
        .unwrap();
    for (id, state) in [
        ("a-old", MatchState::Installed),
        ("b-latest", MatchState::Installed),
        ("c-wrong-size", MatchState::Compatible),
        ("d-in-mods", MatchState::Compatible),
        ("e-none", MatchState::Compatible),
    ] {
        assert_eq!(state_of(&packs, id).state, state, "{id}");
    }
    // 装的是旧版：带出旧版的标识与版本号，最佳版本仍是新版，前端据两者不同判「可更新」。
    let old = state_of(&packs, "a-old");
    assert_eq!(
        old.installed,
        Some(InstalledCopy {
            file_name: "faithful-r4.zip".to_owned(),
            version_id: "r4".to_owned(),
            version_number: Some("v-r4".to_owned()),
            world: None,
        })
    );
    assert_eq!(old.best_version.as_ref().unwrap().version_id, "r5");
    let latest = state_of(&packs, "b-latest").installed.as_ref().unwrap();
    assert_eq!(latest.version_id, "r5");
    assert_eq!(state_of(&packs, "c-wrong-size").installed, None);

    let shaders = petalfall
        .match_instances(
            Platform::Modrinth,
            "complementary",
            ResourceType::Shader,
            None,
        )
        .await
        .unwrap();
    assert_eq!(state_of(&shaders, "b-latest").state, MatchState::Installed);
    assert_eq!(
        state_of(&shaders, "b-latest")
            .installed
            .as_ref()
            .unwrap()
            .file_name,
        "Complementary_r5.3.zip"
    );
    // 光影文件放进了资源包目录：游戏不会把它当光影读，不算装了。
    assert_eq!(state_of(&shaders, "a-old").state, MatchState::Compatible);
}

/// 同一工程既发资源包又发数据包时，资源包的矩阵按 Modrinth 版本上的种类标记只看资源包版本：更新的数据包版本
/// 不是它的最佳版本，装着的资源包认得出、判为最新。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_pack_matrix_ignores_data_pack_versions_of_the_same_project() {
    let server = MockServer::start().await;
    mount_project(
        &server,
        "tweaks",
        serde_json::json!([
            pack_version(
                "dp2",
                "tweaks",
                "2026-03-01T00:00:00Z",
                "datapack",
                "tweaks-2.zip",
                "22",
                2
            ),
            pack_version(
                "rp1",
                "tweaks",
                "2026-01-01T00:00:00Z",
                "minecraft",
                "tweaks-1.zip",
                "11",
                1
            ),
        ]),
    )
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "packs", "1.20.1", FABRIC_LIB).await;
    put_file(mc.join("versions/packs/resourcepacks/tweaks-1.zip"), b"r").await;

    let matches = isolated(&mc, server.uri())
        .match_instances(
            Platform::Modrinth,
            "tweaks",
            ResourceType::ResourcePack,
            None,
        )
        .await
        .unwrap();
    let packs = state_of(&matches, "packs");
    assert_eq!(packs.state, MatchState::Installed);
    assert_eq!(packs.installed.as_ref().unwrap().version_id, "rp1");
    assert_eq!(packs.best_version.as_ref().unwrap().version_id, "rp1");
}

/// 在 `path` 落一个只含一份描述文件的 jar。
fn put_descriptor_jar(path: &std::path::Path, descriptor: &str, content: &str) {
    put_jar(path, &[(descriptor, content.as_bytes())]);
}

fn put_jar(path: &std::path::Path, entries: &[(&str, &[u8])]) {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, content) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

/// 光影的矩阵按 mod_id 认能加载光影的 Mod：Forge 上的 Oculus、Fabric 上的 Iris、版本里的 OptiFine 都算，
/// 停用的不算，没有卷宗也照样认；Forge 与 NeoForge 的 mods 里放着的 OptiFine 新版按 mods.toml 的 mod_id、老版按 jar 里的版本号认，
/// Fabric 不加载它，不算；mods 里打不开的 jar 不影响判定。别的资源类型不给这一项。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shader_matrix_recognises_shader_loaders_by_mod_id() {
    let server = MockServer::start().await;
    mount_project(
        &server,
        "complementary",
        serde_json::json!([pack_version(
            "s1",
            "complementary",
            "2026-01-01T00:00:00Z",
            "iris",
            "Complementary_r5.3.zip",
            "66",
            6
        )]),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "forge-oculus", "1.20.1", FORGE_LIB).await;
    put_instance(&mc, "fabric-iris", "1.20.1", FABRIC_LIB).await;
    put_instance(&mc, "fabric-iris-off", "1.20.1", FABRIC_LIB).await;
    put_instance(&mc, "forge-plain", "1.20.1", FORGE_LIB).await;
    put_instance(
        &mc,
        "optifine",
        "1.20.1",
        "optifine:OptiFine:1.20.1_HD_U_I6",
    )
    .await;
    put_instance(&mc, "forge-optifine", "1.20.1", FORGE_LIB).await;
    put_instance(&mc, "fabric-optifine", "1.20.1", FABRIC_LIB).await;
    put_instance(
        &mc,
        "forge-optifine-legacy",
        "1.12.2",
        "net.minecraftforge:forge:1.12.2-14.23.5.2860",
    )
    .await;
    put_instance(
        &mc,
        "neoforge-optifine",
        "26.3",
        "net.neoforged:neoforge:26.3.0.119",
    )
    .await;
    let mods = |id: &str| mc.join("versions").join(id).join("mods");
    // 照真实的 OptiFine_1.20.1_HD_U_I6.jar：带一份 mod_id 为 optifine 的 mods.toml，版本号写在 Config 类的常量池里。
    let optifine_toml = b"modLoader=\"javafml\"
loaderVersion=\"[14,)\"
license=\"All rights reserved\"
[[mods]]
modId=\"optifine\"
version=\"1.0.0\"
displayName=\"OptiFine\"
";
    for id in ["forge-optifine", "fabric-optifine"] {
        put_jar(
            &mods(id).join("OptiFine_1.20.1_HD_U_I6.jar"),
            &[
                ("META-INF/mods.toml", optifine_toml),
                (
                    "notch/net/optifine/Config.class",
                    b"\x01\x00\x17OptiFine_1.20.1_HD_U_I6\x01",
                ),
            ],
        );
    }
    // 1.12.2 的 OptiFine 没有描述文件，只有根上的 Config 类。
    put_jar(
        &mods("forge-optifine-legacy").join("OptiFine_1.12.2_HD_U_G5.jar"),
        &[("Config.class", b"\x01\x00\x17OptiFine_1.12.2_HD_U_G5\x01")],
    );
    put_jar(
        &mods("neoforge-optifine").join("OptiFine_26.3_HD_U_K3.jar"),
        &[(
            "net/optifine/Config.class",
            b"\x01\x00\x15OptiFine_26.3_HD_U_K3\x01",
        )],
    );
    put_file(mods("forge-plain").join("broken.jar"), b"not a zip").await;
    put_descriptor_jar(
        &mods("forge-oculus").join("oculus-mc1.20.1-1.8.0.jar"),
        "META-INF/mods.toml",
        "modLoader=\"javafml\"
loaderVersion=\"[47,)\"
license=\"LGPL-3.0\"
[[mods]]
modId=\"oculus\"
version=\"1.8.0\"
",
    );
    let iris = r#"{"schemaVersion":1,"id":"iris","version":"1.8.1"}"#;
    put_descriptor_jar(
        &mods("fabric-iris").join("iris-1.8.1.jar"),
        "fabric.mod.json",
        iris,
    );
    put_descriptor_jar(
        &mods("fabric-iris-off").join("iris-1.8.1.jar.disabled"),
        "fabric.mod.json",
        iris,
    );
    put_descriptor_jar(
        &mods("forge-plain").join("jei.jar"),
        "META-INF/mods.toml",
        "modLoader=\"javafml\"
loaderVersion=\"[47,)\"
license=\"MIT\"
[[mods]]
modId=\"jei\"
version=\"15.0.0\"
",
    );

    let petalfall = isolated(&mc, server.uri());
    let shaders = petalfall
        .match_instances(
            Platform::Modrinth,
            "complementary",
            ResourceType::Shader,
            None,
        )
        .await
        .unwrap();
    for (id, expected) in [
        ("forge-oculus", true),
        ("fabric-iris", true),
        ("fabric-iris-off", false),
        ("forge-plain", false),
        ("optifine", true),
        ("forge-optifine", true),
        ("forge-optifine-legacy", true),
        ("neoforge-optifine", true),
        ("fabric-optifine", false),
    ] {
        assert_eq!(state_of(&shaders, id).shader_loader, Some(expected), "{id}");
    }

    let packs = petalfall
        .match_instances(
            Platform::Modrinth,
            "complementary",
            ResourceType::ResourcePack,
            None,
        )
        .await
        .unwrap();
    assert!(packs.iter().all(|m| m.shader_loader.is_none()));
}

/// Connector 的两条发布线：Forge 1.20.1 与 NeoForge 1.21.1。
fn connector_releases() -> Vec<ModVersionInfo> {
    vec![
        dated("cx-forge", 2026, &[ModLoader::Forge], &["1.20.1"]),
        dated("cx-neo", 2026, &[ModLoader::NeoForge], &["1.21.1"]),
    ]
}

#[test]
fn bridge_candidate_takes_the_newest_fabric_build_only_when_nothing_native_runs() {
    let forge = names(&["forge"]);
    let versions = vec![
        dated("fabric-new", 2026, &[ModLoader::Fabric], &["1.20.1"]),
        dated("fabric-old", 2025, &[ModLoader::Fabric], &["1.20.1"]),
    ];
    let picked = bridge_candidate(
        &versions,
        &versions,
        Some("1.20.1"),
        &forge,
        &connector_releases(),
    );
    assert_eq!(picked.unwrap().version_id, "fabric-new");

    // 平台没标 MC 版本的 Fabric 构建只是拿不准，有确定匹配的就不取它。
    let unlabeled = vec![
        dated("unlabeled", 2026, &[ModLoader::Fabric], &[]),
        dated("labeled", 2025, &[ModLoader::Fabric], &["1.20.1"]),
    ];
    let picked = bridge_candidate(
        &unlabeled,
        &unlabeled,
        Some("1.20.1"),
        &forge,
        &connector_releases(),
    );
    assert_eq!(picked.unwrap().version_id, "labeled");
}

#[test]
fn bridge_candidate_refuses_when_a_native_build_exists_even_for_a_pinned_fabric_build() {
    let fabric = dated("fabric", 2026, &[ModLoader::Fabric], &["1.20.1"]);
    let known = vec![
        fabric.clone(),
        dated("forge", 2024, &[ModLoader::Forge], &["1.20.1"]),
    ];
    assert_eq!(
        bridge_candidate(
            std::slice::from_ref(&fabric),
            &known,
            Some("1.20.1"),
            &names(&["forge"]),
            &connector_releases(),
        ),
        None
    );
}

#[test]
fn bridge_candidate_needs_a_connector_release_a_native_loader_and_no_optifine() {
    let versions = vec![dated(
        "fabric",
        2026,
        &[ModLoader::Fabric],
        &["1.20.1", "1.21.1", "1.21.4"],
    )];
    let pick = |mc: Option<&str>, loaders: &[&str]| {
        bridge_candidate(
            &versions,
            &versions,
            mc,
            &names(loaders),
            &connector_releases(),
        )
        .map(|v| v.version_id)
    };
    assert_eq!(
        pick(Some("1.21.1"), &["neoforge"]).as_deref(),
        Some("fabric")
    );
    // Connector 没有 NeoForge 1.20.1、NeoForge 1.21.4 的发布。
    assert_eq!(pick(Some("1.20.1"), &["neoforge"]), None);
    assert_eq!(pick(Some("1.21.4"), &["neoforge"]), None);
    assert_eq!(pick(Some("1.20.1"), &["forge", "optifine"]), None);
    assert_eq!(pick(Some("1.20.1"), &["fabric"]), None);
    assert_eq!(pick(None, &["forge"]), None);
}

/// 只有 Fabric 构建的 Mod：Forge、NeoForge 实例照旧判不兼容，Connector 有发布的那几个另给出桥接的版本与
/// Connector 装没装；有原生构建的工程不给。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_offers_the_connector_bridge_for_fabric_only_mods() {
    let server = MockServer::start().await;
    let release = |id: &str, project: &str, loaders: &[&str], games: &[&str]| {
        serde_json::json!({
            "id": id, "project_id": project, "name": id, "version_number": "1.0.0",
            "version_type": "beta", "date_published": "2026-10-28T00:00:00Z",
            "game_versions": games, "loaders": loaders,
            "files": [{"hashes": {"sha1": "aa"}, "url": format!("https://example.invalid/{id}.jar"),
                       "filename": format!("{id}.jar"), "primary": true, "size": 3}]
        })
    };
    mount_project(
        &server,
        "axiom",
        serde_json::json!([release(
            "axiom-new",
            "axiom",
            &["fabric"],
            &["1.20.1", "1.21.1", "1.21.4"]
        )]),
    )
    .await;
    mount_project(
        &server,
        "jei",
        serde_json::json!([
            release("jei-fabric", "jei", &["fabric"], &["1.20.1"]),
            release("jei-forge", "jei", &["forge"], &["1.20.1"]),
        ]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/version/jei-fabric"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "jei-fabric",
            "jei",
            &["fabric"],
            &["1.20.1"],
        )))
        .mount(&server)
        .await;
    mount_project(
        &server,
        CONNECTOR_PROJECT,
        serde_json::json!([
            release("cx-forge", CONNECTOR_PROJECT, &["forge"], &["1.20.1"]),
            release("cx-neo", CONNECTOR_PROJECT, &["neoforge"], &["1.21.1"]),
        ]),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "a-forge", "1.20.1", FORGE_LIB).await;
    put_instance(&mc, "b-forge-connector", "1.20.1", FORGE_LIB).await;
    put_instance(&mc, "c-neo", "1.21.1", "net.neoforged:neoforge:21.1.77").await;
    put_instance(
        &mc,
        "d-neo-later",
        "1.21.4",
        "net.neoforged:neoforge:21.4.10",
    )
    .await;
    put_instance(&mc, "e-fabric", "1.20.1", FABRIC_LIB).await;
    // Connector 的 1.20.1 版外层没有描述文件，内嵌的 Mod 只写在 MANIFEST 里。
    let module = tmp.path().join("module.jar");
    put_descriptor_jar(
        &module,
        "META-INF/mods.toml",
        "modLoader=\"javafml\"
loaderVersion=\"[47,)\"
license=\"MIT\"
[[mods]]
modId=\"connectormod\"
version=\"1.0.0-beta.49+1.20.1\"
",
    );
    put_jar(
        &mc.join("versions")
            .join("b-forge-connector")
            .join("mods")
            .join("Connector-1.0.0-beta.49+1.20.1.jar"),
        &[
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\r\nEmbedded-Dependencies-Mod: META-INF/jarjar/mod.jar\r\n",
            ),
            ("META-INF/jarjar/mod.jar", &std::fs::read(&module).unwrap()),
        ],
    );

    let petalfall = isolated(&mc, server.uri());
    let axiom = petalfall
        .match_instances(Platform::Modrinth, "axiom", ResourceType::Mod, None)
        .await
        .unwrap();
    assert_eq!(state_of(&axiom, "c-neo").loaders, names(&["neoforge"]));
    for (id, bridged, connector) in [
        ("a-forge", true, false),
        ("b-forge-connector", true, true),
        ("c-neo", true, false),
        ("d-neo-later", false, false),
    ] {
        let row = state_of(&axiom, id);
        assert_eq!(row.state, MatchState::Incompatible, "{id}");
        assert!(row.best_version.is_none(), "{id}");
        match &row.bridge {
            Some(bridge) => {
                assert!(bridged, "{id} 不该给桥接");
                assert_eq!(bridge.version.version_id, "axiom-new", "{id}");
                assert_eq!(bridge.connector_installed, connector, "{id}");
            }
            None => assert!(!bridged, "{id} 该给桥接"),
        }
    }
    let fabric = state_of(&axiom, "e-fabric");
    assert_eq!(fabric.state, MatchState::Compatible);
    assert!(fabric.bridge.is_none());

    let jei = petalfall
        .match_instances(Platform::Modrinth, "jei", ResourceType::Mod, None)
        .await
        .unwrap();
    let forge = state_of(&jei, "a-forge");
    assert_eq!(forge.state, MatchState::Compatible);
    assert_eq!(forge.best_version.as_ref().unwrap().version_id, "jei-forge");
    assert!(forge.bridge.is_none());

    // 指定了 Fabric 构建也一样：工程有能用的原生构建就不桥接。
    let pinned = petalfall
        .match_instances(
            Platform::Modrinth,
            "jei",
            ResourceType::Mod,
            Some("jei-fabric"),
        )
        .await
        .unwrap();
    let forge = state_of(&pinned, "a-forge");
    assert_eq!(forge.state, MatchState::Incompatible);
    assert!(forge.bridge.is_none());
}

/// 指定了版本时，盘上装着别的版本也要认出来：已装带出旧版，最佳版本是指定的那个。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_resource_pack_still_recognises_another_installed_version() {
    let server = MockServer::start().await;
    let r5 = pack_version(
        "r5",
        "faithful",
        "2026-02-01T00:00:00Z",
        "minecraft",
        "faithful-r5.zip",
        "55",
        5,
    );
    let r4 = pack_version(
        "r4",
        "faithful",
        "2025-02-01T00:00:00Z",
        "minecraft",
        "faithful-r4.zip",
        "44",
        4,
    );
    Mock::given(method("GET"))
        .and(path("/version/r5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(r5.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/project/faithful/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([r5, r4])))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "old", "1.20.1", FABRIC_LIB).await;
    put_instance(&mc, "none", "1.20.1", FABRIC_LIB).await;
    put_file(
        mc.join("versions/old/resourcepacks/faithful-r4.zip"),
        b"rrrr",
    )
    .await;

    let matches = isolated(&mc, server.uri())
        .match_instances(
            Platform::Modrinth,
            "faithful",
            ResourceType::ResourcePack,
            Some("r5"),
        )
        .await
        .unwrap();
    let old = state_of(&matches, "old");
    assert_eq!(old.state, MatchState::Installed);
    assert_eq!(old.installed.as_ref().unwrap().version_id, "r4");
    assert_eq!(old.best_version.as_ref().unwrap().version_id, "r5");
    assert_eq!(state_of(&matches, "none").state, MatchState::Compatible);
}

/// 几个版本的文件同名同大小：按 sha1 认出装的是哪一个；都对不上就不算装了。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_named_versions_are_told_apart_by_sha1() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("resourcepacks");
    put_file(dir.join("pack.zip"), b"AAAA").await;
    let actual = petalfall_base::fs::sha1_hex(dir.join("pack.zip"))
        .await
        .unwrap();
    let info = |id: &str, sha1: &str| ModVersionInfo {
        version_id: id.to_owned(),
        file_name: "pack.zip".to_owned(),
        file_size: Some(4),
        sha1: Some(sha1.to_owned()),
        ..version(&[], &["1.20.1"])
    };

    let known = [
        info("v2", "0000000000000000000000000000000000000000"),
        info("v1", &actual.to_ascii_uppercase()),
    ];
    let hit = find_pack_in(&dir, &known).await.unwrap();
    assert_eq!(hit.map(|v| v.version_id.as_str()), Some("v1"));

    let strangers = [
        info("v2", "0000000000000000000000000000000000000000"),
        info("v1", "1111111111111111111111111111111111111111"),
    ];
    assert_eq!(find_pack_in(&dir, &strangers).await.unwrap(), None);
    // 目录不存在：没装，不是错误。
    assert_eq!(
        find_pack_in(&tmp.path().join("shaderpacks"), &known)
            .await
            .unwrap(),
        None
    );
}

/// 同一工程的几个版本同时留在目录里（早先的落樱更新时不换掉旧文件，玩家也可能自己放着几份）：认最新发布的那份，与目录项的先后无关；
/// 否则装着最新版也会被报成旧版，前端据此给出一个点了也没用的「可更新」。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_installed_versions_resolve_to_the_newest_published() {
    let seed = fastrand::u64(..);
    let mut rng = fastrand::Rng::with_seed(seed);
    let count = rng.usize(2..8);
    // known 按发布时间倒序：下标 0 最新。文件名的字典序与发布先后相反，目录按名字列出时旧版在前。
    let known: Vec<ModVersionInfo> = (0..count)
        .map(|i| ModVersionInfo {
            version_id: format!("v{i}"),
            file_name: format!("pack-{}.zip", count - i),
            file_size: Some(u64::try_from(i).unwrap() + 1),
            ..version(&[], &["1.20.1"])
        })
        .collect();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("resourcepacks");
    for (i, info) in known.iter().enumerate() {
        put_file(dir.join(&info.file_name), &vec![b'p'; i + 1]).await;
    }
    let hit = find_pack_in(&dir, &known).await.unwrap();
    assert_eq!(
        hit.map(|v| v.version_id.as_str()),
        Some("v0"),
        "seed {seed}"
    );

    // 最新版不在：认留下的里面最新的那个。
    tokio::fs::remove_file(dir.join(&known[0].file_name))
        .await
        .unwrap();
    let hit = find_pack_in(&dir, &known).await.unwrap();
    assert_eq!(
        hit.map(|v| v.version_id.as_str()),
        Some("v1"),
        "seed {seed}"
    );
}

/// 数据包装在存档里：逐个存档认出装着的那一份，任一存档有它实例即判已装。恢复与导入留下的暂存目录不是存档，
/// 里面的那一份不算。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_packs_are_found_in_every_world() {
    let server = MockServer::start().await;
    mount_project(
        &server,
        "terralith",
        serde_json::json!([pack_version(
            "t1",
            "terralith",
            "2026-01-01T00:00:00Z",
            "datapack",
            "Terralith_2.5.zip",
            "77",
            7
        )]),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    for id in ["in-world", "other-pack", "no-saves", "restoring"] {
        put_instance(&mc, id, "1.20.1", FABRIC_LIB).await;
    }
    let saves = |id: &str| mc.join("versions").join(id).join("saves");
    tokio::fs::create_dir_all(saves("in-world").join("Alpha"))
        .await
        .unwrap();
    put_file(
        saves("in-world").join("Gamma/datapacks/Terralith_2.5.zip"),
        b"ttttttt",
    )
    .await;
    put_file(
        saves("in-world").join("Beta/datapacks/Terralith_2.5.zip"),
        b"ttttttt",
    )
    .await;
    put_file(
        saves("other-pack").join("Alpha/datapacks/other.zip"),
        b"ttttttt",
    )
    .await;
    put_file(
        saves("in-world").join(format!("Delta{RESTORE_SUFFIX}/datapacks/Terralith_2.5.zip")),
        b"ttttttt",
    )
    .await;
    put_file(
        saves("restoring").join(format!("Alpha{RESTORE_SUFFIX}/datapacks/Terralith_2.5.zip")),
        b"ttttttt",
    )
    .await;

    let matches = isolated(&mc, server.uri())
        .match_instances(
            Platform::Modrinth,
            "terralith",
            ResourceType::DataPack,
            None,
        )
        .await
        .unwrap();
    let copy = |world: &str| InstalledCopy {
        file_name: "Terralith_2.5.zip".to_owned(),
        version_id: "t1".to_owned(),
        version_number: Some("v-t1".to_owned()),
        world: Some(world.to_owned()),
    };
    let in_world = state_of(&matches, "in-world");
    assert_eq!(in_world.state, MatchState::Installed);
    // Beta 与 Gamma 都有，按目录名排；Alpha 没有 datapacks 目录不影响。
    assert_eq!(
        in_world.world_copies,
        Some(vec![copy("Beta"), copy("Gamma")])
    );
    assert_eq!(in_world.installed, Some(copy("Beta")));
    let other = state_of(&matches, "other-pack");
    assert_eq!(other.state, MatchState::Compatible);
    assert_eq!(other.world_copies, Some(Vec::new()));
    assert_eq!(state_of(&matches, "no-saves").state, MatchState::Compatible);
    let restoring = state_of(&matches, "restoring");
    assert_eq!(restoring.state, MatchState::Compatible);
    assert_eq!(restoring.world_copies, Some(Vec::new()));

    let json = serde_json::to_value(in_world).unwrap();
    assert_eq!(json["world_copies"][1]["world"], "Gamma");
}

/// 地图只判 MC 版本，不看加载器；导入后认不出来自哪个工程，恒不算已装，也不逐个存档列。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worlds_match_by_game_version_and_are_never_installed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/52500/files"))
        .respond_with(files_page(
            vec![serde_json::json!({
                "id": 7, "modId": 52500, "displayName": "SkyBlock 2.1", "fileName": "SkyBlock.zip",
                "releaseType": 1, "fileDate": "2026-01-01T00:00:00Z", "gameVersions": ["1.20.1"]
            })],
            0,
            1,
        ))
        .mount(&server)
        .await;
    let (petalfall, tmp) = curseforge_matrix(&server).await;
    tokio::fs::create_dir_all(tmp.path().join("versions/新整合/saves/SkyBlock"))
        .await
        .unwrap();

    let matches = petalfall
        .match_instances(Platform::CurseForge, "52500", ResourceType::World, None)
        .await
        .unwrap();
    let newer = state_of(&matches, "新整合");
    assert_eq!(newer.state, MatchState::Compatible);
    assert_eq!(newer.best_version.as_ref().unwrap().version_id, "7");
    assert_eq!(newer.installed, None);
    assert_eq!(newer.world_copies, None);
    assert_eq!(state_of(&matches, "老整合").state, MatchState::Incompatible);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn modpack_and_plugin_have_no_matrix() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        // 类型不成立就不该去问平台
        .expect(0)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    put_instance(&mc, "fabric-1.20.1", "1.20.1", FABRIC_LIB).await;
    let petalfall = isolated(&mc, server.uri());
    for kind in [ResourceType::Modpack, ResourceType::Plugin] {
        let err = petalfall
            .match_instances(Platform::Modrinth, "pack", kind, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::InvalidResourceTarget(_)),
            "{kind:?} 得到 {err:?}"
        );
    }
}

/// 判 Mod 装没装要扫 mods 目录、写元数据缓存：记号比这一版新或读不懂时，矩阵在扫版本、问平台之前就被
/// 挡下，带出记号的结论与游戏目录，游戏目录里一个文件都没被改、被碰或多出来，平台一个请求都没收到。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn match_instances_refuses_a_rejected_game_dir_before_scanning_or_asking() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/sodium/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SODIUM_VERSIONS))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let mc = tmp.path().to_path_buf();
    // 关卡缺席时三个记着 sodium 的实例都会扫 mods 目录，各写出一份元数据缓存。
    matrix_fixture(&mc).await;
    let petalfall = isolated(&mc, server.uri());
    let game = petalfall.game_dir().to_path_buf();
    let cache = petalfall
        .resolved_dirs("b-fabric-1.20.1")
        .await
        .unwrap()
        .metadata_cache;
    assert!(!cache.exists(), "{}", cache.display());
    let matrix =
        || petalfall.match_instances(Platform::Modrinth, "sodium", ResourceType::Mod, None);

    write_stamp(&game, NEWER_STAMP);
    let before = disk_state(&game);
    match with_fixture(own_format(2), matrix()).await.unwrap_err() {
        CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            written_by,
        } => {
            assert_eq!(path, game);
            assert_eq!((found, supported), (3, 2));
            assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
        }
        other => panic!("应报游戏目录太新，实际是 {other:?}"),
    }
    assert_eq!(disk_state(&game), before);
    assert_eq!(server.received_requests().await.unwrap().len(), 0);

    // 读不懂与号是多少无关：不换本版号，走生产的这条路。
    let unreadable = r#"{"data_format":"3"}"#;
    write_stamp(&game, unreadable);
    let expected = match parse_stamp(StampFile::Contents(unreadable.as_bytes())) {
        StampRead::Unreadable { reason } => reason,
        other => panic!("夹具应当读不懂，实际是 {other:?}"),
    };
    let before = disk_state(&game);
    match matrix().await.unwrap_err() {
        CoreError::DataFormatUnreadable { path, reason } => {
            assert_eq!(path, game);
            assert_eq!(reason, expected);
        }
        other => panic!("应报记号读不懂，实际是 {other:?}"),
    }
    assert_eq!(disk_state(&game), before);
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
    assert!(!cache.exists(), "{}", cache.display());
}
