use super::*;
use petalfall_version::AssetObject;
use std::collections::BTreeMap;

/// 下面几组键节选自官方资源索引，覆盖了语言键写法变化的每一处。
/// 1.5.2（pre-1.6）：索引里没有语言文件，语言在客户端 jar 里。
const V1_5_2: &[&str] = &["sound/step/grass1.ogg", "music/calm1.ogg"];
/// 1.6.4（legacy）：没有 `minecraft/` 前缀。
const V1_6_4: &[&str] = &[
    "lang/de_DE.lang",
    "lang/en_GB.lang",
    "lang/nn_NO.lang",
    "lang/no_NO.lang",
    "lang/pt_BR.lang",
    "lang/pt_PT.lang",
    "lang/zh_CN.lang",
    "lang/zh_TW.lang",
];
/// 1.7.10：`minecraft/` 与 `realms/` 各有一份，大小写是 `zh_CN`。
const V1_7_10: &[&str] = &[
    "minecraft/lang/de_DE.lang",
    "minecraft/lang/en_GB.lang",
    "minecraft/lang/fr_FR.lang",
    "minecraft/lang/zh_CN.lang",
    "minecraft/lang/zh_TW.lang",
    "realms/lang/de_DE.lang",
    "realms/lang/zh_CN.lang",
];
/// 1.8.9 写法同 1.7.10。
const V1_8_9: &[&str] = &["minecraft/lang/zh_CN.lang", "minecraft/lang/zh_TW.lang"];
/// 1.10.2：大写区域的最后一个大版本。
const V1_10_2: &[&str] = &[
    "minecraft/lang/zh_CN.lang",
    "minecraft/lang/zh_TW.lang",
    "realms/lang/zh_CN.lang",
];
/// 1.11.2：大小写换成 `zh_cn`，扩展名还是 `.lang`。
const V1_11_2: &[&str] = &[
    "minecraft/lang/de_at.lang",
    "minecraft/lang/de_de.lang",
    "minecraft/lang/zh_cn.lang",
    "minecraft/lang/zh_tw.lang",
    "realms/lang/zh_cn.lang",
];
/// 1.12.2 写法同 1.11.2。
const V1_12_2: &[&str] = &["minecraft/lang/zh_cn.lang", "minecraft/lang/zh_tw.lang"];
/// 1.13.2：扩展名换成 `.json`，还没有 `zh_hk`。
const V1_13_2: &[&str] = &[
    "minecraft/lang/zh_cn.json",
    "minecraft/lang/zh_tw.json",
    "realms/lang/zh_cn.json",
];
/// 1.20.1：有 `zh_hk`，`en_us` 在客户端 jar 里，索引里没有。
const V1_20_1: &[&str] = &[
    "minecraft/lang/ca_es.json",
    "minecraft/lang/de_at.json",
    "minecraft/lang/de_de.json",
    "minecraft/lang/en_gb.json",
    "minecraft/lang/es_es.json",
    "minecraft/lang/es_mx.json",
    "minecraft/lang/fr_fr.json",
    "minecraft/lang/ja_jp.json",
    "minecraft/lang/ko_kr.json",
    "minecraft/lang/lzh.json",
    "minecraft/lang/nn_no.json",
    "minecraft/lang/no_no.json",
    "minecraft/lang/pt_br.json",
    "minecraft/lang/pt_pt.json",
    "minecraft/lang/ru_ru.json",
    "minecraft/lang/zh_cn.json",
    "minecraft/lang/zh_hk.json",
    "minecraft/lang/zh_tw.json",
];
/// 1.21.1 的 `realms/` 下只有一个 `en_us`，它不是游戏语言；26.3 也是这样。
const V1_21_1: &[&str] = &[
    "minecraft/lang/zh_cn.json",
    "minecraft/lang/zh_hk.json",
    "minecraft/lang/zh_tw.json",
    "realms/lang/en_us.json",
];

fn index(keys: &[&str]) -> AssetObjectsIndex {
    let objects: BTreeMap<String, AssetObject> = keys
        .iter()
        .map(|key| {
            let object = AssetObject {
                hash: "ab".repeat(20),
                size: 1,
            };
            ((*key).to_owned(), object)
        })
        .collect();
    AssetObjectsIndex {
        objects,
        ..AssetObjectsIndex::default()
    }
}

fn code(code: &str) -> GameLanguage {
    GameLanguage::Code(code.to_owned())
}

#[test]
fn system_language_resolves_against_the_index_of_each_version() {
    use GameLanguage::{GameDefault, Unavailable};
    let cases: &[(&str, &[&str], GameLanguage)] = &[
        // 简体：各种写法归 zh_cn，大小写跟着索引走。
        ("zh-CN", V1_21_1, code("zh_cn")),
        ("zh-CN", V1_20_1, code("zh_cn")),
        ("zh-CN", V1_13_2, code("zh_cn")),
        ("zh-CN", V1_12_2, code("zh_cn")),
        ("zh-CN", V1_11_2, code("zh_cn")),
        ("zh-CN", V1_10_2, code("zh_CN")),
        ("zh-CN", V1_8_9, code("zh_CN")),
        ("zh-CN", V1_7_10, code("zh_CN")),
        ("zh-CN", V1_6_4, code("zh_CN")),
        ("zh-Hans", V1_20_1, code("zh_cn")),
        ("zh-Hans-CN", V1_20_1, code("zh_cn")),
        ("zh-Hans-HK", V1_20_1, code("zh_cn")),
        ("zh-SG", V1_20_1, code("zh_cn")),
        ("zh-Hans-SG", V1_7_10, code("zh_CN")),
        ("zh", V1_20_1, code("zh_cn")),
        ("zh_CN", V1_20_1, code("zh_cn")),
        // 繁体。
        ("zh-TW", V1_20_1, code("zh_tw")),
        ("zh-TW", V1_7_10, code("zh_TW")),
        ("zh-Hant", V1_20_1, code("zh_tw")),
        ("zh-Hant-TW", V1_6_4, code("zh_TW")),
        // 香港优先 zh_hk，老版本没有时退到 zh_tw；澳门同理。
        ("zh-HK", V1_20_1, code("zh_hk")),
        ("zh-Hant-HK", V1_21_1, code("zh_hk")),
        ("zh-MO", V1_20_1, code("zh_hk")),
        ("zh-HK", V1_13_2, code("zh_tw")),
        ("zh-HK", V1_11_2, code("zh_tw")),
        ("zh-HK", V1_7_10, code("zh_TW")),
        // 索引里没有 en_us，但它就是游戏默认语言，不算找不到。
        ("en-US", V1_21_1, GameDefault),
        ("en-US", V1_7_10, GameDefault),
        ("en-US", V1_5_2, GameDefault),
        ("en", V1_20_1, GameDefault),
        ("en-IN", V1_20_1, GameDefault),
        ("en-NZ", V1_7_10, GameDefault),
        ("en-GB", V1_20_1, code("en_gb")),
        ("en-GB", V1_7_10, code("en_GB")),
        // 其它语言先精确匹配，没有就退到默认区域。
        ("de-AT", V1_20_1, code("de_at")),
        ("de-AT", V1_7_10, code("de_DE")),
        ("de-LU", V1_20_1, code("de_de")),
        ("de-DE-u-co-phonebk", V1_20_1, code("de_de")),
        ("fr-BE", V1_20_1, code("fr_fr")),
        ("es-MX", V1_20_1, code("es_mx")),
        ("es-419", V1_20_1, code("es_es")),
        ("pt-PT", V1_20_1, code("pt_pt")),
        ("pt-AO", V1_20_1, code("pt_br")),
        ("pt", V1_6_4, code("pt_BR")),
        ("ja", V1_20_1, code("ja_jp")),
        ("ko-KR", V1_20_1, code("ko_kr")),
        ("ru-BY", V1_20_1, code("ru_ru")),
        ("ca-ES-valencia", V1_20_1, code("ca_es")),
        // 书面挪威语在游戏里叫 no_no，索引里没有 nb_no。
        ("nb-NO", V1_20_1, code("no_no")),
        ("nb-NO", V1_6_4, code("no_NO")),
        ("nn-NO", V1_20_1, code("nn_no")),
        // 表外的语言没有精确匹配就不写，索引里没有的语言也不写。
        ("sw-KE", V1_20_1, Unavailable),
        ("xx", V1_20_1, Unavailable),
        ("", V1_20_1, Unavailable),
        ("zh-CN", V1_5_2, Unavailable),
        ("zh-CN", &[], Unavailable),
        ("ko-KR", &["minecraft/lang/zh_cn.json"], Unavailable),
        ("zh-HK", &["minecraft/lang/zh_cn.json"], Unavailable),
        // realms 的语言文件不是游戏语言。
        ("fr-FR", &["realms/lang/fr_fr.json"], Unavailable),
        ("zh-CN", &["realms/lang/zh_cn.lang"], Unavailable),
        // 语言目录外面的同名文件也不是。
        ("zh-CN", &["minecraft/texts/zh_cn.json"], Unavailable),
        ("zh-CN", &["minecraft/lang/zh_cn.png"], Unavailable),
    ];
    for (system, keys, expected) in cases {
        assert_eq!(
            resolve_game_language(system, &index(keys)),
            *expected,
            "系统语言 {system}，索引 {keys:?}"
        );
    }
}

/// 与 [`fill`] 同一条路：系统语言先查索引，查到的语言码再和现有内容合成要写的内容。
fn filled(
    system: &str,
    keys: &[&str],
    existing: Option<&[u8]>,
    skip_onboarding: bool,
) -> Option<Vec<u8>> {
    let language = match resolve_game_language(system, &index(keys)) {
        GameLanguage::Code(code) => Some(code),
        GameLanguage::GameDefault | GameLanguage::Unavailable => None,
    };
    fill_options(existing, language.as_deref(), skip_onboarding, false).map(|(content, _)| content)
}

fn text(content: &str) -> Option<&[u8]> {
    Some(content.as_bytes())
}

#[test]
fn missing_lines_are_filled_in_one_write_and_existing_ones_stay() {
    type Case<'a> = (
        &'a str,
        &'a [&'a str],
        Option<&'a [u8]>,
        bool,
        Option<&'a [u8]>,
    );
    const SKIP: &str = "onboardAccessibility:false\n";
    let cases: &[Case] = &[
        // 文件不存在：语言与引导写进同一份内容，语言码的大小写跟着索引。
        (
            "zh-CN",
            V1_21_1,
            None,
            true,
            text("lang:zh_cn\nonboardAccessibility:false\n"),
        ),
        (
            "zh-CN",
            V1_7_10,
            None,
            true,
            text("lang:zh_CN\nonboardAccessibility:false\n"),
        ),
        (
            "zh-CN",
            V1_6_4,
            None,
            true,
            text("lang:zh_CN\nonboardAccessibility:false\n"),
        ),
        (
            "zh-TW",
            V1_20_1,
            None,
            true,
            text("lang:zh_tw\nonboardAccessibility:false\n"),
        ),
        (
            "zh-HK",
            V1_21_1,
            None,
            true,
            text("lang:zh_hk\nonboardAccessibility:false\n"),
        ),
        (
            "zh-HK",
            V1_13_2,
            None,
            true,
            text("lang:zh_tw\nonboardAccessibility:false\n"),
        ),
        // 不写语言时引导照写。
        ("en-US", V1_21_1, None, true, text(SKIP)),
        ("sw-KE", V1_21_1, None, true, text(SKIP)),
        ("zh-CN", V1_5_2, None, true, text(SKIP)),
        // 开关关掉：不写引导。新文件只有语言时带上数据版本，否则游戏会把引导标成走过。
        (
            "zh-CN",
            V1_21_1,
            None,
            false,
            text("version:3319\nlang:zh_cn\n"),
        ),
        (
            "zh-CN",
            V1_7_10,
            None,
            false,
            text("version:3319\nlang:zh_CN\n"),
        ),
        ("en-US", V1_21_1, None, false, None),
        ("sw-KE", V1_21_1, None, false, None),
        // 已有文件（有内容）：缺哪行补哪行，换行风格跟随原文件，不额外声明数据版本。
        (
            "zh-CN",
            V1_21_1,
            text("version:3955\r\nfov:0.5\r\n"),
            true,
            text("version:3955\r\nfov:0.5\r\nlang:zh_cn\r\nonboardAccessibility:false\r\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("fov:0.5\n"),
            true,
            text("fov:0.5\nlang:zh_cn\nonboardAccessibility:false\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("fov:0.5\n"),
            false,
            text("fov:0.5\nlang:zh_cn\n"),
        ),
        (
            "en-US",
            V1_21_1,
            text("fov:0.5\r\n"),
            true,
            text("fov:0.5\r\nonboardAccessibility:false\r\n"),
        ),
        ("en-US", V1_21_1, text("fov:0.5\r\n"), false, None),
        // 已有文件是空的（只有空白）：里面没有要迁移的内容，开关关掉时带上数据版本，没有语言可写也带，
        // 不然游戏读到这份空文件就把引导标成走过；原有的空白逐字节保留，换行跟着它走。
        (
            "zh-CN",
            V1_21_1,
            text(""),
            false,
            text("version:3319\nlang:zh_cn\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("\r\n \t\r\n"),
            false,
            text("\r\n \t\r\nversion:3319\r\nlang:zh_cn\r\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text(""),
            true,
            text("lang:zh_cn\nonboardAccessibility:false\n"),
        ),
        ("en-US", V1_21_1, text(""), false, text("version:3319\n")),
        (
            "en-US",
            V1_21_1,
            text("\r\n"),
            false,
            text("\r\nversion:3319\r\n"),
        ),
        (
            "en-US",
            V1_21_1,
            text("\n"),
            true,
            text("\nonboardAccessibility:false\n"),
        ),
        // 只有 BOM（或 BOM 加空白）的也是空文件：BOM 原样留在开头自成一行，补的行接在后面。
        (
            "zh-CN",
            V1_21_1,
            text("\u{feff}"),
            false,
            text("\u{feff}\nversion:3319\nlang:zh_cn\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("\u{feff}\r\n"),
            false,
            text("\u{feff}\r\nversion:3319\r\nlang:zh_cn\r\n"),
        ),
        (
            "en-US",
            V1_21_1,
            text("\u{feff}"),
            false,
            text("\u{feff}\nversion:3319\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("\u{feff}"),
            true,
            text("\u{feff}\nlang:zh_cn\nonboardAccessibility:false\n"),
        ),
        // BOM 后面有内容的照旧是有内容的文件，不声明数据版本。
        (
            "zh-CN",
            V1_21_1,
            text("\u{feff}fov:0.5\n"),
            false,
            text("\u{feff}fov:0.5\nlang:zh_cn\n"),
        ),
        // 已有 lang 不动，哪怕和系统语言不一样。
        (
            "zh-CN",
            V1_21_1,
            text("lang:en_us\r\nfov:0.5\r\n"),
            true,
            text("lang:en_us\r\nfov:0.5\r\nonboardAccessibility:false\r\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("lang:en_us\r\nfov:0.5\r\n"),
            false,
            None,
        ),
        // 已有引导行不动，不管是开是关、开关怎么设。
        (
            "zh-CN",
            V1_21_1,
            text("onboardAccessibility:true\n"),
            true,
            text("onboardAccessibility:true\nlang:zh_cn\n"),
        ),
        (
            "zh-CN",
            V1_21_1,
            text("onboardAccessibility:false\n"),
            false,
            text("onboardAccessibility:false\nlang:zh_cn\n"),
        ),
        // 两行都有时什么都不写。
        (
            "zh-CN",
            V1_21_1,
            text("lang:de_de\nonboardAccessibility:true\n"),
            true,
            None,
        ),
        (
            "zh-CN",
            V1_21_1,
            text("lang:de_de\nonboardAccessibility:true\n"),
            false,
            None,
        ),
    ];
    for (system, keys, existing, skip, expected) in cases {
        assert_eq!(
            filled(system, keys, *existing, *skip).as_deref(),
            *expected,
            "系统语言 {system}，原内容 {:?}，开关 {skip}",
            existing.map(String::from_utf8_lossy),
        );
    }
}

#[test]
fn only_a_real_line_counts_as_already_set() {
    let cases: &[(&[u8], &[u8], bool)] = &[
        (b"lang:en_us\n", LANG_KEY, true),
        (b"fov:90\nlang:de_de\nguiScale:2\n", LANG_KEY, true),
        (b"fov:90\r\nlang:zh_CN\r\nguiScale:2\r\n", LANG_KEY, true),
        (b"fov:90\nlang:ja_jp", LANG_KEY, true),
        // 值是空的也是一行 lang，不替玩家判断它对不对。
        (b"lang:\n", LANG_KEY, true),
        (b"\xff\xfe:\xd6\xd0\nlang:zh_cn\n", LANG_KEY, true),
        (b"", LANG_KEY, false),
        (b"fov:90\n", LANG_KEY, false),
        (b"fov:90\r\nguiScale:2\r\n", LANG_KEY, false),
        (b"language:zh_cn\n", LANG_KEY, false),
        (b"xlang:zh_cn\n", LANG_KEY, false),
        (b" lang:zh_cn\n", LANG_KEY, false),
        (b"Lang:zh_cn\n", LANG_KEY, false),
        (b"key_key.lang:key.keyboard.l\n", LANG_KEY, false),
        (b"lang\n", LANG_KEY, false),
        (b"onboardAccessibility:true\n", ONBOARDING_KEY, true),
        (
            b"fov:90\r\nonboardAccessibility:false\r\n",
            ONBOARDING_KEY,
            true,
        ),
        (b"onboardAccessibility:", ONBOARDING_KEY, true),
        (b"fov:90\n", ONBOARDING_KEY, false),
        (b"onboardAccessibility\n", ONBOARDING_KEY, false),
        (b"xonboardAccessibility:false\n", ONBOARDING_KEY, false),
    ];
    for (options, key, expected) in cases {
        assert_eq!(
            has_line(options, key),
            *expected,
            "{:?}",
            String::from_utf8_lossy(options)
        );
    }
}

#[test]
fn existing_language_takes_the_spelling_of_the_version_being_launched() {
    type Case<'a> = (&'a [u8], &'a [&'a str], Option<&'a [u8]>);
    let cases: &[Case] = &[
        // 新版写下的小写，老版不认，会退回英文。
        (
            b"lang:zh_cn\nonboardAccessibility:false\n",
            V1_8_9,
            Some(b"lang:zh_CN\nonboardAccessibility:false\n"),
        ),
        (b"lang:zh_cn\n", V1_7_10, Some(b"lang:zh_CN\n")),
        (b"lang:zh_cn\n", V1_6_4, Some(b"lang:zh_CN\n")),
        (
            b"lang:zh_tw\r\nfov:0.5\r\n",
            V1_7_10,
            Some(b"lang:zh_TW\r\nfov:0.5\r\n"),
        ),
        (b"lang:de_de\n", V1_7_10, Some(b"lang:de_DE\n")),
        // 反过来：带着 version: 行的大写，新版不走自己的小写迁移，同样退回英文。
        (
            b"version:2586\nlang:zh_CN\n",
            V1_20_1,
            Some(b"version:2586\nlang:zh_cn\n"),
        ),
        (
            b"lang:zh_CN\nfov:0.5",
            V1_12_2,
            Some(b"lang:zh_cn\nfov:0.5"),
        ),
        // 其余内容逐字节留着，换行也不动。
        (
            b"\xff\xfe:1\r\nlang:zh_cn\r\nfov:0.5",
            V1_8_9,
            Some(b"\xff\xfe:1\r\nlang:zh_CN\r\nfov:0.5"),
        ),
        // 写法已经是这个版本的：不用写。
        (b"lang:zh_CN\n", V1_8_9, None),
        (b"lang:zh_cn\n", V1_20_1, None),
        // 不是同一门语言，或这个版本没有这门语言：不替玩家换语言。
        (b"lang:ja_jp\n", V1_8_9, None),
        (b"lang:zh_hk\n", V1_7_10, None),
        (b"lang:en_us\n", V1_7_10, None),
        (b"lang:\n", V1_8_9, None),
        (b"lang:\xd6\xd0\n", V1_8_9, None),
        // 索引里没有语言（1.5.2）：无从判断写法。
        (b"lang:zh_cn\n", V1_5_2, None),
        // realms 的语言文件不算。
        (b"lang:zh_cn\n", &["realms/lang/zh_CN.lang"], None),
        // 名字里带 lang 的别的键。
        (b"xlang:zh_cn\nkey_key.lang:zh_cn\n", V1_8_9, None),
        (b"fov:0.5\n", V1_8_9, None),
        (b"", V1_8_9, None),
    ];
    for (options, keys, expected) in cases {
        assert_eq!(
            respell_language(options, &index_languages(&index(keys))).as_deref(),
            *expected,
            "原内容 {:?}，索引 {keys:?}",
            String::from_utf8_lossy(options),
        );
    }
}

/// 随机内容：改写法只动 `lang:` 行的值，文件长度不变，其它位置一个字节不差。
#[test]
fn respelling_only_touches_the_language_value() {
    let languages = index(V1_8_9);
    let languages = index_languages(&languages);
    for _ in 0..200 {
        let noise = || -> Vec<u8> {
            std::iter::repeat_with(|| fastrand::u8(..))
                .filter(|byte| !matches!(byte, b'\n' | b'\r'))
                .take(fastrand::usize(0..512))
                .collect()
        };
        let (before, after) = (noise(), noise());
        let lang = b"\nlang:zh_cn\n";
        let options = [&before[..], lang, &after[..]].concat();

        let written = respell_language(&options, &languages).unwrap();

        let expected = [&before[..], b"\nlang:zh_CN\n", &after[..]].concat();
        assert_eq!(written, expected);
    }
}

#[test]
fn added_lines_follow_the_newline_style_of_the_file() {
    let cases: &[(&[u8], &[u8])] = &[
        (b"", b"lang:zh_cn\n"),
        (b"fov:90\n", b"fov:90\nlang:zh_cn\n"),
        (b"fov:90", b"fov:90\nlang:zh_cn\n"),
        (
            b"fov:90\r\nguiScale:2\r\n",
            b"fov:90\r\nguiScale:2\r\nlang:zh_cn\r\n",
        ),
        (
            b"fov:90\r\nguiScale:2",
            b"fov:90\r\nguiScale:2\r\nlang:zh_cn\r\n",
        ),
        // 不是 UTF-8 的内容也要原样留着。
        (b"\xd6\xd0:1\r\n", b"\xd6\xd0:1\r\nlang:zh_cn\r\n"),
    ];
    for (options, expected) in cases {
        assert_eq!(
            with_lines(options, &["lang:zh_cn".to_owned()]),
            *expected,
            "{:?}",
            String::from_utf8_lossy(options)
        );
    }
}

/// 随机内容：原文件必须一个字节不差地留在开头，新增的只有末尾缺的行。
#[test]
fn appending_keeps_every_original_byte() {
    let lines = ["lang:zh_CN".to_owned(), SKIP_ONBOARDING_LINE.to_owned()];
    for _ in 0..200 {
        let options: Vec<u8> = std::iter::repeat_with(|| fastrand::u8(..))
            .take(fastrand::usize(0..2048))
            .collect();
        let written = with_lines(&options, &lines);
        assert!(written.starts_with(&options));
        let added = &written[options.len()..];
        assert!(
            [
                &b"lang:zh_CN\nonboardAccessibility:false\n"[..],
                b"lang:zh_CN\r\nonboardAccessibility:false\r\n",
                b"\nlang:zh_CN\nonboardAccessibility:false\n",
                b"\r\nlang:zh_CN\r\nonboardAccessibility:false\r\n",
            ]
            .contains(&added),
            "{added:?}"
        );
        assert!(has_line(&written, LANG_KEY));
        assert!(has_line(&written, ONBOARDING_KEY));
    }
}

struct Scene {
    _tmp: tempfile::TempDir,
    layout: GameLayout,
    working_dir: std::path::PathBuf,
}

/// 索引 `lang-test` 在本地，内容是给定的键。
fn scene(keys: &[&str]) -> Scene {
    let tmp = tempfile::tempdir().unwrap();
    let layout = GameLayout::new(tmp.path().join(".minecraft"));
    let path = layout.asset_index_json("lang-test").unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_vec(&index(keys)).unwrap()).unwrap();
    let working_dir = tmp.path().join("instance");
    std::fs::create_dir_all(&working_dir).unwrap();
    Scene {
        _tmp: tmp,
        layout,
        working_dir,
    }
}

impl Scene {
    async fn fill_with(
        &self,
        system: Option<&str>,
        asset_index_id: Option<&str>,
        skip_onboarding: bool,
    ) -> OptionsReport {
        let inputs = OptionsInputs {
            system,
            asset_index_id,
            skip_onboarding,
            follow_system: true,
        };
        fill_missing_options(&inputs, &self.layout, &self.working_dir).await
    }

    /// 关掉「游戏语言跟随系统语言」的一次补全；系统语言是中文，索引也在，只差这个开关。
    async fn fill_without_following(&self, skip_onboarding: bool) -> OptionsReport {
        let inputs = OptionsInputs {
            system: Some("zh-CN"),
            asset_index_id: Some("lang-test"),
            skip_onboarding,
            follow_system: false,
        };
        fill_missing_options(&inputs, &self.layout, &self.working_dir).await
    }

    /// 默认配置下的一次补全，不该有任何失败。
    async fn fill(&self, system: Option<&str>) -> Vec<String> {
        let report = self.fill_with(system, Some("lang-test"), true).await;
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        report.notes
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.working_dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn options(&self) -> Option<Vec<u8>> {
        self.read(OPTIONS_FILE)
    }

    fn read(&self, relative: &str) -> Option<Vec<u8>> {
        match std::fs::read(self.working_dir.join(relative)) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => panic!("读 {relative} 失败：{err}"),
        }
    }
}

const SKIPPED: &str = "已跳过游戏的首次无障碍引导";
const RESPELLED: &str = "游戏语言的写法已更换为此版本的大小写";

#[tokio::test]
async fn missing_options_file_is_created_with_both_lines() {
    let scene = scene(V1_7_10);
    let notes = scene.fill(Some("zh-CN")).await;
    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_CN\nonboardAccessibility:false\n"
    );
    assert_eq!(notes, ["游戏语言设为 zh_CN，跟随系统语言 zh-CN", SKIPPED]);
}

#[tokio::test]
async fn options_file_gets_the_missing_lines_appended() {
    let scene = scene(V1_21_1);
    let original = b"version:3955\r\nfov:0.5\r\n\xff\xfe:1\r\nguiScale:2";
    scene.write(OPTIONS_FILE, original);

    scene.fill(Some("zh-HK")).await;

    let mut expected = original.to_vec();
    expected.extend_from_slice(b"\r\nlang:zh_hk\r\nonboardAccessibility:false\r\n");
    assert_eq!(scene.options().unwrap(), expected);
}

/// 共用 options.txt 的版本之间换着玩：语言不变，写法换成这一局的版本认的。
#[tokio::test]
async fn existing_language_is_respelled_for_the_version_being_launched() {
    let scene = scene(V1_8_9);
    scene.write(OPTIONS_FILE, b"lang:zh_cn\nonboardAccessibility:false\n");

    let notes = scene.fill(Some("en-US")).await;

    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_CN\nonboardAccessibility:false\n"
    );
    assert_eq!(notes, [RESPELLED]);
}

/// 改写法和补引导是同一次写入。
#[tokio::test]
async fn respelling_and_the_missing_onboarding_line_land_together() {
    let scene = scene(V1_7_10);
    scene.write(OPTIONS_FILE, b"lang:zh_tw\r\nfov:0.5\r\n");

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_TW\r\nfov:0.5\r\nonboardAccessibility:false\r\n"
    );
    assert_eq!(notes, [RESPELLED, SKIPPED]);
}

/// 开关关掉也要改写法：它管的是引导，这里也不额外声明数据版本。
#[tokio::test]
async fn switch_off_still_respells_the_existing_language() {
    let scene = scene(V1_8_9);
    scene.write(OPTIONS_FILE, b"lang:zh_cn\n");

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), false)
        .await;

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.notes, [RESPELLED]);
    assert_eq!(scene.options().unwrap(), b"lang:zh_CN\n");
}

/// 写法只看文件和索引，读不出系统语言也一样改。
#[tokio::test]
async fn respelling_does_not_need_the_system_language() {
    let scene = scene(V1_8_9);
    scene.write(OPTIONS_FILE, b"lang:zh_cn\nonboardAccessibility:false\n");

    let notes = scene.fill(None).await;

    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_CN\nonboardAccessibility:false\n"
    );
    assert_eq!(notes, [RESPELLED]);
}

/// 写法对的文件一个字节都不写，换着玩的老玩家不会每局都重写一次。
#[tokio::test]
async fn language_already_spelled_for_this_version_leaves_the_file_alone() {
    let scene = scene(V1_8_9);
    let original = b"lang:zh_CN\r\nonboardAccessibility:false\r\nfov:0.5";
    scene.write(OPTIONS_FILE, original);

    let notes = scene.fill(Some("zh-CN")).await;

    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(scene.options().unwrap(), original);
}

/// 补全之前推出的语言与补全之后文件里写着的是同一门：已写的照旧，没写的按系统语言，都没有的是默认语言。
#[tokio::test]
async fn the_language_is_known_before_the_options_file_is_filled() {
    let upcoming = async |files: &[(&str, &str)], system: Option<&str>| {
        let scene = scene(&["minecraft/lang/zh_cn.json", "minecraft/lang/ja_jp.json"]);
        for (relative, content) in files {
            let path = scene.working_dir.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let index = read_asset_index(&scene.layout, "lang-test").await.unwrap();
        upcoming_language(system, &index, &scene.working_dir)
            .await
            .unwrap()
    };
    let zh = Some("zh-CN");
    let pack = "config/defaultoptions/options.txt";

    assert_eq!(upcoming(&[], zh).await.as_deref(), Some("zh_cn"));
    assert_eq!(upcoming(&[], Some("en-US")).await, None);
    assert_eq!(upcoming(&[], Some("ko-KR")).await, None, "索引里没有");
    assert_eq!(upcoming(&[], None).await, None);
    let chosen = [("options.txt", "fov:0.0\r\nlang:zh_CN\r\n")];
    assert_eq!(upcoming(&chosen, None).await.as_deref(), Some("zh_cn"));
    assert_eq!(upcoming(&[("options.txt", "lang:en_us\n")], zh).await, None);
    let silent = [("options.txt", "fov:0.0\n"), (pack, "lang:ja_jp\n")];
    assert_eq!(
        upcoming(&silent, zh).await.as_deref(),
        Some("zh_cn"),
        "options.txt 在，模组的默认设置不会再铺过去"
    );
    assert_eq!(
        upcoming(&[(pack, "lang:ja_jp\n")], zh).await.as_deref(),
        Some("ja_jp")
    );
}

/// 版本没有资源索引时无从判断写法，语言行原样留着，也不算失败。
#[tokio::test]
async fn existing_language_stays_without_an_asset_index() {
    let scene = scene(V1_8_9);
    let original = b"lang:zh_cn\nonboardAccessibility:false\n";
    scene.write(OPTIONS_FILE, original);

    let report = scene.fill_with(Some("zh-CN"), None, true).await;

    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(scene.options().unwrap(), original);
}

/// 索引读不出来只算写法这一项没做成：报给调用方，语言行原样，引导那一行不受牵连。
#[tokio::test]
async fn damaged_asset_index_keeps_the_existing_language_and_still_adds_onboarding() {
    let scene = scene(V1_8_9);
    let path = scene.layout.asset_index_json("lang-test").unwrap();
    std::fs::write(path, b"{not json").unwrap();
    scene.write(OPTIONS_FILE, b"lang:zh_cn\n");

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), true)
        .await;

    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(report.notes, [SKIPPED]);
    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_cn\nonboardAccessibility:false\n"
    );
}

/// 默认语言不用查写法，英文玩家每局启动都走这里，不该为它读索引。
#[tokio::test]
async fn default_language_is_left_alone_without_reading_the_index() {
    let scene = scene(V1_21_1);
    let original = b"lang:en_us\nonboardAccessibility:true\nfov:0.5\n";
    scene.write(OPTIONS_FILE, original);

    for skip_onboarding in [true, false] {
        let report = scene
            .fill_with(
                Some("zh-CN"),
                Some("index-that-does-not-exist"),
                skip_onboarding,
            )
            .await;

        assert!(report.notes.is_empty(), "{:?}", report.notes);
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(scene.options().unwrap(), original);
    }
}

#[tokio::test]
async fn game_default_language_only_gets_the_onboarding_line() {
    let scene = scene(V1_21_1);
    assert_eq!(scene.fill(Some("en-US")).await, [SKIPPED]);
    assert_eq!(scene.options().unwrap(), b"onboardAccessibility:false\n");
}

/// 开关关掉、又不用写语言时不创建文件：引导留给游戏，游戏第一次启动照常弹。
#[tokio::test]
async fn switch_off_and_game_default_language_write_nothing() {
    let scene = scene(V1_21_1);
    let report = scene
        .fill_with(Some("en-US"), Some("lang-test"), false)
        .await;
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(scene.options(), None);
}

/// 开关关掉时语言照写，文件里不出现引导那一行，靠数据版本让游戏别把引导标成走过。
#[tokio::test]
async fn switch_off_still_follows_the_system_language() {
    let scene = scene(V1_21_1);
    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), false)
        .await;
    assert_eq!(report.notes, ["游戏语言设为 zh_cn，跟随系统语言 zh-CN"]);
    assert_eq!(scene.options().unwrap(), b"version:3319\nlang:zh_cn\n");
}

/// 开关关掉时，空的已有文件与新文件一样带上数据版本：空的 options.txt，和与有内容的那份并存、因而也要
/// 补的空的模组默认设置。有内容的那份照旧不加，它的迁移由它自己的版本决定。
#[tokio::test]
async fn switch_off_declares_the_data_version_in_blank_files_only() {
    let blank_options = scene(V1_21_1);
    blank_options.write(OPTIONS_FILE, b"");
    let report = blank_options
        .fill_with(Some("zh-CN"), Some("lang-test"), false)
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        blank_options.options().unwrap(),
        b"version:3319\nlang:zh_cn\n"
    );

    let mixed = scene(V1_21_1);
    mixed.write("config/yosbr/options.txt", b"");
    mixed.write("config/defaultoptions/options.txt", b"fov:0.6\n");
    let report = mixed
        .fill_with(Some("zh-CN"), Some("lang-test"), false)
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        mixed.read("config/yosbr/options.txt").unwrap(),
        b"version:3319\nlang:zh_cn\n"
    );
    assert_eq!(
        mixed.read("config/defaultoptions/options.txt").unwrap(),
        b"fov:0.6\nlang:zh_cn\n"
    );
    assert_eq!(mixed.options(), None);
}

#[tokio::test]
async fn language_missing_from_the_index_only_says_why() {
    let scene = scene(V1_5_2);
    let notes = scene.fill(Some("zh-CN")).await;
    assert_eq!(scene.options().unwrap(), b"onboardAccessibility:false\n");
    assert_eq!(
        notes,
        [
            "此游戏版本的资源索引中没有系统语言 zh-CN，游戏语言保持默认",
            SKIPPED
        ]
    );
}

#[tokio::test]
async fn unreadable_system_language_only_says_why() {
    let scene = scene(V1_21_1);
    let notes = scene.fill(None).await;
    assert_eq!(scene.options().unwrap(), b"onboardAccessibility:false\n");
    assert_eq!(notes, ["无法读取系统语言，游戏语言保持默认", SKIPPED]);
}

#[tokio::test]
async fn version_without_an_asset_index_only_says_why() {
    let scene = scene(V1_21_1);
    let report = scene.fill_with(Some("zh-CN"), None, true).await;
    assert_eq!(scene.options().unwrap(), b"onboardAccessibility:false\n");
    assert_eq!(
        report.notes,
        ["此游戏版本没有资源索引，游戏语言保持默认", SKIPPED]
    );
    assert!(report.failures.is_empty(), "{:?}", report.failures);
}

/// 套默认设置按目录判断整合包有没有带同名文件，这里按完整路径补 options.txt：两张表说的是同一批模组。
#[test]
fn mod_defaults_dirs_are_where_the_mod_default_options_live() {
    assert_eq!(
        MOD_DEFAULT_OPTIONS.map(str::to_owned),
        MOD_DEFAULTS_DIRS.map(|dir| format!("{dir}/{OPTIONS_FILE}"))
    );
}

fn pending_note(pending: &str) -> String {
    format!("options.txt 尚不存在，{pending} 将在首次启动时生效，缺少的行补入此文件")
}

const FOLLOWING_OFF: &str = "「游戏语言跟随系统语言」已在设置里关闭，游戏语言保持默认";

/// 这两个模组只在 options.txt 不存在时铺整合包作者调好的默认设置，抢先写一份就把它们顶掉了。所以缺的行
/// 补进模组那份文件，options.txt 留给模组去铺。
#[tokio::test]
async fn mod_defaults_waiting_to_be_copied_get_the_missing_lines() {
    for pending in MOD_DEFAULT_OPTIONS {
        let scene = scene(V1_21_1);
        scene.write(pending, b"version:3955\r\nfov:0.8\r\n\xff\xfe:1\r\n");

        let notes = scene.fill(Some("zh-CN")).await;

        assert_eq!(scene.options(), None, "{pending}");
        assert_eq!(
            scene.read(pending).unwrap(),
            b"version:3955\r\nfov:0.8\r\n\xff\xfe:1\r\nlang:zh_cn\r\nonboardAccessibility:false\r\n",
            "{pending}"
        );
        assert_eq!(
            notes,
            [
                pending_note(pending).as_str(),
                "游戏语言设为 zh_cn，跟随系统语言 zh-CN",
                SKIPPED
            ]
        );
    }
}

/// 模组那份文件里已有的语言与引导设置是作者定的，一个字节都不动；写着游戏默认语言的也一样，启动前不改
/// 已有的行，那一行只在导入时去掉。
#[tokio::test]
async fn mod_defaults_that_already_say_everything_stay_untouched() {
    for original in [
        &b"version:3955\nlang:ja_jp\nonboardAccessibility:true\nfov:0.8\n"[..],
        &b"version:3955\nlang:en_us\nonboardAccessibility:false\n"[..],
    ] {
        let scene = scene(V1_21_1);
        let pending = "config/defaultoptions/options.txt";
        scene.write(pending, original);

        let notes = scene.fill(Some("zh-CN")).await;

        assert_eq!(scene.read(pending).unwrap(), original);
        assert_eq!(scene.options(), None);
        assert_eq!(notes, [pending_note(pending)]);
    }
}

/// 模组那份文件里的语言同样跟着这一局的版本改大小写，铺过去之后游戏才认。
#[tokio::test]
async fn language_in_mod_defaults_is_respelled_for_the_version_being_launched() {
    let scene = scene(V1_21_1);
    let pending = "config/yosbr/options.txt";
    scene.write(pending, b"lang:zh_CN\nonboardAccessibility:false\n");

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.read(pending).unwrap(),
        b"lang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(scene.options(), None);
    assert_eq!(notes, [pending_note(pending).as_str(), RESPELLED]);
}

/// 两个模组的默认设置都在时各补各的。
#[tokio::test]
async fn every_pending_mod_defaults_file_is_filled() {
    let scene = scene(V1_21_1);
    scene.write("config/yosbr/options.txt", b"fov:0.8\n");
    scene.write(
        "config/defaultoptions/options.txt",
        b"lang:zh_tw\nfov:0.6\n",
    );

    scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.read("config/yosbr/options.txt").unwrap(),
        b"fov:0.8\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(
        scene.read("config/defaultoptions/options.txt").unwrap(),
        b"lang:zh_tw\nfov:0.6\nonboardAccessibility:false\n"
    );
    assert_eq!(scene.options(), None);
}

/// Default Options 的 `extra/` 里只有 options.txt 时也算模组的默认设置：模组会把它整份铺成 options.txt，
/// 抢先新建一份就把它顶掉了。
#[tokio::test]
async fn options_in_the_default_options_extra_folder_are_filled_in_place() {
    let scene = scene(V1_21_1);
    let pending = "config/defaultoptions/extra/options.txt";
    scene.write(
        pending,
        b"version:3955\nfov:0.8\nkey_key.jump:key.keyboard.space\n",
    );

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(scene.options(), None);
    assert_eq!(
        scene.read(pending).unwrap(),
        b"version:3955\nfov:0.8\nkey_key.jump:key.keyboard.space\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(
        notes,
        [
            pending_note(pending).as_str(),
            "游戏语言设为 zh_cn，跟随系统语言 zh-CN",
            SKIPPED
        ]
    );
}

/// Default Options 自己的 options.txt 与 `extra/` 里的那份谁先铺随模组版本而变，两份都补才不会漏。
#[tokio::test]
async fn both_default_options_files_are_filled_when_the_pack_ships_both() {
    let scene = scene(V1_21_1);
    scene.write("config/defaultoptions/options.txt", b"fov:0.6\n");
    scene.write("config/defaultoptions/extra/options.txt", b"fov:0.8\n");

    scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.read("config/defaultoptions/options.txt").unwrap(),
        b"fov:0.6\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(
        scene
            .read("config/defaultoptions/extra/options.txt")
            .unwrap(),
        b"fov:0.8\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(scene.options(), None);
}

/// YOSBR 每次启动都会建一份空的默认设置，整合包常把它原样带进来。里面没有作者的设置，不为它让路：照常
/// 新建 options.txt（模组见它已经在就不铺），那份空文件一个字节都不动。只有空白的、只有 BOM 或 BOM 加
/// 空白的同样算空。
#[tokio::test]
async fn blank_mod_defaults_are_ignored_and_the_options_file_is_created() {
    let pending = "config/yosbr/options.txt";
    for blank in [
        &b""[..],
        &b"\r\n \t\n"[..],
        &b"\xef\xbb\xbf"[..],
        &b"\xef\xbb\xbf\r\n"[..],
    ] {
        let skipping = scene(V1_21_1);
        skipping.write(pending, blank);
        let notes = skipping.fill(Some("zh-CN")).await;
        assert_eq!(
            skipping.options().unwrap(),
            b"lang:zh_cn\nonboardAccessibility:false\n"
        );
        assert_eq!(skipping.read(pending).unwrap(), blank);
        assert_eq!(notes, ["游戏语言设为 zh_cn，跟随系统语言 zh-CN", SKIPPED]);

        let showing = scene(V1_21_1);
        showing.write(pending, blank);
        let report = showing
            .fill_with(Some("zh-CN"), Some("lang-test"), false)
            .await;
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(showing.options().unwrap(), b"version:3319\nlang:zh_cn\n");
        assert_eq!(showing.read(pending).unwrap(), blank);
    }
}

/// 空的那份与有内容的那份同在时两份都补：先被模组铺成 options.txt 的可能恰是空的那份（YOSBR 早于
/// Default Options；Default Options 自己的那份与 `extra/` 里的谁先铺随模组版本而变），漏了它语言就
/// 落空。只有空白的、只有 BOM 的那份原内容照样逐字节保留在开头，换行跟着它走。
#[tokio::test]
async fn a_blank_mod_defaults_file_next_to_a_real_one_is_filled_too() {
    const YOSBR: &str = "config/yosbr/options.txt";
    const OWN: &str = "config/defaultoptions/options.txt";
    const EXTRA: &str = "config/defaultoptions/extra/options.txt";
    const FILLED: &[u8] = b"lang:zh_cn\nonboardAccessibility:false\n";
    const FILLED_CRLF: &[u8] = b"\r\n \t\r\nlang:zh_cn\r\nonboardAccessibility:false\r\n";
    const FILLED_BOM: &[u8] = b"\xef\xbb\xbf\nlang:zh_cn\nonboardAccessibility:false\n";
    let cases: [(&str, &[u8], &[u8], &str); 5] = [
        (YOSBR, b"", FILLED, OWN),
        (OWN, b"", FILLED, EXTRA),
        (EXTRA, b"", FILLED, YOSBR),
        (YOSBR, b"\r\n \t\r\n", FILLED_CRLF, EXTRA),
        (OWN, b"\xef\xbb\xbf", FILLED_BOM, YOSBR),
    ];
    for (blank, blank_bytes, filled, real) in cases {
        let scene = scene(V1_21_1);
        scene.write(blank, blank_bytes);
        scene.write(real, b"fov:0.6\n");

        let notes = scene.fill(Some("zh-CN")).await;

        assert_eq!(scene.read(blank).unwrap(), filled, "{blank}");
        assert_eq!(
            scene.read(real).unwrap(),
            b"fov:0.6\nlang:zh_cn\nonboardAccessibility:false\n",
            "{real}"
        );
        assert_eq!(scene.options(), None, "{blank}");
        let expected: Vec<String> = MOD_DEFAULT_OPTIONS
            .into_iter()
            .filter(|pending| [blank, real].contains(pending))
            .flat_map(|pending| {
                [
                    pending_note(pending),
                    "游戏语言设为 zh_cn，跟随系统语言 zh-CN".to_owned(),
                    SKIPPED.to_owned(),
                ]
            })
            .collect();
        assert_eq!(notes, expected, "{blank}");
    }
}

/// 在场的几份全是空的才算没有：照常新建 options.txt，几份空文件都不动。
#[tokio::test]
async fn several_blank_mod_defaults_files_still_count_as_none() {
    let scene = scene(V1_21_1);
    for pending in MOD_DEFAULT_OPTIONS {
        scene.write(pending, b"\n");
    }

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_cn\nonboardAccessibility:false\n"
    );
    for pending in MOD_DEFAULT_OPTIONS {
        assert_eq!(scene.read(pending).unwrap(), b"\n", "{pending}");
    }
    assert_eq!(notes, ["游戏语言设为 zh_cn，跟随系统语言 zh-CN", SKIPPED]);
}

/// 整合包的模组默认设置里只有一行默认语言：导入时去掉后成了空文件，启动前就按没有它来，新建 options.txt。
#[tokio::test]
async fn mod_defaults_holding_only_the_default_language_end_up_ignored() {
    let scene = scene(V1_21_1);
    let pending = "config/yosbr/options.txt";
    scene.write(pending, b"lang:en_us\n");

    drop_pack_default_language(&scene.working_dir)
        .await
        .unwrap();
    scene.fill(Some("zh-CN")).await;

    assert_eq!(scene.read(pending).unwrap(), b"");
    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_cn\nonboardAccessibility:false\n"
    );
}

#[test]
fn only_non_whitespace_bytes_count_as_content() {
    let cases: [(&[u8], bool); 13] = [
        (b"", false),
        (b"\n", false),
        (b" \t\r\n\x0c", false),
        (b"fov:0.8", true),
        (b"\n\nlang:zh_cn\n", true),
        // 服务器列表是二进制的，带零字节的最小内容也算有。
        (b"\x0a\x00\x00\x00", true),
        (b"\xff", true),
        // 开头的一个 BOM 不算内容；不在开头的、第二个、不完整的都算。
        (b"\xef\xbb\xbf", false),
        (b"\xef\xbb\xbf\r\n \t\n", false),
        (b"\xef\xbb\xbffov:0.8", true),
        (b"\n\xef\xbb\xbf", true),
        (b"\xef\xbb\xbf\xef\xbb\xbf", true),
        (b"\xef\xbb", true),
    ];
    for (bytes, expected) in cases {
        assert_eq!(has_content(bytes), expected, "{bytes:?}");
    }
}

/// 关掉「游戏语言跟随系统语言」：不补语言，引导那一行照补，原因记进启动日志。
#[tokio::test]
async fn language_switch_off_only_adds_the_onboarding_line() {
    let fresh = scene(V1_21_1);
    let report = fresh.fill_without_following(true).await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(fresh.options().unwrap(), b"onboardAccessibility:false\n");
    assert_eq!(report.notes, [FOLLOWING_OFF, SKIPPED]);

    let existing = scene(V1_21_1);
    existing.write(OPTIONS_FILE, b"fov:0.5\n");
    existing.fill_without_following(true).await;
    assert_eq!(
        existing.options().unwrap(),
        b"fov:0.5\nonboardAccessibility:false\n"
    );

    let pending = scene(V1_21_1);
    pending.write("config/defaultoptions/options.txt", b"fov:0.8\n");
    pending.fill_without_following(true).await;
    assert_eq!(
        pending.read("config/defaultoptions/options.txt").unwrap(),
        b"fov:0.8\nonboardAccessibility:false\n"
    );
    assert_eq!(pending.options(), None);
}

/// 两个开关都关掉时什么都不写，文件也不创建。
#[tokio::test]
async fn both_switches_off_write_nothing() {
    let scene = scene(V1_21_1);
    let report = scene.fill_without_following(false).await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.notes, [FOLLOWING_OFF]);
    assert_eq!(scene.options(), None);
}

/// 关掉「游戏语言跟随系统语言」也照样改大小写：那是让文件里已有的语言在这个版本继续生效。
#[tokio::test]
async fn language_switch_off_still_respells_the_existing_language() {
    let scene = scene(V1_8_9);
    scene.write(OPTIONS_FILE, b"lang:zh_cn\nonboardAccessibility:false\n");

    let report = scene.fill_without_following(true).await;

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.notes, [RESPELLED]);
    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_CN\nonboardAccessibility:false\n"
    );
}

#[test]
fn default_language_lines_are_dropped_and_every_other_byte_stays() {
    let cases: [(&[u8], &[u8]); 6] = [
        (
            b"version:3955\nlang:en_us\nfov:0.5\n",
            b"version:3955\nfov:0.5\n",
        ),
        (
            b"version:3955\r\nlang:en_us\r\n\xff\xfe:1\r\nfov:0.5",
            b"version:3955\r\n\xff\xfe:1\r\nfov:0.5",
        ),
        // 1.11 之前的写法
        (b"lang:en_US\nfov:0.5\n", b"fov:0.5\n"),
        // 末行没有换行
        (b"fov:0.5\nlang:en_us", b"fov:0.5\n"),
        // 只有这一行
        (b"lang:en_us\n", b""),
        // 重复的行一起去掉，单独的 \r 也是行尾
        (b"lang:en_us\rfov:0.5\rlang:EN_US\r", b"fov:0.5\r"),
    ];
    for (options, expected) in cases {
        assert_eq!(
            without_default_language(options).as_deref(),
            Some(expected),
            "{:?}",
            String::from_utf8_lossy(options)
        );
    }
}

/// 没有语言行、写着别的语言、默认语言与别的语言并存（游戏取后一行，去掉哪行都可能改变结果）、键名只是
/// 以 lang 开头，都不动。
#[test]
fn files_without_a_plain_default_language_are_left_alone() {
    let cases: [&[u8]; 6] = [
        b"",
        b"version:3955\nfov:0.5\n",
        b"lang:zh_cn\nfov:0.5\n",
        b"lang:ja_jp",
        b"lang:en_us\nlang:zh_cn\n",
        b"language:en_us\n# lang:en_us\n",
    ];
    for options in cases {
        assert_eq!(
            without_default_language(options),
            None,
            "{:?}",
            String::from_utf8_lossy(options)
        );
    }
}

/// 导入时四处一起看：写着默认语言的去掉那一行，写着别的语言的、没有的都不动，返回的是改过的文件。
#[tokio::test]
async fn pack_default_language_is_dropped_from_every_options_file() {
    let scene = scene(V1_21_1);
    scene.write(OPTIONS_FILE, b"version:3955\nlang:en_us\nfov:0.5\n");
    scene.write("config/yosbr/options.txt", b"lang:ja_jp\nfov:0.8\n");
    scene.write(
        "config/defaultoptions/options.txt",
        b"version:3955\r\nfov:0.6\r\nlang:en_us\r\nonboardAccessibility:false\r\n",
    );
    scene.write(
        "config/defaultoptions/extra/options.txt",
        b"lang:en_us\nfov:0.7\n",
    );
    scene.write("config/fancymenu/options.txt", b"lang:en_us\n");

    let changed = drop_pack_default_language(&scene.working_dir)
        .await
        .unwrap();

    assert_eq!(
        changed,
        [
            OPTIONS_FILE,
            "config/defaultoptions/options.txt",
            "config/defaultoptions/extra/options.txt",
        ]
    );
    assert_eq!(scene.options().unwrap(), b"version:3955\nfov:0.5\n");
    assert_eq!(
        scene
            .read("config/defaultoptions/extra/options.txt")
            .unwrap(),
        b"fov:0.7\n"
    );
    assert_eq!(
        scene.read("config/yosbr/options.txt").unwrap(),
        b"lang:ja_jp\nfov:0.8\n"
    );
    assert_eq!(
        scene.read("config/defaultoptions/options.txt").unwrap(),
        b"version:3955\r\nfov:0.6\r\nonboardAccessibility:false\r\n"
    );
    assert_eq!(
        scene.read("config/fancymenu/options.txt").unwrap(),
        b"lang:en_us\n",
        "别的模组自己的 options.txt 不是游戏设置"
    );

    // 再来一次没有可去掉的
    assert!(
        drop_pack_default_language(&scene.working_dir)
            .await
            .unwrap()
            .is_empty()
    );
}

/// options.txt 里只有默认语言那一行时，去掉后成了空文件，接着整份删掉：空文件会让游戏把引导标成走过，
/// 还挡住模组的默认设置与套默认设置。模组那几份照旧留成空文件。
#[tokio::test]
async fn an_options_file_emptied_of_the_default_language_is_removed() {
    for (original, emptied) in [
        (&b"lang:en_us\n"[..], &b""[..]),
        (&b"\r\nlang:en_US\r\n \r\n"[..], &b"\r\n \r\n"[..]),
    ] {
        let scene = scene(V1_21_1);
        scene.write(OPTIONS_FILE, original);
        scene.write("config/yosbr/options.txt", b"lang:en_us\n");

        let changed = drop_pack_default_language(&scene.working_dir)
            .await
            .unwrap();
        assert_eq!(changed, [OPTIONS_FILE, "config/yosbr/options.txt"]);
        assert_eq!(scene.options().unwrap(), emptied);

        assert!(remove_blank_options_file(&scene.working_dir).await.unwrap());
        assert_eq!(scene.options(), None);
        assert_eq!(scene.read("config/yosbr/options.txt").unwrap(), b"");
    }
}

/// 只删空的 options.txt：有内容的、不存在的、位置上是目录的都不动，模组那几份空的默认设置也不删。
#[tokio::test]
async fn only_a_blank_options_file_is_removed() {
    let blank = scene(V1_21_1);
    blank.write(OPTIONS_FILE, b" \r\n\t\n");
    for pending in MOD_DEFAULT_OPTIONS {
        blank.write(pending, b"");
    }
    assert!(remove_blank_options_file(&blank.working_dir).await.unwrap());
    assert_eq!(blank.options(), None);
    for pending in MOD_DEFAULT_OPTIONS {
        assert_eq!(blank.read(pending).unwrap(), b"", "{pending}");
    }

    // 编辑器存成 UTF-8 时带上的 BOM 不算内容。
    for bom_only in [&b"\xef\xbb\xbf"[..], &b"\xef\xbb\xbf \r\n"[..]] {
        let bom = scene(V1_21_1);
        bom.write(OPTIONS_FILE, bom_only);
        assert!(remove_blank_options_file(&bom.working_dir).await.unwrap());
        assert_eq!(bom.options(), None, "{bom_only:?}");
    }

    for original in [&b"lang:en_us\n"[..], &b"\xef\xbb\xbffov:0.5\n"[..]] {
        let kept = scene(V1_21_1);
        kept.write(OPTIONS_FILE, original);
        assert!(!remove_blank_options_file(&kept.working_dir).await.unwrap());
        assert_eq!(kept.options().unwrap(), original);
    }

    let absent = scene(V1_21_1);
    assert!(
        !remove_blank_options_file(&absent.working_dir)
            .await
            .unwrap()
    );

    let directory = scene(V1_21_1);
    std::fs::create_dir_all(directory.working_dir.join(OPTIONS_FILE)).unwrap();
    assert!(
        !remove_blank_options_file(&directory.working_dir)
            .await
            .unwrap()
    );
    assert!(directory.working_dir.join(OPTIONS_FILE).is_dir());
}

/// 关着「跳过引导」又没有语言可写时，凡是会让游戏读到一份空设置文件的情形都写上数据版本：空的
/// options.txt；在场的模组默认设置全是空的（不建 options.txt 的话模组会把空文件铺过去）；与有内容的那份
/// 并存的空的模组默认设置。没有设置文件、也没有东西会被铺过来时不建文件。启动日志按写进的是已有的空文件
/// 还是新建的 options.txt 各说各的原因。
#[tokio::test]
async fn switch_off_declares_the_data_version_wherever_a_blank_file_would_be_read() {
    const VERSION_ONLY: &str = "设置文件为空，已写入数据版本，以免游戏将首次无障碍引导标记为已完成";
    const VERSION_ONLY_BEFORE_BLANK_DEFAULTS: &str = "模组的默认设置为空，如不新建 options.txt，模组将应用空文件。已新建只含数据版本的 options.txt，以免游戏将首次无障碍引导标记为已完成";

    let blank_options = scene(V1_21_1);
    blank_options.write(OPTIONS_FILE, b"");
    let report = blank_options
        .fill_with(Some("en-US"), Some("lang-test"), false)
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(blank_options.options().unwrap(), b"version:3319\n");
    assert_eq!(report.notes, [VERSION_ONLY]);

    let blank_defaults = scene(V1_21_1);
    blank_defaults.write("config/yosbr/options.txt", b"");
    let report = blank_defaults
        .fill_with(Some("en-US"), Some("lang-test"), false)
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(blank_defaults.options().unwrap(), b"version:3319\n");
    assert_eq!(
        blank_defaults.read("config/yosbr/options.txt").unwrap(),
        b""
    );
    assert_eq!(report.notes, [VERSION_ONLY_BEFORE_BLANK_DEFAULTS]);

    let mixed = scene(V1_21_1);
    mixed.write("config/yosbr/options.txt", b"");
    mixed.write("config/defaultoptions/options.txt", b"fov:0.6\n");
    let report = mixed
        .fill_with(Some("en-US"), Some("lang-test"), false)
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        mixed.read("config/yosbr/options.txt").unwrap(),
        b"version:3319\n"
    );
    assert_eq!(
        mixed.read("config/defaultoptions/options.txt").unwrap(),
        b"fov:0.6\n"
    );
    assert_eq!(mixed.options(), None);
    // 这里写进的是一份已有的空文件。
    assert_eq!(
        report.notes,
        [
            pending_note("config/yosbr/options.txt").as_str(),
            VERSION_ONLY,
            pending_note("config/defaultoptions/options.txt").as_str(),
        ]
    );

    // 开关开着时照旧写引导那一行，不声明版本。
    let skipping = scene(V1_21_1);
    skipping.write("config/yosbr/options.txt", b"");
    skipping.fill(Some("en-US")).await;
    assert_eq!(skipping.options().unwrap(), b"onboardAccessibility:false\n");
}

#[test]
fn data_version_is_declared_only_when_the_game_would_read_a_blank_file() {
    // (现有内容, 要写语言, 开关, 空的模组默认设置在等, 期望)
    type Case<'a> = (Option<&'a [u8]>, bool, bool, bool, bool);
    let cases: [Case; 13] = [
        (None, true, false, false, true),
        (None, false, false, false, false),
        (None, false, false, true, true),
        (None, true, true, true, false),
        (Some(b""), false, false, false, true),
        (Some(b" \r\n"), true, false, false, true),
        (Some(b""), false, true, false, false),
        (Some(b"fov:0.5\n"), true, false, false, false),
        (Some(b"fov:0.5\n"), false, false, true, false),
        // 只有 BOM（或 BOM 加空白）的已有文件也是空的。
        (Some(b"\xef\xbb\xbf"), true, false, false, true),
        (Some(b"\xef\xbb\xbf\r\n"), false, false, false, true),
        (Some(b"\xef\xbb\xbf"), false, true, false, false),
        (Some(b"\xef\xbb\xbffov:0.5\n"), true, false, false, false),
    ];
    for (existing, writes_language, skip_onboarding, pending, expected) in cases {
        assert_eq!(
            declares_data_version(existing, writes_language, skip_onboarding, pending),
            expected,
            "{existing:?} {writes_language} {skip_onboarding} {pending}"
        );
    }
}

/// 整合包在模组默认设置的位置上放了个目录时没有行可去：其余几份照常处理，不为它让导入失败。
#[tokio::test]
async fn a_directory_where_an_options_file_belongs_is_skipped_when_dropping() {
    let scene = scene(V1_21_1);
    let directory = scene.working_dir.join("config/yosbr/options.txt");
    std::fs::create_dir_all(&directory).unwrap();
    scene.write(
        "config/defaultoptions/options.txt",
        b"lang:en_us\nfov:0.6\n",
    );

    let changed = drop_pack_default_language(&scene.working_dir)
        .await
        .unwrap();

    assert_eq!(changed, ["config/defaultoptions/options.txt"]);
    assert_eq!(
        scene.read("config/defaultoptions/options.txt").unwrap(),
        b"fov:0.6\n"
    );
    assert!(directory.is_dir());
}

/// 一份模组默认设置写不进去（被别的进程占着）时只记这一份的失败，别的照补；写不进去的那份不记说明。
#[cfg(windows)]
#[tokio::test]
async fn a_mod_defaults_file_that_cannot_be_written_does_not_hold_the_others_back() {
    use std::os::windows::fs::OpenOptionsExt;
    let scene = scene(V1_21_1);
    let locked = "config/yosbr/options.txt";
    let free = "config/defaultoptions/options.txt";
    scene.write(locked, b"fov:0.8\n");
    scene.write(free, b"fov:0.6\n");
    // 只放行读（FILE_SHARE_READ）：读得到，换不掉。
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(scene.working_dir.join(locked))
        .unwrap();

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), true)
        .await;
    drop(held);

    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(scene.read(locked).unwrap(), b"fov:0.8\n");
    assert_eq!(
        scene.read(free).unwrap(),
        b"fov:0.6\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(scene.options(), None);
    assert_eq!(
        report.notes,
        [
            pending_note(free).as_str(),
            "游戏语言设为 zh_cn，跟随系统语言 zh-CN",
            SKIPPED
        ]
    );
}

/// 导入时去掉默认语言行之后，启动前的补全把语言补进同一份文件：两步合起来就是整合包的英文换成系统语言，
/// 作者的其他设置原样铺过去。
#[tokio::test]
async fn dropped_pack_language_is_filled_from_the_system_at_launch() {
    let scene = scene(V1_21_1);
    let pending = "config/defaultoptions/options.txt";
    scene.write(
        pending,
        b"version:3955\nfov:0.8\nlang:en_us\nonboardAccessibility:false\n",
    );

    drop_pack_default_language(&scene.working_dir)
        .await
        .unwrap();
    scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.read(pending).unwrap(),
        b"version:3955\nfov:0.8\nonboardAccessibility:false\nlang:zh_cn\n"
    );
    assert_eq!(scene.options(), None);
}

/// 模组的默认设置读不了（这里是个目录）时照实报错，不当成没有而抢先建 options.txt。
#[tokio::test]
async fn unreadable_mod_defaults_are_reported_and_no_options_file_is_created() {
    let scene = scene(V1_21_1);
    std::fs::create_dir_all(scene.working_dir.join("config/defaultoptions/options.txt")).unwrap();

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), true)
        .await;

    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(
        matches!(&report.failures[0], CoreError::Base(petalfall_base::Error::Io { path, .. }) if path.ends_with("config/defaultoptions/options.txt")),
        "{:?}",
        report.failures
    );
    assert_eq!(scene.options(), None);
}

/// 一份读不了不耽误读得了的：说不清它有没有内容，按有算，不新建 options.txt，读得了的每一份（空的也
/// 在内，排在它前面后面都一样）照补。
#[tokio::test]
async fn readable_mod_defaults_are_still_filled_when_another_one_is_unreadable() {
    const UNREADABLE: &str = "config/defaultoptions/options.txt";
    let cases: [(&str, &[u8], &[u8]); 3] = [
        (
            "config/yosbr/options.txt",
            b"fov:0.8\n",
            b"fov:0.8\nlang:zh_cn\nonboardAccessibility:false\n",
        ),
        (
            "config/yosbr/options.txt",
            b"",
            b"lang:zh_cn\nonboardAccessibility:false\n",
        ),
        (
            "config/defaultoptions/extra/options.txt",
            b"fov:0.8\n",
            b"fov:0.8\nlang:zh_cn\nonboardAccessibility:false\n",
        ),
    ];
    for (readable, original, filled) in cases {
        let scene = scene(V1_21_1);
        scene.write(readable, original);
        std::fs::create_dir_all(scene.working_dir.join(UNREADABLE)).unwrap();

        let report = scene
            .fill_with(Some("zh-CN"), Some("lang-test"), true)
            .await;

        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert!(
            matches!(&report.failures[0], CoreError::Base(petalfall_base::Error::Io { path, .. }) if path.ends_with(UNREADABLE)),
            "{:?}",
            report.failures
        );
        assert_eq!(scene.read(readable).unwrap(), filled, "{readable}");
        assert_eq!(scene.options(), None, "{readable}");
        assert_eq!(
            report.notes,
            [
                pending_note(readable).as_str(),
                "游戏语言设为 zh_cn，跟随系统语言 zh-CN",
                SKIPPED
            ],
            "{readable}"
        );
    }
}

/// options.txt 已经在了，模组不会再铺默认设置，缺的行照常补进 options.txt，模组那份一个字节都不动。
#[tokio::test]
async fn mod_defaults_do_not_matter_once_the_options_file_exists() {
    let scene = scene(V1_21_1);
    for pending in MOD_DEFAULT_OPTIONS {
        scene.write(pending, b"fov:0.8\n");
    }
    scene.write(OPTIONS_FILE, b"fov:0.5\n");

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.options().unwrap(),
        b"fov:0.5\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    for pending in MOD_DEFAULT_OPTIONS {
        assert_eq!(scene.read(pending).unwrap(), b"fov:0.8\n", "{pending}");
    }
    assert_eq!(notes, ["游戏语言设为 zh_cn，跟随系统语言 zh-CN", SKIPPED]);
}

// ---- 链接 ----

#[cfg(windows)]
const LINKED_OPTIONS: &str =
    "options.txt 是符号链接或目录联接，启动器不修改链接目标，未补全缺少的行";

#[cfg(windows)]
fn linked_note(pending: &str, level: &str) -> String {
    format!(
        "{pending} 路径上的 {level} 是符号链接或目录联接，启动器不修改链接目标，也不新建 options.txt，由模组照常应用默认设置"
    )
}

/// 正斜杠相对路径换成本机分隔符：mklink 会把参数里的正斜杠当成开关。
#[cfg(windows)]
fn native(relative: &str) -> PathBuf {
    relative.split('/').collect()
}

/// 目录联接不要管理员权限，玩家让几个实例共用配置时常这样建。
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// 玩家把 options.txt 做成指向共享文件的符号链接，让几个实例共用设置：链接后面的文件不改，链接也不被换成
/// 一份普通文件。
#[cfg(windows)]
#[tokio::test]
async fn an_options_file_that_is_a_symlink_is_left_alone() {
    let scene = scene(V1_21_1);
    let shared = scene
        .working_dir
        .parent()
        .unwrap()
        .join("shared-options.txt");
    let original = b"version:3955\r\nfov:0.5\r\n";
    std::fs::write(&shared, original).unwrap();
    let link = scene.working_dir.join(OPTIONS_FILE);
    // 文件符号链接要开发者模式或管理员。
    if let Err(err) = std::os::windows::fs::symlink_file(&shared, &link) {
        eprintln!("建不出文件符号链接（{err}），跳过这条用例的断言");
        return;
    }

    let notes = scene.fill(Some("zh-CN")).await;

    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_link(&link).unwrap(), shared);
    assert_eq!(std::fs::read(&shared).unwrap(), original);
    assert_eq!(notes, [LINKED_OPTIONS]);
}

/// 目录联接与符号链接一样不跟随。options.txt 在（哪怕是链接），模组就不再铺默认设置，那几份也不补。
#[cfg(windows)]
#[tokio::test]
async fn an_options_file_that_is_a_junction_is_left_alone_with_the_mod_defaults() {
    let scene = scene(V1_21_1);
    let target = scene.working_dir.parent().unwrap().join("elsewhere");
    std::fs::create_dir_all(&target).unwrap();
    let pending = "config/yosbr/options.txt";
    scene.write(pending, b"fov:0.8\n");
    let link = scene.working_dir.join(OPTIONS_FILE);
    junction(&link, &target);

    let notes = scene.fill(Some("zh-CN")).await;

    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(std::fs::read_dir(&target).unwrap().next().is_none());
    assert_eq!(scene.read(pending).unwrap(), b"fov:0.8\n");
    assert_eq!(scene.record_bytes(), None);
    assert_eq!(notes, [LINKED_OPTIONS]);
}

/// config 或它下面的一级是指向别的实例的联接（共用整合包配置）时，补的行会穿过联接写进别人的文件，记账却记在
/// 这里：不补，也不新建 options.txt 抢在模组前面。
#[cfg(windows)]
#[tokio::test]
async fn mod_defaults_behind_a_junction_are_left_alone() {
    let cases = [
        ("config", "config/yosbr/options.txt"),
        (
            "config/defaultoptions",
            "config/defaultoptions/extra/options.txt",
        ),
    ];
    for (level, pending) in cases {
        let scene = scene(V1_21_1);
        let target = scene.working_dir.parent().unwrap().join("other-config");
        let behind = target.join(native(&pending[level.len() + 1..]));
        std::fs::create_dir_all(behind.parent().unwrap()).unwrap();
        let original = b"version:3955\nfov:0.8\n";
        std::fs::write(&behind, original).unwrap();
        junction(&scene.working_dir.join(native(level)), &target);

        let notes = scene.fill(Some("zh-CN")).await;

        assert_eq!(std::fs::read(&behind).unwrap(), original, "{pending}");
        assert_eq!(scene.options(), None, "{pending}");
        assert_eq!(scene.record_bytes(), None, "{pending}");
        assert_eq!(notes, [linked_note(pending, level)], "{pending}");
    }
}

/// 模组默认设置自己就是链接时同样不碰，说明里不重复路径。
#[cfg(windows)]
#[tokio::test]
async fn a_mod_defaults_file_that_is_a_link_itself_is_left_alone() {
    let scene = scene(V1_21_1);
    let pending = "config/defaultoptions/options.txt";
    let target = scene.working_dir.parent().unwrap().join("elsewhere");
    std::fs::create_dir_all(&target).unwrap();
    junction(&scene.working_dir.join(native(pending)), &target);

    let notes = scene.fill(Some("zh-CN")).await;

    assert!(std::fs::read_dir(&target).unwrap().next().is_none());
    assert_eq!(scene.options(), None);
    assert_eq!(
        notes,
        [format!(
            "{pending} 是符号链接或目录联接，启动器不修改链接目标，也不新建 options.txt，由模组照常应用默认设置"
        )]
    );
}

/// 联接后面没有模组的默认设置，模组也就没有东西可铺：options.txt 照常建在实例自己的目录里，联接后面一个文件
/// 都不加。
#[cfg(windows)]
#[tokio::test]
async fn a_junction_without_mod_defaults_behind_it_does_not_hold_the_options_file_back() {
    let scene = scene(V1_21_1);
    let target = scene.working_dir.parent().unwrap().join("other-config");
    std::fs::create_dir_all(target.join("jei")).unwrap();
    std::fs::write(target.join("jei").join("jei.cfg"), b"x").unwrap();
    junction(&scene.working_dir.join("config"), &target);

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.options().unwrap(),
        b"lang:zh_cn\nonboardAccessibility:false\n"
    );
    let behind: Vec<_> = std::fs::read_dir(&target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(behind, ["jei"]);
    assert_eq!(notes, ["游戏语言设为 zh_cn，跟随系统语言 zh-CN", SKIPPED]);
}

/// 几个实例共用的配置里只要有一个跑过 YOSBR，联接后面就有一份空的 config/yosbr/options.txt。与实例自己
/// 目录里的空文件一样不为它让路：options.txt 照常建在实例自己的目录里，联接后面的空文件一个字节都不动，也不
/// 记账；关着「跳过引导」又没有语言可写时，同样新建一份只写着数据版本的挡在模组前面。只有空白的、只有 BOM 或
/// BOM 加空白的同样算空。
#[cfg(windows)]
#[tokio::test]
async fn blank_mod_defaults_behind_a_junction_do_not_hold_the_options_file_back() {
    const VERSION_ONLY_BEFORE_BLANK_DEFAULTS: &str = "模组的默认设置为空，如不新建 options.txt，模组将应用空文件。已新建只含数据版本的 options.txt，以免游戏将首次无障碍引导标记为已完成";
    let pending = "config/yosbr/options.txt";
    /// 把 `level` 做成联接，指向实例外一份共用配置，`pending` 在联接后面的那份写成 `blank`，返回它的位置。
    fn shared(scene: &Scene, level: &str, pending: &str, blank: &[u8]) -> PathBuf {
        let target = scene.working_dir.parent().unwrap().join("other-config");
        let behind = target.join(native(&pending[level.len() + 1..]));
        std::fs::create_dir_all(behind.parent().unwrap()).unwrap();
        std::fs::write(&behind, blank).unwrap();
        junction(&scene.working_dir.join(native(level)), &target);
        behind
    }
    for level in ["config", "config/yosbr"] {
        for blank in [
            &b""[..],
            &b"\r\n \t\n"[..],
            &b"\xef\xbb\xbf"[..],
            &b"\xef\xbb\xbf\r\n"[..],
        ] {
            let skipping = scene(V1_21_1);
            let behind = shared(&skipping, level, pending, blank);
            let notes = skipping.fill(Some("zh-CN")).await;
            assert_eq!(
                skipping.options().unwrap(),
                b"lang:zh_cn\nonboardAccessibility:false\n",
                "{level} {blank:?}"
            );
            assert_eq!(std::fs::read(&behind).unwrap(), blank, "{level} {blank:?}");
            assert_eq!(skipping.record_bytes(), None, "{level} {blank:?}");
            assert_eq!(
                notes,
                ["游戏语言设为 zh_cn，跟随系统语言 zh-CN", SKIPPED],
                "{level} {blank:?}"
            );

            let showing = scene(V1_21_1);
            let behind = shared(&showing, level, pending, blank);
            let report = showing
                .fill_with(Some("en-US"), Some("lang-test"), false)
                .await;
            assert!(report.failures.is_empty(), "{:?}", report.failures);
            assert_eq!(
                showing.options().unwrap(),
                b"version:3319\n",
                "{level} {blank:?}"
            );
            assert_eq!(std::fs::read(&behind).unwrap(), blank, "{level} {blank:?}");
            assert_eq!(showing.record_bytes(), None, "{level} {blank:?}");
            assert_eq!(
                report.notes,
                [VERSION_ONLY_BEFORE_BLANK_DEFAULTS],
                "{level} {blank:?}"
            );
        }
    }
}

/// 联接后面那份空的与实例自己目录里有内容的那份同在时，有内容的照补、照记账，不新建 options.txt；空的那份在
/// 联接后面补不了，一个字节都不动，记一条说明。
#[cfg(windows)]
#[tokio::test]
async fn a_blank_mod_defaults_file_behind_a_junction_next_to_a_real_one_is_left_alone() {
    const YOSBR: &str = "config/yosbr/options.txt";
    const OWN: &str = "config/defaultoptions/options.txt";
    let scene = scene(V1_21_1);
    let target = scene.working_dir.parent().unwrap().join("shared-yosbr");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join(OPTIONS_FILE), b"").unwrap();
    junction(&scene.working_dir.join(native("config/yosbr")), &target);
    scene.write(OWN, b"fov:0.6\n");

    let notes = scene.fill(Some("zh-CN")).await;

    assert_eq!(std::fs::read(target.join(OPTIONS_FILE)).unwrap(), b"");
    assert_eq!(
        scene.read(OWN).unwrap(),
        b"fov:0.6\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(scene.options(), None);
    assert_eq!(
        scene.record(),
        serde_json::json!({"files": {
            OWN: ["lang:zh_cn", "onboardAccessibility:false"],
        }})
    );
    assert_eq!(
        notes,
        [
            linked_note(YOSBR, "config/yosbr"),
            pending_note(OWN),
            "游戏语言设为 zh_cn，跟随系统语言 zh-CN".to_owned(),
            SKIPPED.to_owned(),
        ]
    );
}

/// 索引读不出来只算语言这一项没做成：报给调用方，引导那一行不受牵连。
#[tokio::test]
async fn damaged_asset_index_is_reported_and_onboarding_is_still_written() {
    let scene = scene(V1_21_1);
    let path = scene.layout.asset_index_json("lang-test").unwrap();
    std::fs::write(path, b"{not json").unwrap();

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), true)
        .await;

    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(report.notes, [SKIPPED]);
    assert_eq!(scene.options().unwrap(), b"onboardAccessibility:false\n");
}

#[tokio::test]
async fn damaged_asset_index_with_the_switch_off_writes_nothing() {
    let scene = scene(V1_21_1);
    let path = scene.layout.asset_index_json("lang-test").unwrap();
    std::fs::write(path, b"{not json").unwrap();

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), false)
        .await;

    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(scene.options(), None);
}

// ---- 记账 ----

fn record_path() -> String {
    format!("{PETALFALL_META_DIR}/{FILLED_LINES_FILE}")
}

impl Scene {
    /// 记账文件的原始字节，没有时为 `None`。
    fn record_bytes(&self) -> Option<Vec<u8>> {
        self.read(&record_path())
    }

    /// 记账文件按 JSON 读出的内容。
    fn record(&self) -> serde_json::Value {
        serde_json::from_slice(&self.record_bytes().expect("应有记账文件")).unwrap()
    }
}

/// 两份模组默认设置各补各的，各记各的：记的是逐字的整行，不带行尾，CRLF 文件也一样；读回来与写的一致。
#[tokio::test]
async fn lines_filled_into_mod_defaults_are_recorded_per_file() {
    let scene = scene(V1_21_1);
    scene.write("config/yosbr/options.txt", b"fov:0.8\r\n\xff\xfe:1\r\n");
    scene.write(
        "config/defaultoptions/options.txt",
        b"lang:ja_jp\nfov:0.6\n",
    );

    scene.fill(Some("zh-CN")).await;

    assert_eq!(
        scene.read("config/yosbr/options.txt").unwrap(),
        b"fov:0.8\r\n\xff\xfe:1\r\nlang:zh_cn\r\nonboardAccessibility:false\r\n"
    );
    assert_eq!(
        scene.record(),
        serde_json::json!({"files": {
            "config/defaultoptions/options.txt": ["onboardAccessibility:false"],
            "config/yosbr/options.txt": ["lang:zh_cn", "onboardAccessibility:false"],
        }})
    );
    let read = read_filled_lines(&scene.working_dir).await.unwrap();
    assert_eq!(
        read.lines_for("config/yosbr/options.txt").unwrap(),
        ["lang:zh_cn", "onboardAccessibility:false"]
    );
    assert_eq!(
        read.lines_for("config/defaultoptions/options.txt").unwrap(),
        ["onboardAccessibility:false"]
    );
    assert_eq!(
        read.lines_for("config/defaultoptions/extra/options.txt"),
        None
    );
}

/// 关掉跳过引导时空文件里补的 `version:3319` 也是启动器补的，一起记；有内容的那份没补它，也就不记。
#[tokio::test]
async fn the_data_version_line_is_recorded_with_the_language() {
    let scene = scene(V1_21_1);
    scene.write("config/yosbr/options.txt", b"\r\n");
    scene.write("config/defaultoptions/extra/options.txt", b"fov:0.6\n");

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), false)
        .await;

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        scene.read("config/yosbr/options.txt").unwrap(),
        b"\r\nversion:3319\r\nlang:zh_cn\r\n"
    );
    assert_eq!(
        scene.record(),
        serde_json::json!({"files": {
            "config/defaultoptions/extra/options.txt": ["lang:zh_cn"],
            "config/yosbr/options.txt": ["version:3319", "lang:zh_cn"],
        }})
    );
}

/// 同一份文件以后又补了别的行就并进去，按补上的先后排；已记过的行再补一次（有人把它删了）不重复记。
#[tokio::test]
async fn a_later_fill_of_the_same_file_merges_into_the_record() {
    let scene = scene(V1_21_1);
    let pending = "config/defaultoptions/options.txt";
    scene.write(pending, b"fov:0.6\n");
    scene.write("config/yosbr/options.txt", b"fov:0.8\n");

    let report = scene.fill_without_following(true).await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let onboarding_only = serde_json::json!({"files": {
        "config/defaultoptions/options.txt": ["onboardAccessibility:false"],
        "config/yosbr/options.txt": ["onboardAccessibility:false"],
    }});
    assert_eq!(scene.record(), onboarding_only);

    // 只有一份又补了行：另一份的记录原样。
    scene.write(
        "config/yosbr/options.txt",
        b"lang:de_de\nfov:0.8\nonboardAccessibility:false\n",
    );
    scene.fill(Some("zh-CN")).await;
    assert_eq!(
        scene.read(pending).unwrap(),
        b"fov:0.6\nonboardAccessibility:false\nlang:zh_cn\n"
    );
    let merged = serde_json::json!({"files": {
        "config/defaultoptions/options.txt": ["onboardAccessibility:false", "lang:zh_cn"],
        "config/yosbr/options.txt": ["onboardAccessibility:false"],
    }});
    assert_eq!(scene.record(), merged);

    scene.write(pending, b"fov:0.6\nonboardAccessibility:false\n");
    scene.fill(Some("zh-CN")).await;
    assert_eq!(
        scene.read(pending).unwrap(),
        b"fov:0.6\nonboardAccessibility:false\nlang:zh_cn\n"
    );
    assert_eq!(scene.record(), merged);
}

/// 什么都没补的一局不产生记账文件，已有的也一个字节都不改写：补的是 options.txt、模组那份已经什么都有、
/// 只改了语言的写法、两个开关都关掉。
#[tokio::test]
async fn a_fill_that_adds_nothing_to_mod_defaults_leaves_the_record_alone() {
    let into_options = scene(V1_21_1);
    into_options.write(OPTIONS_FILE, b"fov:0.5\n");
    into_options.write("config/yosbr/options.txt", b"fov:0.8\n");
    into_options.fill(Some("zh-CN")).await;
    assert_eq!(
        into_options.options().unwrap(),
        b"fov:0.5\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(into_options.record_bytes(), None);

    let fresh = scene(V1_21_1);
    fresh.fill(Some("zh-CN")).await;
    assert!(fresh.options().is_some());
    assert_eq!(fresh.record_bytes(), None);

    let earlier = br#"{"files":{"config/yosbr/options.txt":["lang:zh_cn"]}}"#;
    let cases: [(&[u8], bool, bool); 3] = [
        (b"lang:ja_jp\nonboardAccessibility:true\n", true, true),
        (b"lang:zh_CN\nonboardAccessibility:false\n", true, true),
        (b"fov:0.8\n", false, false),
    ];
    for (original, follow, skip) in cases {
        for existing_record in [None, Some(&earlier[..])] {
            let scene = scene(V1_21_1);
            scene.write("config/defaultoptions/options.txt", original);
            if let Some(bytes) = existing_record {
                scene.write(&record_path(), bytes);
            }
            let report = if follow {
                scene
                    .fill_with(Some("zh-CN"), Some("lang-test"), skip)
                    .await
            } else {
                scene.fill_without_following(skip).await
            };
            assert!(report.failures.is_empty(), "{:?}", report.failures);
            assert_eq!(
                scene.record_bytes().as_deref(),
                existing_record,
                "{:?}",
                String::from_utf8_lossy(original)
            );
        }
    }
}

/// 记账读不懂时照实报错，不覆盖它（里面记着的行导出时还要靠它去掉）；补行本身照做，不撤回。
#[tokio::test]
async fn an_unreadable_record_is_reported_and_kept_while_the_lines_stay_filled() {
    let scene = scene(V1_21_1);
    let pending = "config/yosbr/options.txt";
    scene.write(pending, b"fov:0.8\n");
    scene.write(&record_path(), b"{not json");

    let report = scene
        .fill_with(Some("zh-CN"), Some("lang-test"), true)
        .await;

    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(
        matches!(&report.failures[0], CoreError::JsonFileInvalid { path, .. } if path.ends_with(FILLED_LINES_FILE)),
        "{:?}",
        report.failures
    );
    assert_eq!(
        scene.read(pending).unwrap(),
        b"fov:0.8\nlang:zh_cn\nonboardAccessibility:false\n"
    );
    assert_eq!(scene.record_bytes().unwrap(), b"{not json");
    assert_eq!(
        report.notes,
        [
            pending_note(pending).as_str(),
            "游戏语言设为 zh_cn，跟随系统语言 zh-CN",
            SKIPPED
        ]
    );
}

fn lines(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn recorded_lines_are_dropped_with_their_line_ends_and_every_other_byte_stays() {
    let ours = lines(&["lang:zh_cn", "onboardAccessibility:false"]);
    let cases: [(&[u8], &[u8]); 7] = [
        (
            b"version:3955\r\nfov:0.8\r\n\xff\xfe:1\r\nlang:zh_cn\r\nonboardAccessibility:false\r\n",
            b"version:3955\r\nfov:0.8\r\n\xff\xfe:1\r\n",
        ),
        (
            b"fov:0.8\nlang:zh_cn\nonboardAccessibility:false\n",
            b"fov:0.8\n",
        ),
        // 末行没有行尾，单独的 \r 也是行尾
        (b"fov:0.8\nonboardAccessibility:false\nlang:zh_cn", b"fov:0.8\n"),
        (b"fov:0.8\rlang:zh_cn\ronboardAccessibility:false\r", b"fov:0.8\r"),
        // 只剩一条还在的，就只去掉这一条
        (b"fov:0.8\nonboardAccessibility:false\n", b"fov:0.8\n"),
        // 同样的行有两处，只去掉最后一处
        (
            b"lang:zh_cn\nfov:0.8\nlang:zh_cn\nonboardAccessibility:false\n",
            b"lang:zh_cn\nfov:0.8\n",
        ),
        // 原本是空文件，补的行去掉后又是空的
        (b"lang:zh_cn\nonboardAccessibility:false\n", b""),
    ];
    for (content, expected) in cases {
        assert_eq!(
            without_lines(content, &ours).as_deref(),
            Some(expected),
            "{:?}",
            String::from_utf8_lossy(content)
        );
    }
    assert_eq!(
        without_lines(
            b"\nversion:3319\nlang:zh_cn\n",
            &lines(&["version:3319", "lang:zh_cn"])
        )
        .as_deref(),
        Some(&b"\n"[..])
    );
}

/// 记着的行被人改掉或删掉了：不去掉任何别的行，只差大小写、多了前后缀的不算同一行。
#[test]
fn recorded_lines_that_are_gone_take_nothing_else_with_them() {
    let ours = lines(&["lang:zh_cn", "onboardAccessibility:false"]);
    let cases: [&[u8]; 8] = [
        b"",
        b"fov:0.8\n",
        b"fov:0.8\nlang:ja_jp\nonboardAccessibility:true\n",
        b"lang:zh_CN\n",
        b"lang:zh_cn_x\n",
        b" lang:zh_cn\n",
        b"xlang:zh_cn\r\n",
        b"lang:zh_cnonboardAccessibility:false\n",
    ];
    for content in cases {
        assert_eq!(
            without_lines(content, &ours),
            None,
            "{:?}",
            String::from_utf8_lossy(content)
        );
    }
    // 一条已经不在了：只去掉还在的那条，别的照留。
    assert_eq!(
        without_lines(b"lang:ja_jp\nfov:0.8\nonboardAccessibility:false\n", &ours).as_deref(),
        Some(&b"lang:ja_jp\nfov:0.8\n"[..])
    );
}

/// 随机内容：补行之后再按同样的行去掉，剩下的就是原内容（加上补行时为隔开而补的那个换行），一个字节不差。
#[test]
fn dropping_the_filled_lines_restores_the_original_bytes() {
    let added = lines(&["version:3319", "lang:zh_cn", SKIP_ONBOARDING_LINE]);
    for _ in 0..200 {
        let original: Vec<u8> = std::iter::repeat_with(|| fastrand::u8(..))
            .take(fastrand::usize(0..2048))
            .collect();
        let count = fastrand::usize(1..=added.len());
        let filled = with_lines(&original, &added[..count]);

        let kept = without_lines(&filled, &added[..count]).unwrap();

        assert_eq!(kept, with_lines(&original, &[]));
        assert!(kept.starts_with(&original));
    }
}

/// 只认那三份模组默认设置，不分大小写；记账里混进别的路径（被人改过）也不认。
#[test]
fn only_the_mod_default_options_are_looked_up_in_the_record() {
    let record = FilledLines {
        files: BTreeMap::from([
            (
                "config/yosbr/options.txt".to_owned(),
                lines(&["lang:zh_cn"]),
            ),
            (
                "config/fancymenu/options.txt".to_owned(),
                lines(&["lang:zh_cn"]),
            ),
        ]),
    };
    for relative in ["config/yosbr/options.txt", "Config/YOSBR/Options.txt"] {
        assert_eq!(
            record.lines_for(relative).unwrap(),
            ["lang:zh_cn"],
            "{relative}"
        );
    }
    for relative in [
        "config/fancymenu/options.txt",
        "config/defaultoptions/options.txt",
        "options.txt",
        "config/yosbr/options.txt.old",
    ] {
        assert_eq!(record.lines_for(relative), None, "{relative}");
    }
}

/// 按字节算出的改写结果与导入落盘那两步在盘上做出来的一样：两个开关位置、options.txt 与模组默认设置、空的与
/// 只剩 BOM 的都对得上。不在改写集合里的文件原样。
#[tokio::test]
async fn byte_rewrite_matches_what_the_import_steps_leave_on_disk() {
    let samples: [&[u8]; 7] = [
        b"lang:en_us\n",
        b"fov:70\nlang:en_us\r\nlang:EN_US\n",
        b"lang:en_us\nlang:zh_cn\n",
        b"fov:70\n",
        b"",
        b"\xef\xbb\xbf\n",
        b"\xef\xbb\xbflang:en_us\n",
    ];
    for relative in std::iter::once(OPTIONS_FILE).chain(MOD_DEFAULT_OPTIONS) {
        for bytes in samples {
            for drop_language in [true, false] {
                let tmp = tempfile::tempdir().unwrap();
                let path = tmp.path().join(relative);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, bytes).unwrap();
                if drop_language {
                    drop_pack_default_language(tmp.path()).await.unwrap();
                }
                remove_blank_options_file(tmp.path()).await.unwrap();
                let on_disk = std::fs::read(&path).ok();

                let expected = match on_disk {
                    None => Rewritten::Removed,
                    Some(written) if written == bytes => Rewritten::Same,
                    Some(written) => Rewritten::Changed(written),
                };
                let spelled = relative.to_ascii_uppercase();
                for spelling in [relative, spelled.as_str()] {
                    assert_eq!(
                        rewrite_pack_bytes(spelling, bytes, drop_language),
                        expected,
                        "{spelling} {bytes:?} drop_language={drop_language}"
                    );
                }
            }
        }
    }
    assert_eq!(
        rewrite_pack_bytes("config/yosbr/options.txt", b"lang:en_us\n", true),
        Rewritten::Changed(Vec::new()),
        "模组默认设置空了也不删"
    );
    for other in ["optionsof.txt", "config/options.txt", "options.txt.bak"] {
        assert!(!is_rewrite_target(other), "{other}");
        assert_eq!(rewrite_pack_bytes(other, b"", true), Rewritten::Same);
    }
}

/// 只去掉这份文件名下的记账（不分大小写），别的文件照记；没有它的记录时不写文件；读不懂的记账照实报错。
#[tokio::test]
async fn forgetting_filled_lines_drops_only_that_file() {
    let tmp = tempfile::tempdir().unwrap();
    let working_dir = tmp.path();
    record_filled_lines(
        working_dir,
        &[
            ("config/yosbr/options.txt", lines(&["lang:zh_cn"])),
            (
                "config/defaultoptions/options.txt",
                lines(&["onboardAccessibility:false"]),
            ),
        ],
    )
    .await
    .unwrap();

    forget_filled_lines(working_dir, "Config/YOSBR/options.txt")
        .await
        .unwrap();
    let record = read_filled_lines(working_dir).await.unwrap();
    assert_eq!(
        record.files,
        BTreeMap::from([(
            "config/defaultoptions/options.txt".to_owned(),
            lines(&["onboardAccessibility:false"])
        )])
    );

    let path = filled_lines_path(working_dir);
    std::fs::write(&path, b"{\"files\":{}} ").unwrap();
    forget_filled_lines(working_dir, "config/yosbr/options.txt")
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"{\"files\":{}} ",
        "没有这份的记录：不重写"
    );

    let fresh = tempfile::tempdir().unwrap();
    forget_filled_lines(fresh.path(), "config/yosbr/options.txt")
        .await
        .unwrap();
    assert!(!filled_lines_path(fresh.path()).exists());

    std::fs::write(&path, b"not json").unwrap();
    assert!(matches!(
        forget_filled_lines(working_dir, "config/yosbr/options.txt").await,
        Err(CoreError::JsonFileInvalid { .. })
    ));
}
