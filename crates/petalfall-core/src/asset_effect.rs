//! 先放过的资源文件（[`petalfall_install::missing_assets`]）里，缺一个就波及整局游戏的几样：字形、界面语言与声音总表。
//!
//! 别的资源文件缺几个只是少几段声音。这几样缺了，玩家看到的是满屏方块、英文界面或全程没有声音，多半以为游戏或整合包
//! 坏了，所以照样放过，但要说清后果。缺了之后的表现按文件的用途定。

use std::collections::BTreeSet;

use petalfall_install::{GameLayout, MissingAssets};
use petalfall_version::AssetObjectsIndex;
use serde::Serialize;

use crate::game_lang::language_code;

/// 缺的资源文件让这一局变成什么样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetEffect {
    /// 缺 `unifont.zip`，或缺引用它的 `include/unifont.json`（客户端 jar 里的同名文件是空的）：游戏自带的小字体里没有
    /// 的文字（中文都在内）显示为方块。
    Glyphs,
    /// 缺当前语言的语言文件，或缺列着全部语言的 `pack.mcmeta`：界面变成英文。
    Language,
    /// 缺 `sounds.json`：哪一段声音都查不到，游戏没有声音。
    Sound,
}

impl AssetEffect {
    /// 写进启动日志的说法，接在「游戏中可能」后面。
    fn log_text(self) -> &'static str {
        match self {
            AssetEffect::Glyphs => "中文显示为方块",
            AssetEffect::Language => "界面变为英文",
            AssetEffect::Sound => "没有声音",
        }
    }
}

/// `missing` 里的文件让这一局变成什么样，没有波及整局的就是空的。`language` 是这一局的界面语言（见
/// [`crate::game_lang::upcoming_language`]），用的是游戏默认语言时为 `None`：英文在客户端 jar 里，缺什么都还在。
pub(crate) fn effects_of_missing(
    missing: &MissingAssets,
    layout: &GameLayout,
    index: &AssetObjectsIndex,
    language: Option<&str>,
) -> Vec<AssetEffect> {
    let effects: BTreeSet<AssetEffect> = index
        .objects
        .iter()
        .filter_map(|(logical, object)| Some((effect_of(logical, language)?, object)))
        .filter(|(_, object)| missing.contains(&layout.asset_object_path(&object.hash)))
        .map(|(effect, _)| effect)
        .collect();
    effects.into_iter().collect()
}

/// 缺这一个资源文件的后果，`logical` 是它在资源索引里的逻辑名。1.6 的索引不带 `minecraft/` 这一级。
fn effect_of(logical: &str, language: Option<&str>) -> Option<AssetEffect> {
    match logical.strip_prefix("minecraft/").unwrap_or(logical) {
        "font/unifont.zip" | "font/include/unifont.json" => Some(AssetEffect::Glyphs),
        "sounds.json" => Some(AssetEffect::Sound),
        "pack.mcmeta" => language.map(|_| AssetEffect::Language),
        _ => {
            let code = language_code(logical)?;
            language
                .is_some_and(|current| current.eq_ignore_ascii_case(code))
                .then_some(AssetEffect::Language)
        }
    }
}

/// 有 `count` 个资源文件先放过时写进启动日志的提醒。
pub(crate) fn missing_assets_warning(count: usize, effects: &[AssetEffect]) -> String {
    let outcome = if effects.is_empty() {
        "缺少部分声音或语言".to_owned()
    } else {
        let texts: Vec<&str> = effects.iter().map(|effect| effect.log_text()).collect();
        texts.join("、")
    };
    format!("有 {count} 个资源文件未下载完，游戏中可能{outcome}。下次启动前会再次补全")
}

#[cfg(test)]
mod tests {
    use petalfall_download::{BatchReport, DownloadTask, Error, TaskFailure};

    use super::*;

    const INDEX: [&str; 8] = [
        "minecraft/font/include/unifont.json",
        "minecraft/font/unifont.zip",
        "minecraft/font/unifont_jp.zip",
        "minecraft/lang/ja_jp.json",
        "minecraft/lang/zh_cn.json",
        "minecraft/sounds.json",
        "minecraft/sounds/step/grass1.ogg",
        "pack.mcmeta",
    ];

    /// 索引里有这些逻辑名、其中 `missing` 没下完时的后果。
    fn effects(names: &[&str], missing: &[&str], language: Option<&str>) -> Vec<AssetEffect> {
        let layout = GameLayout::new("/mc");
        let hash = |name: &str| {
            let at = names.iter().position(|known| *known == name).unwrap();
            format!("{at:040x}")
        };
        let objects: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| {
                let object = serde_json::json!({ "hash": hash(name), "size": 1 });
                ((*name).to_owned(), object)
            })
            .collect();
        let index = serde_json::json!({ "objects": objects }).to_string();
        let report = BatchReport {
            total: missing.len(),
            succeeded: 0,
            failures: missing
                .iter()
                .map(|name| TaskFailure {
                    task: DownloadTask::new("https://e/", layout.asset_object_path(&hash(name))),
                    error: Error::Status {
                        url: "https://e/".to_owned(),
                        status: 404,
                    },
                })
                .collect(),
        };
        let missing = MissingAssets::tolerate(&report, &layout, 1000).unwrap();
        let index = AssetObjectsIndex::from_json_str(&index).unwrap();
        effects_of_missing(&missing, &layout, &index, language)
    }

    #[test]
    fn only_the_files_the_whole_game_depends_on_have_an_effect() {
        use AssetEffect::{Glyphs, Language, Sound};
        let of = |missing: &[&str], language| effects(&INDEX, missing, language);
        let zh = Some("zh_cn");

        assert_eq!(of(&["minecraft/sounds/step/grass1.ogg"], zh), []);
        assert_eq!(of(&["minecraft/font/unifont_jp.zip"], zh), []);
        assert_eq!(of(&["minecraft/font/unifont.zip"], zh), [Glyphs]);
        assert_eq!(of(&["minecraft/font/include/unifont.json"], zh), [Glyphs]);
        assert_eq!(of(&["minecraft/sounds.json"], zh), [Sound]);
        assert_eq!(of(&["minecraft/lang/zh_cn.json"], zh), [Language]);
        assert_eq!(of(&["minecraft/lang/ja_jp.json"], zh), [], "别的语言");
        assert_eq!(of(&["pack.mcmeta"], zh), [Language]);
        assert_eq!(of(&INDEX, zh), [Glyphs, Language, Sound], "各说一次");
        assert_eq!(of(&INDEX, None), [Glyphs, Sound], "本来就是英文界面");
    }

    /// 1.6 的索引没有 `minecraft/` 这一级，1.11 之前语言码带大写。
    #[test]
    fn older_indexes_spell_the_same_files_differently() {
        let names = ["lang/zh_CN.lang", "pack.mcmeta", "sound/step/grass1.ogg"];
        assert_eq!(
            effects(&names, &["lang/zh_CN.lang"], Some("zh_cn")),
            [AssetEffect::Language]
        );
        assert_eq!(
            effects(&names, &["sound/step/grass1.ogg"], Some("zh_cn")),
            []
        );
    }

    #[test]
    fn the_log_line_names_what_the_player_will_see() {
        assert_eq!(
            missing_assets_warning(3, &[]),
            "有 3 个资源文件未下载完，游戏中可能缺少部分声音或语言。下次启动前会再次补全"
        );
        assert_eq!(
            missing_assets_warning(2, &[AssetEffect::Glyphs, AssetEffect::Sound]),
            "有 2 个资源文件未下载完，游戏中可能中文显示为方块、没有声音。下次启动前会再次补全"
        );
    }
}
