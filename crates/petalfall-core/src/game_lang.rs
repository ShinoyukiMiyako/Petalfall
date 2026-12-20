//! 第一次启动前补全 options.txt：游戏语言跟随系统显示语言，默认跳过无障碍引导。
//!
//! 游戏自己不看系统语言，没有 options.txt 就是英文；现代版本第一次进游戏还要先走一遍无障碍引导。启动前在这里
//! 补上缺的行，新建、导入、补全出来的实例都走这一步。已有的行是玩家、整合包或默认设置定下的，意思一律不动；玩家
//! 在游戏里改过之后文件里自然有这些行，这里也就不再介入。唯一的例外是 `lang:` 的大小写要跟着这一局的版本走，
//! 见 [`respell_language`]。
//!
//! 语言码查这个版本的资源索引而不按版本号判断：同一种语言 1.11 起写 `zh_cn`，更早写 `zh_CN`，索引里的
//! 写法就是这个版本认的写法；哪个版本有哪些语言（`zh_hk` 只有新版才有）也一并由索引说了算。
//!
//! 整合包带着模组的默认设置（见 [`MOD_DEFAULT_OPTIONS`]）时，options.txt 要等模组第一次启动时铺出来，缺的行
//! 补进模组那份文件；那几份全是空的不算，照常新建。整合包里写着游戏默认语言的 `lang:` 行不算作者的选择，
//! 导入时去掉（见 [`drop_pack_default_language`]），之后与没写一样由这里补。补语言与去掉默认语言行都听
//! 配置里的 `follow_system_game_language`。补进模组那份文件的行按本机定，记账（见 [`FilledLines`]），
//! 导出整合包时去掉。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use petalfall_install::GameLayout;
use petalfall_instance::PETALFALL_META_DIR;
use petalfall_version::AssetObjectsIndex;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::launch::read_asset_index;

pub(crate) const OPTIONS_FILE: &str = "options.txt";
const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const LANG_KEY: &[u8] = b"lang:";
const ONBOARDING_KEY: &[u8] = b"onboardAccessibility:";

/// 不认识这个键的旧版本会忽略这一行，所以不必按版本区分。
const SKIP_ONBOARDING_LINE: &str = "onboardAccessibility:false";

/// 游戏的 `OptionsAccessibilityOnboardFix` 挂在这个数据版本上：加载 options.txt 时，数据版本比它低的文件
/// 一律把引导标成走过，没有 `version:` 行按 0 算，所以只写了语言的新文件也在内。
const ONBOARDING_FIX_DATA_VERSION: u32 = 3319;

/// 游戏默认语言。它在客户端 jar 里，资源索引查不到，要在查索引之前认出来。
const GAME_DEFAULT: &str = "en_us";

/// 系统语言的地区在索引里没有时退到的语言码。这张表只写把握大的：表外的语言猜一个地区不如保持英文。
/// `nb` 单列：书面挪威语在游戏里叫 `no_no`，没有 `nb_no`。
const DEFAULT_LANGUAGES: [(&str, &str); 26] = [
    ("ar", "ar_sa"),
    ("cs", "cs_cz"),
    ("da", "da_dk"),
    ("de", "de_de"),
    ("el", "el_gr"),
    ("en", GAME_DEFAULT),
    ("es", "es_es"),
    ("fi", "fi_fi"),
    ("fr", "fr_fr"),
    ("he", "he_il"),
    ("hu", "hu_hu"),
    ("id", "id_id"),
    ("it", "it_it"),
    ("ja", "ja_jp"),
    ("ko", "ko_kr"),
    ("nb", "no_no"),
    ("nl", "nl_nl"),
    ("pl", "pl_pl"),
    ("pt", "pt_br"),
    ("ro", "ro_ro"),
    ("ru", "ru_ru"),
    ("sv", "sv_se"),
    ("th", "th_th"),
    ("tr", "tr_tr"),
    ("uk", "uk_ua"),
    ("vi", "vi_vn"),
];

/// 模组放默认设置的位置（YOSBR、Default Options）。这两个模组只在 options.txt 不存在时才把它铺过去，
/// 启动器抢先写一份，整合包作者调好的设置就全作废了。所以 options.txt 还没有时不新建，缺的行补进这份
/// 文件，由模组连同作者的设置一起铺过去。在场的几份全是空的除外（见 [`has_content`]）。
///
/// Default Options 有两处：自己的 options.txt，和 1.18 起的 `extra/`（里面的文件按相对路径整份铺到游戏
/// 目录）。两处谁先铺随模组版本而变，先铺的那份成为 options.txt，所以两份都要补。
pub(crate) const MOD_DEFAULT_OPTIONS: [&str; 3] = [
    "config/yosbr/options.txt",
    "config/defaultoptions/options.txt",
    "config/defaultoptions/extra/options.txt",
];

/// 这两个模组放默认设置的目录，与 [`MOD_DEFAULT_OPTIONS`] 逐项对应。目录里的文件由模组在第一次启动时铺到
/// 游戏目录的同名位置，目标已经存在就不铺：options.txt 之外的文件（服务器列表、OptiFine 的设置）也是这样。
pub(crate) const MOD_DEFAULTS_DIRS: [&str; 3] = [
    "config/yosbr",
    "config/defaultoptions",
    "config/defaultoptions/extra",
];

/// 系统语言能落到的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
enum GameLanguage {
    /// 写进 `lang:` 的语言码，大小写是索引里的原样。
    Code(String),
    /// 就是游戏默认语言，不用写。
    GameDefault,
    /// 这个版本的索引里没有对应语言。
    Unavailable,
}

/// 这个版本的索引里有的语言：全小写的语言码到索引里的原样写法。
fn index_languages(index: &AssetObjectsIndex) -> HashMap<String, &str> {
    index
        .objects
        .keys()
        .filter_map(|logical| language_code(logical))
        .map(|code| (code.to_ascii_lowercase(), code))
        .collect()
}

/// 系统语言标签在这个版本的资源索引里对应的语言。
fn resolve_game_language(system: &str, index: &AssetObjectsIndex) -> GameLanguage {
    let available = index_languages(index);
    for candidate in candidates(system) {
        if candidate == GAME_DEFAULT {
            return GameLanguage::GameDefault;
        }
        if let Some(code) = available.get(&candidate) {
            return GameLanguage::Code((*code).to_owned());
        }
    }
    GameLanguage::Unavailable
}

/// 资源逻辑名里的语言码。1.7 起是 `minecraft/lang/`，`legacy` 索引（1.6）是 `lang/`。`realms/lang/` 不算：
/// 那是 Realms 界面的翻译，有它不等于游戏有这门语言。
pub(crate) fn language_code(logical: &str) -> Option<&str> {
    let file = logical
        .strip_prefix("minecraft/lang/")
        .or_else(|| logical.strip_prefix("lang/"))?;
    file.strip_suffix(".json")
        .or_else(|| file.strip_suffix(".lang"))
}

/// 语言标签（`zh-Hans-CN`、`de-AT`）对应的语言码，全部小写，靠前的优先。
fn candidates(tag: &str) -> Vec<String> {
    let tag = tag.to_ascii_lowercase();
    let mut subtags = tag.split(['-', '_']);
    let Some(language) = subtags.next() else {
        return Vec::new();
    };
    // 单字母子标签之后是扩展（`-u-co-phonebk`），里面的两字母段不是地区。
    let subtags: Vec<&str> = subtags.take_while(|subtag| subtag.len() > 1).collect();
    let region = subtags.iter().copied().find(|subtag| subtag.len() == 2);
    if language == "zh" {
        return chinese_candidates(&subtags, region)
            .iter()
            .map(|code| (*code).to_owned())
            .collect();
    }
    let exact = region.map(|region| format!("{language}_{region}"));
    let default = DEFAULT_LANGUAGES
        .iter()
        .find(|(name, _)| *name == language)
        .map(|(_, code)| (*code).to_owned());
    exact.into_iter().chain(default).collect()
}

/// 中文按简繁分，不按地区名拼：`zh_sg` 这样的语言码并不存在，新加坡用的是简体。
fn chinese_candidates(subtags: &[&str], region: Option<&str>) -> &'static [&'static str] {
    if subtags.contains(&"hans") {
        return &["zh_cn"];
    }
    match region {
        Some("hk" | "mo") => &["zh_hk", "zh_tw"],
        Some("tw") => &["zh_tw"],
        _ if subtags.contains(&"hant") => &["zh_tw"],
        _ => &["zh_cn"],
    }
}

/// options.txt 里是否已有这个键的一行。按字节看：文件不一定是 UTF-8，读成字符串再写回会毁掉别的内容。
fn has_line(options: &[u8], key: &[u8]) -> bool {
    options
        .split(|byte| matches!(byte, b'\n' | b'\r'))
        .any(|line| line.starts_with(key))
}

/// 文件里有没有内容，只有空白的不算。空文件里没有谁调过的东西，也没有要迁移的内容，补语言时与新文件一样
/// 处理（见 [`fill_options`]）。YOSBR 每次启动都会建一份空的默认设置，整合包常把它原样带进来，模组铺过去的
/// 也是一份空文件：在场的几份全是这样时不为它们让路，另有一份有内容或读不了的时才连它一起补（见 [`fill`]；
/// 它要是在链接后面就补不了，只记一条说明）。
///
/// 开头的一个 UTF-8 BOM 也不算：Windows 上的编辑器存成 UTF-8 时常带上它，只有它（或它加空白）的文件里同样
/// 一行设置都没有。
pub(crate) fn has_content(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    bytes.iter().any(|byte| !byte.is_ascii_whitespace())
}

/// 文件不存在，或存在但没有这个键。
fn lacks(existing: Option<&[u8]>, key: &[u8]) -> bool {
    !existing.is_some_and(|options| has_line(options, key))
}

/// 文件里有默认语言以外的 `lang:` 行。
fn names_another_language(options: &[u8]) -> bool {
    options
        .split(|byte| matches!(byte, b'\n' | b'\r'))
        .filter_map(|line| line.strip_prefix(LANG_KEY))
        .any(|value| !value.eq_ignore_ascii_case(GAME_DEFAULT.as_bytes()))
}

/// `lang:` 行写的语言码，全部小写；没有这一行时为 `None`。写了几行时游戏用最后一行。
fn written_language(options: &[u8]) -> Option<String> {
    options
        .split(|byte| matches!(byte, b'\n' | b'\r'))
        .filter_map(|line| line.strip_prefix(LANG_KEY))
        .next_back()
        .map(|code| String::from_utf8_lossy(code).trim().to_ascii_lowercase())
}

/// `lang:` 行换成这个版本的大小写后的完整内容，什么都不用改时返回 `None`。
///
/// 默认隔离策略下原版实例共用一份 options.txt，而语言码的大小写 1.11 变过：新版留下的 `zh_cn` 老版不认，老版
/// 写法的 `zh_CN` 碰上文件里新版的 `version:` 也不走游戏自己的小写迁移，两头都退回英文。只差大小写还是同一门
/// 语言，换写法不算改玩家的选择；这个版本没有的语言原样留着。
fn respell_language(options: &[u8], languages: &HashMap<String, &str>) -> Option<Vec<u8>> {
    let mut written = options.to_vec();
    for line in written.split_mut(|byte| matches!(byte, b'\n' | b'\r')) {
        if !line.starts_with(LANG_KEY) {
            continue;
        }
        let value = &mut line[LANG_KEY.len()..];
        let known = std::str::from_utf8(value)
            .ok()
            .and_then(|code| languages.get(&code.to_ascii_lowercase()));
        if let Some(code) = known {
            value.copy_from_slice(code.as_bytes());
        }
    }
    (written != options).then_some(written)
}

/// 加上这些行后的完整内容：原内容逐字节保留，换行风格跟随原文件。
fn with_lines(options: &[u8], lines: &[String]) -> Vec<u8> {
    let newline: &[u8] = match options.iter().position(|byte| *byte == b'\n') {
        Some(end) if end > 0 && options[end - 1] == b'\r' => b"\r\n",
        _ => b"\n",
    };
    let mut written = options.to_vec();
    if !options.is_empty() && !options.ends_with(b"\n") {
        written.extend_from_slice(newline);
    }
    for line in lines {
        written.extend_from_slice(line.as_bytes());
        written.extend_from_slice(newline);
    }
    written
}

/// 要不要声明数据版本。玩家要看引导（开关关着）时，游戏读到一份没有 `version:` 行的设置文件就把引导标成
/// 走过（见 [`ONBOARDING_FIX_DATA_VERSION`]）。会让它读到这种文件的有三种：往新文件或空文件里只写了语言；
/// 文件已经在、是空的（见 [`has_content`]）；空的模组默认设置等着被模组铺成 options.txt（`blank_defaults_pending`，
/// 这时新建一份声明了版本的 options.txt 挡在前面）。比这个版本老的游戏遇到更高的声明版本什么也不做，空文件
/// 里也没有要迁移的内容。有内容的已有文件不加：声明版本会让它跳过自己需要的迁移，引导弹不弹本来就由它自己
/// 的版本决定。文件不存在、也没有东西会被铺过来时不为这一行新建文件：游戏没有设置文件时自己会弹引导。
fn declares_data_version(
    existing: Option<&[u8]>,
    writes_language: bool,
    skip_onboarding: bool,
    blank_defaults_pending: bool,
) -> bool {
    !skip_onboarding
        && !existing.is_some_and(has_content)
        && (writes_language || existing.is_some() || blank_defaults_pending)
}

/// 补上缺的行后的完整内容，与补上的那几行（不含行尾）；`existing` 是现有内容（文件不存在时为 `None`），
/// 什么都不用补时返回 `None`。`blank_defaults_pending` 见 [`declares_data_version`]。
fn fill_options(
    existing: Option<&[u8]>,
    language: Option<&str>,
    skip_onboarding: bool,
    blank_defaults_pending: bool,
) -> Option<(Vec<u8>, Vec<String>)> {
    let language = language.filter(|_| lacks(existing, LANG_KEY));
    let mut lines = Vec::new();
    if declares_data_version(
        existing,
        language.is_some(),
        skip_onboarding,
        blank_defaults_pending,
    ) {
        lines.push(format!("version:{ONBOARDING_FIX_DATA_VERSION}"));
    }
    if let Some(code) = language {
        lines.push(format!("lang:{code}"));
    }
    if skip_onboarding && lacks(existing, ONBOARDING_KEY) {
        lines.push(SKIP_ONBOARDING_LINE.to_owned());
    }
    (!lines.is_empty()).then(|| (with_lines(existing.unwrap_or_default(), &lines), lines))
}

/// 第一行连同行尾的长度。`\r\n` 算一个行尾，单独的 `\r` 与 `\n` 各算一个，与 [`has_line`] 的切法一致。
fn first_line_len(bytes: &[u8]) -> usize {
    match bytes.iter().position(|byte| matches!(byte, b'\n' | b'\r')) {
        None => bytes.len(),
        Some(at) if bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n') => at + 2,
        Some(at) => at + 1,
    }
}

/// 去掉写着游戏默认语言的 `lang:` 行后的完整内容，其余逐字节保留；没有 `lang:` 行、或文件里还写着别的语言时
/// 返回 `None`。缺 `lang:` 时游戏用的就是默认语言，所以去掉这些行不改变游戏读到的结果。
pub(crate) fn without_default_language(options: &[u8]) -> Option<Vec<u8>> {
    if !has_line(options, LANG_KEY) || names_another_language(options) {
        return None;
    }
    let mut kept = Vec::with_capacity(options.len());
    let mut rest = options;
    while !rest.is_empty() {
        let (line, tail) = rest.split_at(first_line_len(rest));
        if !line.starts_with(LANG_KEY) {
            kept.extend_from_slice(line);
        }
        rest = tail;
    }
    Some(kept)
}

/// 导入时会改写的文件：options.txt 与 [`MOD_DEFAULT_OPTIONS`]。`relative` 是相对工作目录的正斜杠路径，不分大小写
/// （Windows 上只差大小写的是同一个文件）。
pub(crate) fn is_rewrite_target(relative: &str) -> bool {
    std::iter::once(OPTIONS_FILE)
        .chain(MOD_DEFAULT_OPTIONS)
        .any(|known| known.eq_ignore_ascii_case(relative))
}

/// 导入那两步（[`drop_pack_default_language`]、[`remove_blank_options_file`]）把一份文件改成了什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Rewritten {
    /// 原样留着。
    Same,
    /// 改成这些字节。
    Changed(Vec<u8>),
    /// 删掉。只有 options.txt 会这样。
    Removed,
}

/// `relative` 是改写集合里的文件（[`is_rewrite_target`]）时，导入那两步会把这份字节改成什么：`drop_language` 为真
/// （配置里的 `follow_system_game_language`）时去掉写着默认语言的 `lang:` 行；options.txt 去完后没有内容（见
/// [`has_content`]）为 `Removed`，这一条不看 `drop_language`。模组的默认设置空了也不删。不在集合里的为 `Same`。
///
/// 导入落盘的两步就按它改；就地更新拿整合包里的字节按它算出落盘后该是什么。两边走同一个函数，结果才不会对不上。
pub(crate) fn rewrite_pack_bytes(relative: &str, bytes: &[u8], drop_language: bool) -> Rewritten {
    if !is_rewrite_target(relative) {
        return Rewritten::Same;
    }
    let dropped = drop_language
        .then(|| without_default_language(bytes))
        .flatten();
    let content = dropped.as_deref().unwrap_or(bytes);
    if relative.eq_ignore_ascii_case(OPTIONS_FILE) && !has_content(content) {
        return Rewritten::Removed;
    }
    dropped.map_or(Rewritten::Same, Rewritten::Changed)
}

/// 文件的内容，不存在时为 `None`。
pub(crate) async fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

/// 去掉整合包带来的默认语言行，返回改过的文件（相对工作目录），按 options.txt、[`MOD_DEFAULT_OPTIONS`] 的顺序。
///
/// 整合包里的 `lang:en_us` 多半是作者把自己的 options.txt 整份带进来的，不是特意让玩家用英文；去掉它之后
/// 启动前的补全才会按系统语言来。写着别的语言的是作者有意选的，原样留着。只在导入的那一刻做：这时文件一定
/// 来自整合包，之后再出现的 `lang:en_us` 可能是玩家自己在游戏里选的。
///
/// 去掉后只剩空白的 options.txt 由 [`remove_blank_options_file`] 接着删掉。位置上不是普通文件的没有行可去，
/// 不为它让导入失败。
pub(crate) async fn drop_pack_default_language(working_dir: &Path) -> Result<Vec<&'static str>> {
    let mut changed = Vec::new();
    for relative in std::iter::once(OPTIONS_FILE).chain(MOD_DEFAULT_OPTIONS) {
        let path = working_dir.join(relative);
        if !is_regular_file(&path).await? {
            continue;
        }
        let Some(options) = read_optional(&path).await? else {
            continue;
        };
        let content = match rewrite_pack_bytes(relative, &options, true) {
            Rewritten::Same => continue,
            Rewritten::Changed(content) => content,
            // 这一步只去语言行：去完变空的 options.txt 照样写回，由 remove_blank_options_file 接着删；本来就空、
            // 没有语言行可去的不动。
            Rewritten::Removed => match without_default_language(&options) {
                Some(content) => content,
                None => continue,
            },
        };
        petalfall_base::fs::atomic_write(&path, &content).await?;
        changed.push(relative);
    }
    Ok(changed)
}

/// 整合包带来的 options.txt 是空的（见 [`has_content`]）时删掉它，返回删没删。本来就空的、去掉默认语言行后变空的都算，
/// 所以不看语言开关。空文件不是谁的设置，留着却处处碍事：游戏当它是老设置、直接把无障碍引导标成走过，模组见
/// 它已经在就不铺作者的默认设置，套默认设置也当它是包里自带的而不补模板。只在导入的那一刻做，这时文件一定
/// 来自整合包。模组那几份空的默认设置不删：补全与套默认设置都认得（见 [`has_content`]）。
pub(crate) async fn remove_blank_options_file(working_dir: &Path) -> Result<bool> {
    let path = working_dir.join(OPTIONS_FILE);
    if !is_regular_file(&path).await? {
        return Ok(false);
    }
    let Some(options) = read_optional(&path).await? else {
        return Ok(false);
    };
    // 语言行已在上一步按开关处理过，这里只看空不空。
    if rewrite_pack_bytes(OPTIONS_FILE, &options, false) != Rewritten::Removed {
        return Ok(false);
    }
    tokio::fs::remove_file(&path)
        .await
        .map_err(|source| petalfall_base::Error::Io { path, source })?;
    Ok(true)
}

/// 路径上是不是普通文件（不跟随符号链接）；不存在时为 `false`。
async fn is_regular_file(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => Ok(meta.is_file()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

/// 路径本身是不是符号链接或目录联接（Windows 上 `is_symlink` 对两者都为真）；不存在时为 `false`。
async fn is_link(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

/// 一份模组默认设置在盘上的情形，见 [`read_mod_defaults`]。
enum ModDefaults {
    Absent,
    /// 工作目录之下的 `level` 这一级（正斜杠相对路径）是链接，链接后面这个位置上有东西；`blank` 为真时它是
    /// 一份空文件（见 [`has_content`]），为假时是一份有内容的文件，或是个目录。
    Linked {
        level: &'static str,
        blank: bool,
    },
    /// 路径上没有链接，带着现有内容。
    Present(Vec<u8>),
}

/// 读一份模组默认设置（`relative` 见 [`MOD_DEFAULT_OPTIONS`]），不透过链接去补：工作目录之下的哪一级（`config`、
/// `config/yosbr`，直到文件本身）是符号链接或目录联接，就只透过链接看这份文件在不在、是不是空的，不带回内容。
/// 后面没有的当它不在，后面是空文件的标出来：两种模组铺过去都没有作者的设置，options.txt 照常建在实例自己的
/// 目录里，不为一个与此无关的联接（比如几个实例共用整合包配置，YOSBR 每次启动都在里面留一份空文件）放弃补全。
/// 工作目录本身及其上级不看：整个实例在链接后面时，补的行仍落在这个实例自己的文件里。
async fn read_mod_defaults(working_dir: &Path, relative: &'static str) -> Result<ModDefaults> {
    let levels = relative
        .match_indices('/')
        .map(|(end, _)| &relative[..end])
        .chain(std::iter::once(relative));
    for level in levels {
        if is_link(&working_dir.join(level)).await? {
            let path = working_dir.join(relative);
            let meta = match tokio::fs::metadata(&path).await {
                Ok(meta) => meta,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ModDefaults::Absent);
                }
                Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
            };
            // 链接后面是目录的读不了，与路径上没有链接时读不了的一样按有内容算。
            let blank = if meta.is_file() {
                match read_optional(&path).await? {
                    Some(existing) => !has_content(&existing),
                    None => return Ok(ModDefaults::Absent),
                }
            } else {
                false
            };
            return Ok(ModDefaults::Linked { level, blank });
        }
    }
    Ok(match read_optional(&working_dir.join(relative)).await? {
        Some(existing) => ModDefaults::Present(existing),
        None => ModDefaults::Absent,
    })
}

/// 决定要补哪些行所需的启动时状态。
pub(crate) struct OptionsInputs<'a> {
    /// 系统显示语言的 BCP 47 标签；读不出来时为 `None`。
    pub(crate) system: Option<&'a str>,
    /// 这个版本的资源索引 id；版本没有资源索引时为 `None`。
    pub(crate) asset_index_id: Option<&'a str>,
    /// 配置里的 `skip_accessibility_onboarding`。
    pub(crate) skip_onboarding: bool,
    /// 配置里的 `follow_system_game_language`。关掉时不补 `lang:`；已有语言的大小写照样跟着版本走，那是让
    /// 文件里已有的选择在这个版本继续生效，不是替玩家选语言。
    pub(crate) follow_system: bool,
}

/// 这一局的界面会用哪门语言，语言码全部小写；是游戏默认语言时为 `None`。
///
/// 在补全 options.txt（[`fill_missing_options`]）之前就要知道，所以照补全的口径推：options.txt 在就看它，不在就看
/// 等着铺过去的模组默认设置（[`MOD_DEFAULT_OPTIONS`]），都没写语言的按 `system` 补。`system` 是系统语言标签，
/// 「游戏语言跟随系统语言」关着时传 `None`。
pub(crate) async fn upcoming_language(
    system: Option<&str>,
    index: &AssetObjectsIndex,
    working_dir: &Path,
) -> Result<Option<String>> {
    let written = match read_optional(&working_dir.join(OPTIONS_FILE)).await? {
        Some(options) => written_language(&options),
        None => {
            let mut written = None;
            for relative in MOD_DEFAULT_OPTIONS {
                if let Some(options) = read_optional(&working_dir.join(relative)).await? {
                    written = written.or_else(|| written_language(&options));
                }
            }
            written
        }
    };
    if let Some(code) = written {
        return Ok((code != GAME_DEFAULT).then_some(code));
    }
    Ok(
        match system.map(|system| resolve_game_language(system, index)) {
            Some(GameLanguage::Code(code)) => Some(code.to_ascii_lowercase()),
            Some(GameLanguage::GameDefault | GameLanguage::Unavailable) | None => None,
        },
    )
}

/// 补全的经过，由调用方写进启动日志。
#[derive(Debug, Default)]
pub(crate) struct OptionsReport {
    /// 做了什么，或语言为什么没写。
    pub(crate) notes: Vec<String>,
    /// 这一步没做成的原因。这里只有便利项，不该为它挡下启动，所以不向上冒泡。
    pub(crate) failures: Vec<CoreError>,
}

/// 补全工作目录里的 options.txt。
pub(crate) async fn fill_missing_options(
    inputs: &OptionsInputs<'_>,
    layout: &GameLayout,
    working_dir: &Path,
) -> OptionsReport {
    let mut report = OptionsReport::default();
    if let Err(err) = fill(inputs, layout, working_dir, &mut report).await {
        report.failures.push(err);
    }
    report
}

/// options.txt 在就补它；不在而模组的默认设置在，就补那份文件、不新建 options.txt（见
/// [`MOD_DEFAULT_OPTIONS`]）；都不在才新建。模组的默认设置全是空的也算不在（见 [`has_content`]）。
///
/// 只要有一份有内容（读不了的也按有内容算），在场的每一份连同空的都补：哪一份先被铺成 options.txt 由模组
/// 说了算（YOSBR 在加载器初始化时就铺，早于 Default Options），漏掉的恰是先铺的那份时，铺出来的
/// options.txt 里就没有语言。补进模组那份文件的行记进记账（见 [`FilledLines`]）。
///
/// 玩家在实例里建的符号链接与目录联接不跟随，与导出、移动、备份、套默认设置同一口径：原子写入落在链接的位置上，
/// 会把链接换成一份普通文件，从此不再与链接后面的文件同步；路径上有一级是链接时，补的行又会写进链接后面别的
/// 实例的文件，记账却记在这里。所以 options.txt 是链接时整份不动；模组默认设置的路径上有链接时不往上写，链接后面
/// 有内容的按读不了算，空的与路径上没有链接的空文件一样参与「全是空的」那次判断（见 [`read_mod_defaults`]）。
/// 已知局限：硬链接认不出来，照普通文件补，补完这一处就与别处的那份分开了。
async fn fill(
    inputs: &OptionsInputs<'_>,
    layout: &GameLayout,
    working_dir: &Path,
    report: &mut OptionsReport,
) -> Result<()> {
    let path = working_dir.join(OPTIONS_FILE);
    // options.txt 在（哪怕是链接），模组就不会再铺默认设置，那几份也不必去看。
    if is_link(&path).await? {
        report.notes.push(
            "options.txt 是符号链接或目录联接，启动器不修改链接目标，未补全缺少的行".to_owned(),
        );
        return Ok(());
    }
    if let Some(existing) = read_optional(&path).await? {
        fill_file(&path, Some(&existing), inputs, layout, report, false).await?;
        return Ok(());
    }
    let mut pending = Vec::new();
    let mut linked = Vec::new();
    let mut unreadable = false;
    for relative in MOD_DEFAULT_OPTIONS {
        let defaults = working_dir.join(relative);
        match read_mod_defaults(working_dir, relative).await {
            Ok(ModDefaults::Present(existing)) => pending.push((relative, defaults, existing)),
            Ok(ModDefaults::Absent) => {}
            // 链接后面的那份不往上写：有内容的也就与读不了的一样按有内容算。空的铺过去也没有作者的设置，新建的
            // options.txt 落在实例自己的目录里、不经过链接，所以与路径上没有链接的空文件一样不为它让路。
            Ok(ModDefaults::Linked { level, blank }) => {
                unreadable |= !blank;
                linked.push((relative, level));
            }
            // 读不了的说不清有没有内容，按有算：不新建 options.txt，读得了的几份照补。
            Err(err) => {
                unreadable = true;
                report.failures.push(err);
            }
        }
    }
    if !unreadable && !pending.iter().any(|(_, _, existing)| has_content(existing)) {
        // 在场的几份全是空的（链接后面的也算）：不新建 options.txt 的话，模组会把其中一份空文件铺过去。
        let blank_defaults_pending = !pending.is_empty() || !linked.is_empty();
        fill_file(&path, None, inputs, layout, report, blank_defaults_pending).await?;
        return Ok(());
    }
    // 不新建 options.txt 时链接后面的那几份（连同空的）都补不了；链接是玩家有意建的，记说明而不记失败。
    for (relative, level) in linked {
        let what = if level == relative {
            relative.to_owned()
        } else {
            format!("{relative} 路径上的 {level}")
        };
        report.notes.push(format!(
            "{what} 是符号链接或目录联接，启动器不修改链接目标，也不新建 options.txt，由模组照常应用默认设置"
        ));
    }
    let mut filled = Vec::new();
    for (relative, defaults, existing) in &pending {
        // 哪一份先被铺过去说不准，一份写不进去不耽误别的；说明只在这一份没出错时才记，排在它自己的几条前面。
        let at = report.notes.len();
        match fill_file(defaults, Some(existing), inputs, layout, report, false).await {
            Ok(added) => {
                report.notes.insert(
                    at,
                    format!(
                        "options.txt 尚不存在，{relative} 将在首次启动时生效，缺少的行补入此文件"
                    ),
                );
                if !added.is_empty() {
                    filled.push((*relative, added));
                }
            }
            Err(err) => report.failures.push(err),
        }
    }
    // 记账写不进去也不撤回补上的行：它们照样随模组铺进 options.txt，只是导出整合包时会跟着带走。
    record_filled_lines(working_dir, &filled).await
}

/// 补全一份文件，返回补上的那几行（不含行尾；只改了语言写法时为空）：`existing` 是它现有的内容，文件不存在时
/// 为 `None`。`blank_defaults_pending` 见 [`declares_data_version`]。
async fn fill_file(
    path: &Path,
    existing: Option<&[u8]>,
    inputs: &OptionsInputs<'_>,
    layout: &GameLayout,
    report: &mut OptionsReport,
    blank_defaults_pending: bool,
) -> Result<Vec<String>> {
    let language = if lacks(existing, LANG_KEY) {
        choose_language(inputs, layout, report).await
    } else {
        None
    };
    let respelled = match existing {
        Some(options) => respell_existing_language(options, inputs, layout, report).await,
        None => None,
    };
    let was_respelled = respelled.is_some();
    let filled = fill_options(
        respelled.as_deref().or(existing),
        language.as_deref(),
        inputs.skip_onboarding,
        blank_defaults_pending,
    );
    let (content, added) = match (filled, respelled) {
        (Some(filled), _) => filled,
        (None, Some(respelled)) => (respelled, Vec::new()),
        (None, None) => return Ok(Vec::new()),
    };
    petalfall_base::fs::atomic_write(path, &content).await?;
    if let (Some(code), Some(system)) = (&language, inputs.system) {
        report
            .notes
            .push(format!("游戏语言设为 {code}，跟随系统语言 {system}"));
    }
    if was_respelled {
        report
            .notes
            .push("游戏语言的写法已更换为此版本的大小写".to_owned());
    }
    if inputs.skip_onboarding && lacks(existing, ONBOARDING_KEY) {
        report.notes.push("已跳过游戏的首次无障碍引导".to_owned());
    }
    // 只为引导写了数据版本时单独说一句：没写语言也没写引导那一行，不说就看不出文件为什么被动过。文件本来不在
    // 时并没有一份空的设置文件，那是在场的模组默认设置全是空的（见 [`declares_data_version`]），要说清为什么建。
    if language.is_none()
        && declares_data_version(
            existing,
            false,
            inputs.skip_onboarding,
            blank_defaults_pending,
        )
    {
        let note = if existing.is_some() {
            "设置文件为空，已写入数据版本，以免游戏将首次无障碍引导标记为已完成"
        } else {
            "模组的默认设置为空，如不新建 options.txt，模组将应用空文件。已新建只含数据版本的 options.txt，以免游戏将首次无障碍引导标记为已完成"
        };
        report.notes.push(note.to_owned());
    }
    Ok(added)
}

/// 现有语言按这个版本的写法改过后的内容（见 [`respell_language`]）。索引读不出来只算这一项没做成，记进
/// `report`，引导那一行照写。
async fn respell_existing_language(
    options: &[u8],
    inputs: &OptionsInputs<'_>,
    layout: &GameLayout,
    report: &mut OptionsReport,
) -> Option<Vec<u8>> {
    // 默认语言不在索引里，也没有写法之分。英文玩家每局都走到这里，不为它读一次索引。
    if !names_another_language(options) {
        return None;
    }
    let id = inputs.asset_index_id?;
    match read_asset_index(layout, id).await {
        Ok(index) => respell_language(options, &index_languages(&index)),
        Err(err) => {
            report.failures.push(err);
            None
        }
    }
}

/// 这个版本的 `lang:` 该写什么。写不了时为 `None`，原因记进 `report`：索引读不出来只算语言这一项没做成，
/// 引导那一行照写。
async fn choose_language(
    inputs: &OptionsInputs<'_>,
    layout: &GameLayout,
    report: &mut OptionsReport,
) -> Option<String> {
    if !inputs.follow_system {
        report
            .notes
            .push("「游戏语言跟随系统语言」已在设置里关闭，游戏语言保持默认".to_owned());
        return None;
    }
    let Some(system) = inputs.system else {
        report
            .notes
            .push("无法读取系统语言，游戏语言保持默认".to_owned());
        return None;
    };
    let Some(id) = inputs.asset_index_id else {
        report
            .notes
            .push("此游戏版本没有资源索引，游戏语言保持默认".to_owned());
        return None;
    };
    let index = match read_asset_index(layout, id).await {
        Ok(index) => index,
        Err(err) => {
            report.failures.push(err);
            return None;
        }
    };
    match resolve_game_language(system, &index) {
        GameLanguage::Code(code) => Some(code),
        GameLanguage::GameDefault => None,
        GameLanguage::Unavailable => {
            report.notes.push(format!(
                "此游戏版本的资源索引中没有系统语言 {system}，游戏语言保持默认"
            ));
            None
        }
    }
}

/// 记账文件（见 [`FilledLines`]），放在工作目录的元数据目录下。
const FILLED_LINES_FILE: &str = "filled-options.json";

/// 记账的读改写排队：不隔离的实例共用一个工作目录，同时启动时不排队，后写的会盖掉先写的。
static FILLED_LINES_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 记账：启动器补进模组默认设置的行，按文件记。这几行按本机的系统语言与启动器设置补，却落在整合包自己的文件里，
/// 导出整合包时要去掉（见 [`without_lines`]），否则收到包的人会把它们当成作者选的。options.txt 不记：导出它
/// 本来就是把玩家自己的设置带走。
///
/// 放在工作目录的元数据目录下，与那几份文件同在一个工作目录：不隔离的实例工作目录是游戏目录，共用的是同一批
/// 模组默认设置，也就共用这一份记账。
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct FilledLines {
    /// [`MOD_DEFAULT_OPTIONS`] 里的相对路径到补上的整行（不含行尾），按补上的先后，同一行只记一次。
    pub(crate) files: BTreeMap<String, Vec<String>>,
}

impl FilledLines {
    /// 记在这份文件名下的行；`relative` 是工作目录下的正斜杠相对路径，不分大小写（Windows 上只差大小写的是同一个
    /// 文件）。不是模组的默认设置、或没记过时为 `None`。
    pub(crate) fn lines_for(&self, relative: &str) -> Option<&[String]> {
        let known = MOD_DEFAULT_OPTIONS
            .into_iter()
            .find(|path| path.eq_ignore_ascii_case(relative))?;
        self.files.get(known).map(Vec::as_slice)
    }
}

pub(crate) fn filled_lines_path(working_dir: &Path) -> PathBuf {
    working_dir.join(PETALFALL_META_DIR).join(FILLED_LINES_FILE)
}

/// 工作目录里的记账，没有记账文件时为空。读不懂照实报错，不当成没记过：当成没记过，补的行就随包带走了。
pub(crate) async fn read_filled_lines(working_dir: &Path) -> Result<FilledLines> {
    let path = filled_lines_path(working_dir);
    match read_optional(&path).await? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|source| CoreError::JsonFileInvalid { path, source }),
        None => Ok(FilledLines::default()),
    }
}

/// 把这次补进各份模组默认设置的行（`filled`：相对路径与补上的行）并进记账，已记的不重复记；没有新记的不写。
/// 读不懂的旧记账不覆盖：里面记着的行导出时还要靠它去掉。
pub(crate) async fn record_filled_lines(
    working_dir: &Path,
    filled: &[(&str, Vec<String>)],
) -> Result<()> {
    if filled.is_empty() {
        return Ok(());
    }
    let _turn = FILLED_LINES_LOCK.lock().await;
    let mut record = read_filled_lines(working_dir).await?;
    let mut changed = false;
    for (relative, lines) in filled {
        let recorded = record.files.entry((*relative).to_owned()).or_default();
        for line in lines {
            if !recorded.contains(line) {
                recorded.push(line.clone());
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&record).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(filled_lines_path(working_dir), &bytes).await?;
    Ok(())
}

/// 去掉记账里这份文件（`relative` 不分大小写）名下的行，没有记录时不写。整合包换掉这份模组默认设置之后，旧记录里的
/// 行已不是启动器补的：留着的话，导出与比对会把新文件里碰巧相同的作者的行当成补的去掉。读不懂的记账照实报错。
pub(crate) async fn forget_filled_lines(working_dir: &Path, relative: &str) -> Result<()> {
    let _turn = FILLED_LINES_LOCK.lock().await;
    let mut record = read_filled_lines(working_dir).await?;
    let before = record.files.len();
    record
        .files
        .retain(|recorded, _| !recorded.eq_ignore_ascii_case(relative));
    if record.files.len() == before {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&record).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(filled_lines_path(working_dir), &bytes).await?;
    Ok(())
}

/// 去掉 `lines` 里此刻仍原样是完整一行的那几行（连同行尾）后的内容，其余逐字节保留；一行都没去掉时返回 `None`。
///
/// 每条最多去掉一行：记账之后文件可能被人改过，记着的行不在了就不去，也不拿别的行顶替。补的行都追加在末尾，
/// 同样的一行有几处时去掉最后一处。行的切法与 [`first_line_len`] 一致。
pub(crate) fn without_lines(content: &[u8], lines: &[String]) -> Option<Vec<u8>> {
    let mut spans = Vec::new();
    let mut start = 0;
    while start < content.len() {
        let end = start + first_line_len(&content[start..]);
        spans.push(start..end);
        start = end;
    }
    let mut dropped = vec![false; spans.len()];
    for line in lines {
        let last = (0..spans.len())
            .rev()
            .find(|&at| !dropped[at] && line_text(&content[spans[at].clone()]) == line.as_bytes());
        if let Some(at) = last {
            dropped[at] = true;
        }
    }
    if !dropped.contains(&true) {
        return None;
    }
    let mut kept = Vec::with_capacity(content.len());
    for (span, dropped) in spans.into_iter().zip(dropped) {
        if !dropped {
            kept.extend_from_slice(&content[span]);
        }
    }
    Some(kept)
}

/// 一行去掉行尾后的内容。
fn line_text(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

#[cfg(test)]
mod tests;
