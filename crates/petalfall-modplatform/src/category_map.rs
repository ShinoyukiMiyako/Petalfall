//! 发现页分类条件的跨平台对照：Modrinth 分类键 -> CurseForge 分类 id。
//!
//! 发现页的分类胶囊以 Modrinth 分类键为唯一输入（Modrinth 的分类是一套扁平的英文键，CurseForge
//! 则是按 class 分树的数字 id），这里给每个「资源类型 + 分类键」一行，覆盖 Modrinth 在该类型下的
//! 全部分类（数据包沿用 Mod 的分类），值为对应的 CurseForge 分类 id，没有同义分类时显式写 `None`。
//! 选中的分类里有一个值为 `None` 时，该次搜索不发往 CurseForge，结果只来自 Modrinth。
//!
//! 取值依据 CurseForge `GET /v1/categories?gameId=432` 的真实响应（存为测试夹具，测试逐行核对 id、
//! 所属 class 与 slug）。只收语义相同的分类：CurseForge 有而意思只是接近的（如资源包的
//! Traditional、Mod 的 Cosmetic）一律不对，宁可只搜 Modrinth，也不把用户带去不相干的结果。

use crate::model::ResourceType;

/// 对照表的一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryRow {
    /// 资源类型。
    pub resource_type: ResourceType,
    /// Modrinth 分类键。
    pub modrinth_key: &'static str,
    /// 对应的 CurseForge 分类：`(分类 id, 分类 slug)`；没有同义分类为 `None`。slug 只用于核对夹具。
    pub curseforge: Option<(u32, &'static str)>,
}

const fn row(
    resource_type: ResourceType,
    modrinth_key: &'static str,
    curseforge: Option<(u32, &'static str)>,
) -> CategoryRow {
    CategoryRow {
        resource_type,
        modrinth_key,
        curseforge,
    }
}

/// 全表。「全部」类型没有独立的行：带分类条件时 CurseForge 只按查询的第一种类型搜，见
/// [`curseforge_categories`] 与 `curseforge::search_plan`。
pub const CATEGORY_TABLE: &[CategoryRow] = &[
    // Mod（CurseForge classId 6）。
    row(ResourceType::Mod, "adventure", Some((422, "adventure-rpg"))),
    row(ResourceType::Mod, "cursed", None),
    // CurseForge 的 Mod 没有「装饰方块」类；Cosmetic 指玩家外观，不是一回事。
    row(ResourceType::Mod, "decoration", None),
    row(ResourceType::Mod, "economy", None),
    row(
        ResourceType::Mod,
        "equipment",
        Some((434, "armor-weapons-tools")),
    ),
    row(ResourceType::Mod, "food", Some((436, "mc-food"))),
    row(ResourceType::Mod, "game-mechanics", None),
    row(ResourceType::Mod, "library", Some((421, "library-api"))),
    row(ResourceType::Mod, "magic", Some((419, "magic"))),
    row(ResourceType::Mod, "management", None),
    row(ResourceType::Mod, "minigame", None),
    // CurseForge 把 Mobs 挂在 World Gen 下，仍是同一个意思。
    row(ResourceType::Mod, "mobs", Some((411, "world-mobs"))),
    row(
        ResourceType::Mod,
        "optimization",
        Some((6814, "performance")),
    ),
    row(ResourceType::Mod, "social", None),
    row(ResourceType::Mod, "storage", Some((420, "storage"))),
    row(ResourceType::Mod, "technology", Some((412, "technology"))),
    // CurseForge 拆成玩家移动（Player Transport）与物品、流体、能量运输两个子类，对不上一整类。
    row(ResourceType::Mod, "transportation", None),
    row(ResourceType::Mod, "utility", Some((5191, "utility-qol"))),
    row(ResourceType::Mod, "worldgen", Some((406, "world-gen"))),
    // 数据包（classId 6945）。Modrinth 的数据包沿用 Mod 的分类键。
    row(
        ResourceType::DataPack,
        "adventure",
        Some((6948, "adventure")),
    ),
    row(ResourceType::DataPack, "cursed", None),
    row(ResourceType::DataPack, "decoration", None),
    row(ResourceType::DataPack, "economy", None),
    row(ResourceType::DataPack, "equipment", None),
    row(ResourceType::DataPack, "food", None),
    row(ResourceType::DataPack, "game-mechanics", None),
    row(ResourceType::DataPack, "library", Some((6950, "library"))),
    row(ResourceType::DataPack, "magic", Some((6952, "magic"))),
    row(ResourceType::DataPack, "management", None),
    row(ResourceType::DataPack, "minigame", None),
    row(ResourceType::DataPack, "mobs", None),
    row(ResourceType::DataPack, "optimization", None),
    row(ResourceType::DataPack, "social", None),
    row(ResourceType::DataPack, "storage", None),
    row(ResourceType::DataPack, "technology", Some((6951, "tech"))),
    row(ResourceType::DataPack, "transportation", None),
    row(ResourceType::DataPack, "utility", Some((6953, "utility"))),
    row(ResourceType::DataPack, "worldgen", None),
    // 整合包（classId 4471）。
    row(
        ResourceType::Modpack,
        "adventure",
        Some((4475, "adventure-and-rpg")),
    ),
    // Hardcore 与 Expert 是两种不同的难，哪个都不等于 challenging。
    row(ResourceType::Modpack, "challenging", None),
    row(ResourceType::Modpack, "combat", Some((4483, "combat-pvp"))),
    // Extra Large 只说 Mod 多，kitchen-sink 说的是什么都有，大型的专精整合包不算。
    row(ResourceType::Modpack, "kitchen-sink", None),
    row(
        ResourceType::Modpack,
        "lightweight",
        Some((4481, "small-light")),
    ),
    row(ResourceType::Modpack, "magic", Some((4473, "magic"))),
    row(
        ResourceType::Modpack,
        "multiplayer",
        Some((4484, "multiplayer")),
    ),
    // CurseForge 整合包没有「优化」类；Vanilla+ 是玩法取向，不等于性能优化。
    row(ResourceType::Modpack, "optimization", None),
    row(ResourceType::Modpack, "quests", Some((4478, "quests"))),
    row(ResourceType::Modpack, "technology", Some((4472, "tech"))),
    // 资源包（classId 12）。CurseForge 资源包按分辨率与题材分，风格与内容类大多无对应；
    // 分辨率没有 8x 及以下与 48x 两档。
    row(ResourceType::ResourcePack, "8x-", None),
    row(ResourceType::ResourcePack, "16x", Some((393, "sixteen-x"))),
    row(
        ResourceType::ResourcePack,
        "32x",
        Some((394, "thirty-two-x")),
    ),
    row(ResourceType::ResourcePack, "48x", None),
    row(
        ResourceType::ResourcePack,
        "64x",
        Some((395, "sixty-four-x")),
    ),
    row(
        ResourceType::ResourcePack,
        "128x",
        Some((396, "one-twenty-eight-x")),
    ),
    row(
        ResourceType::ResourcePack,
        "256x",
        Some((397, "two-fifty-six-x")),
    ),
    row(
        ResourceType::ResourcePack,
        "512x+",
        Some((398, "five-twelve-x-and-beyond")),
    ),
    row(ResourceType::ResourcePack, "audio", None),
    row(ResourceType::ResourcePack, "blocks", None),
    row(ResourceType::ResourcePack, "combat", None),
    row(ResourceType::ResourcePack, "core-shaders", None),
    row(ResourceType::ResourcePack, "cursed", None),
    row(ResourceType::ResourcePack, "decoration", None),
    row(ResourceType::ResourcePack, "entities", None),
    row(ResourceType::ResourcePack, "environment", None),
    row(ResourceType::ResourcePack, "equipment", None),
    row(
        ResourceType::ResourcePack,
        "fonts",
        Some((5244, "font-packs")),
    ),
    row(ResourceType::ResourcePack, "gui", None),
    row(ResourceType::ResourcePack, "items", None),
    row(ResourceType::ResourcePack, "locale", None),
    row(
        ResourceType::ResourcePack,
        "modded",
        Some((4465, "mod-support")),
    ),
    row(ResourceType::ResourcePack, "models", None),
    row(
        ResourceType::ResourcePack,
        "realistic",
        Some((400, "photo-realistic")),
    ),
    row(ResourceType::ResourcePack, "simplistic", None),
    row(ResourceType::ResourcePack, "themed", None),
    row(ResourceType::ResourcePack, "tweaks", None),
    row(ResourceType::ResourcePack, "utility", None),
    row(ResourceType::ResourcePack, "vanilla-like", None),
    // 光影（classId 6552）。CurseForge 光影只有三类，特性与性能档都没有对应。
    row(ResourceType::Shader, "atmosphere", None),
    row(ResourceType::Shader, "bloom", None),
    row(ResourceType::Shader, "cartoon", None),
    row(ResourceType::Shader, "colored-lighting", None),
    row(ResourceType::Shader, "cursed", None),
    row(ResourceType::Shader, "fantasy", Some((6554, "fantasy"))),
    row(ResourceType::Shader, "foliage", None),
    row(ResourceType::Shader, "high", None),
    row(ResourceType::Shader, "low", None),
    row(ResourceType::Shader, "medium", None),
    row(ResourceType::Shader, "path-tracing", None),
    row(ResourceType::Shader, "pbr", None),
    row(ResourceType::Shader, "potato", None),
    row(ResourceType::Shader, "realistic", Some((6553, "realistic"))),
    row(ResourceType::Shader, "reflections", None),
    row(ResourceType::Shader, "screenshot", None),
    row(ResourceType::Shader, "semi-realistic", None),
    row(ResourceType::Shader, "shadows", None),
    row(
        ResourceType::Shader,
        "vanilla-like",
        Some((6555, "vanilla")),
    ),
];

/// 查某类型下某分类键的那一行；表里没有这一行返回 `None`（与「有行但值为 None」不同）。
pub fn lookup(resource_type: ResourceType, modrinth_key: &str) -> Option<&'static CategoryRow> {
    CATEGORY_TABLE
        .iter()
        .find(|r| r.resource_type == resource_type && r.modrinth_key == modrinth_key)
}

/// 一种类型下一组分类键对应的 CurseForge 分类 id（按键的顺序）。
///
/// CurseForge 的 `categoryIds` 要求列出的分类同时满足，与 Modrinth 分组的「与」一致，所以几个分类
/// 可以一次下推；但每个 id 只属于一个 class，几个类型的 id 混在一起就什么都搜不到，只能落在一种类型上。
/// 有键在这种类型下没有同义分类（或表里没有这一行）时返回这些键：该次搜索不发往 CurseForge。
pub fn curseforge_categories(
    resource_type: ResourceType,
    modrinth_keys: &[String],
) -> Result<Vec<u32>, Vec<String>> {
    let mut ids = Vec::new();
    let mut unmapped = Vec::new();
    for key in modrinth_keys {
        match lookup(resource_type, key).and_then(|r| r.curseforge) {
            Some((id, _)) => ids.push(id),
            None => unmapped.push(key.clone()),
        }
    }
    if unmapped.is_empty() {
        Ok(ids)
    } else {
        Err(unmapped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curseforge_fixture() -> Vec<serde_json::Value> {
        let raw = include_str!("../tests/fixtures/curseforge-categories-432.json");
        let doc: serde_json::Value = serde_json::from_str(raw).unwrap();
        doc["data"].as_array().unwrap().clone()
    }

    /// Modrinth 标签表里某类型的工程用的 `project_type`：数据包工程的分类归在 mod 名下。
    fn tag_project_type(resource_type: ResourceType) -> &'static str {
        match resource_type {
            ResourceType::DataPack => "mod",
            other => other
                .modrinth_project_type()
                .expect("发现页「全部」里的类型 Modrinth 都有"),
        }
    }

    #[test]
    fn every_modrinth_category_has_exactly_one_row_per_type() {
        let raw = include_str!("../tests/fixtures/modrinth-tag-category.json");
        let tags: Vec<serde_json::Value> = serde_json::from_str(raw).unwrap();
        for resource_type in ResourceType::DISCOVERABLE {
            let project_type = tag_project_type(resource_type);
            let mut expected: Vec<&str> = tags
                .iter()
                .filter(|t| t["project_type"] == serde_json::json!(project_type))
                .map(|t| t["name"].as_str().unwrap())
                .collect();
            expected.sort_unstable();
            let mut rows: Vec<&str> = CATEGORY_TABLE
                .iter()
                .filter(|r| r.resource_type == resource_type)
                .map(|r| r.modrinth_key)
                .collect();
            rows.sort_unstable();
            // 发现页展开后列出该类型的全部分类：少一行那个分类在 CurseForge 一侧无从换算，
            // 多一行（重复或接口之外的键）没人测，迟早与平台脱节。
            assert_eq!(
                rows, expected,
                "{resource_type:?} 的分类与 Modrinth 标签表不一致"
            );
        }
        assert_eq!(CATEGORY_TABLE.len(), 19 + 19 + 10 + 29 + 19);
    }

    #[test]
    fn mapped_ids_exist_in_the_real_response_under_the_right_class() {
        let categories = curseforge_fixture();
        let mut mapped = 0;
        for r in CATEGORY_TABLE {
            let Some((id, slug)) = r.curseforge else {
                continue;
            };
            mapped += 1;
            let entry = categories
                .iter()
                .find(|c| c["id"] == serde_json::json!(id))
                .unwrap_or_else(|| {
                    panic!(
                        "夹具里没有分类 id {id}（{:?} / {}）",
                        r.resource_type, r.modrinth_key
                    )
                });
            assert_eq!(
                entry["classId"],
                serde_json::json!(r.resource_type.curseforge_class_id()),
                "分类 {id} 不属于 {:?} 的 class",
                r.resource_type
            );
            assert_eq!(entry["slug"], serde_json::json!(slug), "分类 {id} 的 slug");
        }
        assert_eq!(mapped, 35, "已对上的分类数变了，核对表与夹具");
    }

    #[test]
    fn lookup_distinguishes_missing_row_from_unmapped_row() {
        assert_eq!(
            lookup(ResourceType::Mod, "optimization").and_then(|r| r.curseforge),
            Some((6814, "performance"))
        );
        let unmapped = lookup(ResourceType::Shader, "potato").expect("potato 有行");
        assert_eq!(unmapped.curseforge, None);
        assert!(lookup(ResourceType::Shader, "technology").is_none());
        assert!(lookup(ResourceType::Mod, "no-such-key").is_none());
    }

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn several_keys_map_within_one_type_or_name_the_unmapped_ones() {
        assert_eq!(
            curseforge_categories(ResourceType::Mod, &keys(&["food", "storage"])),
            Ok(vec![436, 420])
        );
        assert_eq!(
            curseforge_categories(ResourceType::ResourcePack, &keys(&["32x", "modded"])),
            Ok(vec![394, 4465])
        );
        // 同一个键在不同类型下各有各的 id，也可能只在一种类型下有。
        assert_eq!(
            curseforge_categories(ResourceType::DataPack, &keys(&["technology"])),
            Ok(vec![6951])
        );
        assert_eq!(
            curseforge_categories(ResourceType::Modpack, &keys(&["optimization"])),
            Err(keys(&["optimization"]))
        );
        // 有一个对不上，整组都不下推，并按原顺序列出对不上的那几个。
        assert_eq!(
            curseforge_categories(
                ResourceType::Mod,
                &keys(&["decoration", "technology", "economy"])
            ),
            Err(keys(&["decoration", "economy"]))
        );
        // 表里没有这一行（别的类型的键）同样算对不上。
        assert_eq!(
            curseforge_categories(ResourceType::Shader, &keys(&["technology"])),
            Err(keys(&["technology"]))
        );
        assert_eq!(
            curseforge_categories(ResourceType::Mod, &[]),
            Ok(Vec::new())
        );
    }
}
