//! 游戏设置里启用着的资源包与光影：读出设置指着哪些文件，换版本时把指着旧文件的那一项改指新文件，实例页上启停、
//! 排序资源包与切换光影时整项改写。
//!
//! 资源包记在 `options.txt` 的 `resourcePacks`（启用列表，先加载的在前）与 `incompatibleResourcePacks`（玩家确认过
//! 「为别的游戏版本制作」仍要用的）；光影由 Iris、Oculus 与 OptiFine 各记各的，三份里指着旧文件的都改。数据包的启用状态
//! 记在存档的 level.dat 里，见 [`crate::data_packs`]。
//!
//! 这些文件由游戏自己读写，运行中的游戏会按内存里的状态重写它们，改动只在游戏没开着时才留得住，由调用方保证。
//! 一律按字节改：老版本的游戏按系统代码页写 `options.txt`，整份读成字符串再写回会毁掉别的内容。写进去的名字只用 ASCII
//! （`\uXXXX`），与文件原来是什么编码无关。

use std::fmt::Write as _;
use std::path::Path;

use crate::content::{
    PACK_FILE_PREFIX, active_shader, blocking, is_pack, read_dir_entries, unescape_property,
};
use crate::error::{Error, Result};

/// 启用状态记在设置文件里的两种包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackKind {
    ResourcePack,
    Shader,
}

const ENABLED_PACKS: &[u8] = b"resourcePacks:";
const ACCEPTED_INCOMPATIBLE_PACKS: &[u8] = b"incompatibleResourcePacks:";

/// 1.13 起启用列表里一定有的内置包：列表里有它而没有带前缀的本地包时，仍按新写法写前缀。
const VANILLA_PACK: &str = "vanilla";

const IRIS_SETTINGS: [&str; 2] = ["config/iris.properties", "config/oculus.properties"];
const OPTIFINE_SETTINGS: &str = "optionsshaders.txt";

impl PackKind {
    /// 记着这种包的设置文件，相对工作目录。
    fn settings_files(self) -> &'static [&'static str] {
        match self {
            Self::ResourcePack => &["options.txt"],
            Self::Shader => &[IRIS_SETTINGS[0], IRIS_SETTINGS[1], OPTIFINE_SETTINGS],
        }
    }

    /// 一份设置文件里指着的包文件名。
    fn selected_in(self, bytes: &[u8]) -> Vec<String> {
        match self {
            Self::ResourcePack => lines(bytes)
                .filter_map(|(line, _)| line.strip_prefix(ENABLED_PACKS))
                .flat_map(list_items)
                .filter_map(|item| pack_id(item).map(|id| file_name_of(&id).to_owned()))
                .collect(),
            Self::Shader => lines(bytes)
                .filter_map(|(line, _)| shader_pack(line).map(|(_, name)| name))
                .collect(),
        }
    }

    /// 把一份设置文件里指着 `from` 的改指 `to`；没有要改的返回 `None`。
    fn reselected(self, bytes: &[u8], from: &[String], to: &str) -> Option<Vec<u8>> {
        let mut written = Vec::with_capacity(bytes.len());
        let mut changed = false;
        for (line, ending) in lines(bytes) {
            let replaced = match self {
                Self::ResourcePack => [ENABLED_PACKS, ACCEPTED_INCOMPATIBLE_PACKS]
                    .into_iter()
                    .find_map(|key| {
                        let list = reselected_list(line.strip_prefix(key)?, from, to)?;
                        Some([key, &list].concat())
                    }),
                Self::Shader => shader_pack(line)
                    .filter(|(_, name)| from.contains(name))
                    .map(|(at, _)| [&line[..at], property_value(to).as_bytes()].concat()),
            };
            changed |= replaced.is_some();
            written.extend_from_slice(replaced.as_deref().unwrap_or(line));
            written.extend_from_slice(ending);
        }
        changed.then_some(written)
    }
}

/// 设置文件里指着的包文件名，含已经不在盘上的；设置文件不存在即没有。光影只看指着谁，不看光影开关。
pub async fn selected_packs(working_dir: &Path, kind: PackKind) -> Result<Vec<String>> {
    let mut selected = Vec::new();
    for relative in kind.settings_files() {
        if let Some(bytes) = read_optional(&working_dir.join(relative)).await? {
            selected.extend(kind.selected_in(&bytes));
        }
    }
    Ok(selected)
}

/// 把设置里指着 `from` 中任一个的项改指 `to`，其余内容逐字节保留；没有指着它们的文件不写。
///
/// 启用列表里 `to` 落在旧文件原来的位置，加载顺序不变；`from` 有几个都启用着时落在最靠后（游戏里最优先）的那个上，
/// 其余的去掉。没启用的不会因此启用。
pub async fn reselect_packs(
    working_dir: &Path,
    kind: PackKind,
    from: &[String],
    to: &str,
) -> Result<()> {
    // 新旧同名的那一项本来就指着新文件。
    let from: Vec<String> = from.iter().filter(|name| *name != to).cloned().collect();
    if from.is_empty() {
        return Ok(());
    }
    for relative in kind.settings_files() {
        let path = working_dir.join(relative);
        let Some(bytes) = read_optional(&path).await? else {
            continue;
        };
        if let Some(written) = kind.reselected(&bytes, &from, to) {
            petalfall_base::fs::atomic_write(&path, &written).await?;
            tracing::info!(path = %path.display(), ?from, to, "游戏设置改指新版本的文件");
        }
    }
    Ok(())
}

/// 这个包此刻在不在用：资源包看启用列表，光影看是不是当前光影（口径同 [`crate::read_instance_content`]）。
pub async fn is_pack_active(working_dir: &Path, kind: PackKind, file_name: &str) -> Result<bool> {
    match kind {
        PackKind::ResourcePack => Ok(selected_packs(working_dir, kind)
            .await?
            .iter()
            .any(|name| name == file_name)),
        PackKind::Shader => {
            let dir = working_dir.to_path_buf();
            let active = blocking(working_dir, move || active_shader(&dir)).await?;
            Ok(active.as_deref() == Some(file_name))
        }
    }
}

/// 这种包的设置文件有没有一份在。游戏与光影 Mod 第一次运行才写出它们。
pub(crate) fn has_settings(working_dir: &Path, kind: PackKind) -> Result<bool> {
    for relative in kind.settings_files() {
        let path = working_dir.join(relative);
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => return Ok(true),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(Error::Io { path, source }),
        }
    }
    Ok(false)
}

/// 资源包的启用列表整份换成 `enabled`（本地包的文件名，按游戏的加载顺序：先加载的在前，在游戏里排在最下面）。
/// `options.txt` 不在时什么都不写、返回 `false`：游戏还没运行过，这时新建一份会让整合包里默认设置模组要铺的那份不再生效。
///
/// 列表里不是本地文件的包（`vanilla`、加载器自带的 `fabric`、`mod_resources` 等）保持原样：排在第一个本地包之前的仍在最前，
/// 其后的接在启用的本地包后面。资源包列表不列出的本地包（经符号链接或目录联接放进来的）界面上启停不到，`enabled` 里不会有它，
/// 同样保持原样。启用的包同时写进 `incompatibleResourcePacks`：游戏读设置时会去掉为别的游戏版本制作、又不在
/// 这一项里的包，写进去与玩家在游戏里确认「仍要使用」相同；与当前版本相容的包，游戏读到时自己从这一项里去掉。
pub async fn set_enabled_resource_packs(working_dir: &Path, enabled: &[String]) -> Result<bool> {
    let path = working_dir.join(PackKind::ResourcePack.settings_files()[0]);
    let Some(bytes) = read_optional(&path).await? else {
        return Ok(false);
    };
    let packs_dir = working_dir.join("resourcepacks");
    let unlisted = blocking(working_dir, move || unlisted_in(&packs_dir)).await?;
    let written = with_enabled_packs(&bytes, enabled, &unlisted);
    if written != bytes {
        petalfall_base::fs::atomic_write(&path, &written).await?;
        tracing::info!(path = %path.display(), ?enabled, "改写资源包的启用列表");
    }
    Ok(true)
}

/// 选用光影 `to`；`None` 为关闭光影。只改已经在的设置文件，一份都不在时什么都不写、返回 `false`。
///
/// Iris 与 Oculus 记两项：`shaderPack` 与开关 `enableShaders`。选用时两项都写；关闭时只把开关置为 `false`，选过的光影留着，
/// 与它们自己的界面一致。OptiFine 只有 `shaderPack`，关闭时写 `OFF`。缺的项补在文件末尾。
pub async fn select_shader(working_dir: &Path, to: Option<&str>) -> Result<bool> {
    let mut found = false;
    for relative in PackKind::Shader.settings_files() {
        let path = working_dir.join(relative);
        let Some(bytes) = read_optional(&path).await? else {
            continue;
        };
        found = true;
        let written = if *relative == OPTIFINE_SETTINGS {
            let value = to.map_or_else(|| "OFF".to_owned(), property_value);
            with_property(&bytes, "shaderPack", &value)
        } else {
            let toggled = with_property(
                &bytes,
                "enableShaders",
                if to.is_some() { "true" } else { "false" },
            );
            match to {
                Some(name) => with_property(&toggled, "shaderPack", &property_value(name)),
                None => toggled,
            }
        };
        if written != bytes {
            petalfall_base::fs::atomic_write(&path, &written).await?;
            tracing::info!(path = %path.display(), ?to, "改写光影设置");
        }
    }
    Ok(found)
}

/// 文件里用的换行：有一处 `\r\n` 就按它，否则 `\n`。
fn line_ending(bytes: &[u8]) -> &'static [u8] {
    if bytes.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    }
}

/// 把 `line` 接到文件末尾，原文最后一行没有换行时先补上。
fn appended(mut bytes: Vec<u8>, line: &[u8], ending: &[u8]) -> Vec<u8> {
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        bytes.extend_from_slice(ending);
    }
    bytes.extend_from_slice(line);
    bytes.extend_from_slice(ending);
    bytes
}

/// properties 文件里 `key=` 的各行换成 `value`（已转义），键与等号的原文保留；没有这一行就补在末尾。
fn with_property(bytes: &[u8], key: &str, value: &str) -> Vec<u8> {
    let mut written = Vec::with_capacity(bytes.len() + value.len());
    let mut found = false;
    for (line, ending) in lines(bytes) {
        match line.iter().position(|byte| *byte == b'=') {
            Some(equals) if line[..equals].trim_ascii() == key.as_bytes() => {
                found = true;
                written.extend_from_slice(&line[..=equals]);
                written.extend_from_slice(value.as_bytes());
            }
            _ => written.extend_from_slice(line),
        }
        written.extend_from_slice(ending);
    }
    if found {
        written
    } else {
        appended(
            written,
            format!("{key}={value}").as_bytes(),
            line_ending(bytes),
        )
    }
}

/// `options.txt` 的启用列表与「仍要使用」列表按 [`set_enabled_resource_packs`] 的规则换成 `enabled`。`unlisted` 是资源包
/// 文件夹里资源包列表不列出的名字，见 [`unlisted_in`]。
fn with_enabled_packs(bytes: &[u8], enabled: &[String], unlisted: &[String]) -> Vec<u8> {
    let current: Vec<&[u8]> = lines(bytes)
        .find_map(|(line, _)| line.strip_prefix(ENABLED_PACKS))
        .map(list_items)
        .unwrap_or_default();
    let ids: Vec<Option<String>> = current.iter().map(|item| pack_id(item)).collect();
    // 1.12.2 及更早只写文件名、没有内置包；列表是空的或还没有这一行时同样不写前缀，新版本的游戏读到不带前缀的文件名也认。
    let prefixed = ids
        .iter()
        .flatten()
        .any(|id| id.starts_with(PACK_FILE_PREFIX) || id == VANILLA_PACK);
    let is_local = |id: &Option<String>| {
        id.as_deref()
            .is_some_and(|id| !prefixed || id.starts_with(PACK_FILE_PREFIX))
    };
    // 由 `enabled` 整份决定的本地包；列表不列出的，界面发回的 `enabled` 里本来就不会有。
    let is_managed = |id: &Option<String>| {
        is_local(id)
            && id
                .as_deref()
                .is_some_and(|id| !unlisted.iter().any(|name| name == file_name_of(id)))
    };
    let prefix = if prefixed { PACK_FILE_PREFIX } else { "" };
    let quoted: Vec<String> = enabled
        .iter()
        .map(|name| json_string(&format!("{prefix}{name}")))
        .collect();
    let first_managed = ids.iter().position(is_managed).unwrap_or(ids.len());
    let kept = |at: usize| !is_managed(&ids[at]);
    let below: Vec<&[u8]> = (0..first_managed)
        .filter(|at| kept(*at))
        .map(|at| current[at])
        .collect();
    let above: Vec<&[u8]> = (first_managed..ids.len())
        .filter(|at| kept(*at))
        .map(|at| current[at])
        .collect();
    let enabled_list = list_of(
        below
            .into_iter()
            .chain(quoted.iter().map(String::as_bytes))
            .chain(above),
    );

    let accepted_kept = lines(bytes)
        .find_map(|(line, _)| line.strip_prefix(ACCEPTED_INCOMPATIBLE_PACKS))
        .map(list_items)
        .unwrap_or_default()
        .into_iter()
        .filter(|item| !is_managed(&pack_id(item)))
        .collect::<Vec<_>>();
    let accepted_list = list_of(
        accepted_kept
            .into_iter()
            .chain(quoted.iter().map(String::as_bytes)),
    );

    let mut written = Vec::with_capacity(bytes.len() + enabled_list.len());
    let (mut has_enabled, mut has_accepted) = (false, false);
    for (line, ending) in lines(bytes) {
        if line.starts_with(ENABLED_PACKS) {
            has_enabled = true;
            written.extend_from_slice(&[ENABLED_PACKS, &enabled_list].concat());
        } else if line.starts_with(ACCEPTED_INCOMPATIBLE_PACKS) {
            has_accepted = true;
            written.extend_from_slice(&[ACCEPTED_INCOMPATIBLE_PACKS, &accepted_list].concat());
        } else {
            written.extend_from_slice(line);
        }
        written.extend_from_slice(ending);
    }
    let ending = line_ending(bytes);
    if !has_enabled {
        written = appended(written, &[ENABLED_PACKS, &enabled_list].concat(), ending);
    }
    if !has_accepted {
        written = appended(
            written,
            &[ACCEPTED_INCOMPATIBLE_PACKS, &accepted_list].concat(),
            ending,
        );
    }
    written
}

/// 各项原文（含引号）接成 JSON 数组。
fn list_of<'a>(items: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
    let items: Vec<&[u8]> = items.collect();
    [b"[", items.join(&b',').as_slice(), b"]"].concat()
}

/// 资源包文件夹 `dir` 里在、却按 [`is_pack`] 不算包的各项名字：资源包列表不列它们，经符号链接或目录联接放进来的包就在
/// 其中。文件夹不在即没有。
fn unlisted_in(dir: &Path) -> Result<Vec<String>> {
    let Some(entries) = read_dir_entries(dir)? else {
        return Ok(Vec::new());
    };
    let mut unlisted = Vec::new();
    for entry in entries {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        match entry.file_type() {
            Ok(file_type) if !is_pack(&file_name, file_type) => unlisted.push(file_name),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(Error::Io {
                    path: entry.path(),
                    source,
                });
            }
        }
    }
    Ok(unlisted)
}

async fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// 逐行给出内容与行尾，两者接起来就是原文。
pub fn lines(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    bytes.split_inclusive(|byte| *byte == b'\n').map(|line| {
        let content = line.strip_suffix(b"\n").unwrap_or(line);
        let content = content.strip_suffix(b"\r").unwrap_or(content);
        line.split_at(content.len())
    })
}

/// JSON 字符串数组里各项的原文（含引号）。不整行解析：列表里别的包名按系统代码页写着中文时，整行不是合法的 UTF-8，
/// 要找的那一项照样认得出。
fn list_items(list: &[u8]) -> Vec<&[u8]> {
    let mut items = Vec::new();
    let mut at = 0;
    while let Some(start) = list[at..].iter().position(|byte| *byte == b'"') {
        let start = at + start;
        let mut end = start + 1;
        while end < list.len() && list[end] != b'"' {
            end += if list[end] == b'\\' { 2 } else { 1 };
        }
        if end >= list.len() {
            break;
        }
        items.push(&list[start..=end]);
        at = end + 1;
    }
    items
}

/// 一项解出来的包 id；不是合法 JSON 字符串的认不出。
fn pack_id(item: &[u8]) -> Option<String> {
    serde_json::from_slice(item).ok()
}

/// 包 id 里的文件名：1.13 起本地资源包带 `file/` 前缀，更早只写文件名。
fn file_name_of(id: &str) -> &str {
    id.strip_prefix(PACK_FILE_PREFIX).unwrap_or(id)
}

/// 启用列表（方括号在内）里指着 `from` 的项换成 `to`；没有这样的项返回 `None`。
fn reselected_list(list: &[u8], from: &[String], to: &str) -> Option<Vec<u8>> {
    let items = list_items(list);
    let ids: Vec<Option<String>> = items.iter().map(|item| pack_id(item)).collect();
    let is_old = |id: &Option<String>| {
        id.as_deref()
            .is_some_and(|id| from.iter().any(|old| old == file_name_of(id)))
    };
    let slot = ids.iter().rposition(is_old)?;
    let prefix = match &ids[slot] {
        Some(id) if id.starts_with(PACK_FILE_PREFIX) => PACK_FILE_PREFIX,
        _ => "",
    };
    let id = format!("{prefix}{to}");
    let listed = ids.iter().any(|known| known.as_deref() == Some(&id));
    let quoted = json_string(&id);
    let kept: Vec<&[u8]> = items
        .iter()
        .enumerate()
        .filter_map(|(at, item)| {
            if !is_old(&ids[at]) {
                Some(*item)
            } else {
                (at == slot && !listed).then_some(quoted.as_bytes())
            }
        })
        .collect();
    Some([b"[", kept.join(&b',').as_slice(), b"]"].concat())
}

/// 光影设置里 `shaderPack=` 这一行：值从第几个字节开始，与解出来的文件名。别的行返回 `None`。
fn shader_pack(line: &[u8]) -> Option<(usize, String)> {
    let equals = line.iter().position(|byte| *byte == b'=')?;
    if line[..equals].trim_ascii() != b"shaderPack" {
        return None;
    }
    let value = String::from_utf8_lossy(&line[equals + 1..]);
    Some((equals + 1, unescape_property(value.trim())))
}

/// 只用 ASCII 写出的 JSON 字符串。
fn json_string(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            ' '..='~' => out.push(c),
            _ => push_unicode_escapes(&mut out, c),
        }
    }
    out.push('"');
    out
}

/// 只用 ASCII 写出的 properties 值，转义与 Java 的 `Properties.store` 一致。
fn property_value(text: &str) -> String {
    let mut out = String::new();
    for (at, c) in text.chars().enumerate() {
        match c {
            ' ' if at == 0 => out.push_str("\\ "),
            '\\' | '=' | ':' | '#' | '!' => out.extend(['\\', c]),
            ' '..='~' => out.push(c),
            _ => push_unicode_escapes(&mut out, c),
        }
    }
    out
}

fn push_unicode_escapes(out: &mut String, c: char) {
    for unit in c.encode_utf16(&mut [0; 2]) {
        write!(out, "\\u{unit:04x}").expect("写进 String 不会失败");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn reselected(kind: PackKind, text: &str, from: &[&str], to: &str) -> Option<String> {
        kind.reselected(text.as_bytes(), &names(from), to)
            .map(|bytes| String::from_utf8(bytes).unwrap())
    }

    /// 启用列表与「仍要用不兼容的包」两行都换，位置不变；别的行、行尾与列表里别的项逐字节保留。
    #[test]
    fn enabled_resource_pack_keeps_its_place() {
        let options = "version:3955\r\nresourcePacks:[\"vanilla\",\"file/Old 1.0.zip\",\"file/Top\\u0027s.zip\"]\r\nincompatibleResourcePacks:[\"file/Old 1.0.zip\"]\r\nlang:zh_cn\r\n";
        assert_eq!(
            reselected(
                PackKind::ResourcePack,
                options,
                &["Old 1.0.zip"],
                "New 2.0.zip"
            )
            .unwrap(),
            "version:3955\r\nresourcePacks:[\"vanilla\",\"file/New 2.0.zip\",\"file/Top\\u0027s.zip\"]\r\nincompatibleResourcePacks:[\"file/New 2.0.zip\"]\r\nlang:zh_cn\r\n"
        );
        assert_eq!(
            PackKind::ResourcePack.selected_in(options.as_bytes()),
            names(&["vanilla", "Old 1.0.zip", "Top's.zip"])
        );
    }

    /// 1.12.2 及更早的列表只写文件名，换上的也不带前缀。
    #[test]
    fn old_format_list_stays_without_the_prefix() {
        assert_eq!(
            reselected(
                PackKind::ResourcePack,
                "resourcePacks:[\"a.zip\",\"b.zip\"]\n",
                &["a.zip"],
                "c.zip"
            )
            .unwrap(),
            "resourcePacks:[\"c.zip\",\"b.zip\"]\n"
        );
    }

    /// 没启用的不动文件，也就不会替玩家启用。
    #[test]
    fn a_pack_that_is_not_enabled_stays_that_way() {
        let options =
            "resourcePacks:[\"vanilla\",\"file/Other.zip\"]\nincompatibleResourcePacks:[]\n";
        assert_eq!(
            reselected(PackKind::ResourcePack, options, &["Old.zip"], "New.zip"),
            None
        );
        assert_eq!(
            reselected(
                PackKind::ResourcePack,
                "lang:zh_cn\n",
                &["Old.zip"],
                "New.zip"
            ),
            None
        );
    }

    /// 几个旧版本都启用着时留最优先的那个位置；新文件已经在列表里时只去掉旧的，不写成两份。
    #[test]
    fn several_enabled_versions_collapse_into_one() {
        assert_eq!(
            reselected(
                PackKind::ResourcePack,
                "resourcePacks:[\"file/1.zip\",\"file/x.zip\",\"file/2.zip\"]",
                &["2.zip", "1.zip"],
                "3.zip"
            )
            .unwrap(),
            "resourcePacks:[\"file/x.zip\",\"file/3.zip\"]"
        );
        assert_eq!(
            reselected(
                PackKind::ResourcePack,
                "resourcePacks:[\"file/3.zip\",\"file/x.zip\",\"file/2.zip\"]",
                &["2.zip"],
                "3.zip"
            )
            .unwrap(),
            "resourcePacks:[\"file/3.zip\",\"file/x.zip\"]"
        );
    }

    /// 列表里别的包名按 GBK 写着中文：要换的那一项照样认得出，那一段字节原样留着；换上的中文名写成 ASCII 转义。
    #[test]
    fn other_encodings_survive_untouched() {
        let gbk: &[u8] = b"\xb2\xc4\xd6\xca";
        let options = [b"resourcePacks:[\"", gbk, b".zip\",\"old.zip\"]\r\n"].concat();
        let written = PackKind::ResourcePack
            .reselected(&options, &names(&["old.zip"]), "新.zip")
            .unwrap();
        assert_eq!(
            written,
            [b"resourcePacks:[\"", gbk, b".zip\",\"\\u65b0.zip\"]\r\n"].concat()
        );
        assert_eq!(
            PackKind::ResourcePack.selected_in(&written),
            names(&["新.zip"])
        );
    }

    /// 光影的设置按 Java properties 读写：旧值带转义也认得出，新值的特殊字符与非 ASCII 字符写成转义，读回来是原名。
    #[test]
    fn shader_setting_round_trips_java_escapes() {
        let settings = "#Iris\nenableShaders=false\nshaderPack=BSL_v8\\u0020\\:old.zip\n";
        let written = reselected(
            PackKind::Shader,
            settings,
            &["BSL_v8 :old.zip"],
            "光影 #2=x.zip",
        )
        .unwrap();
        assert_eq!(
            written,
            "#Iris\nenableShaders=false\nshaderPack=\\u5149\\u5f71 \\#2\\=x.zip\n"
        );
        assert_eq!(
            PackKind::Shader.selected_in(written.as_bytes()),
            names(&["光影 #2=x.zip"])
        );
        assert_eq!(
            reselected(PackKind::Shader, settings, &["别的.zip"], "x.zip"),
            None
        );
    }

    /// 新旧同名时设置本来就指着新文件，不改写，更不能把这一项去掉。
    #[tokio::test]
    async fn a_same_named_replacement_leaves_the_settings_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let options = tmp.path().join("options.txt");
        let text = "resourcePacks:[\"vanilla\",\"file/same.zip\"]\n";
        std::fs::write(&options, text).unwrap();
        reselect_packs(
            tmp.path(),
            PackKind::ResourcePack,
            &names(&["same.zip"]),
            "same.zip",
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read_to_string(&options).unwrap(), text);
        assert!(
            is_pack_active(tmp.path(), PackKind::ResourcePack, "same.zip")
                .await
                .unwrap()
        );
    }

    fn enabled(text: &str, list: &[&str]) -> String {
        String::from_utf8(with_enabled_packs(text.as_bytes(), &names(list), &[])).unwrap()
    }

    /// 启用列表整份换掉：内置包留在原处，第一个本地包之前的仍在最前、之后的接在后面；「仍要使用」列表只留内置包，
    /// 再记上全部启用的包；别的行、行尾逐字节保留，中文名写成 ASCII 转义。
    #[test]
    fn enabled_list_is_rewritten_around_builtin_packs() {
        let options = "version:3955\r\nresourcePacks:[\"vanilla\",\"fabric\",\"file/A.zip\",\"programmer_art\",\"file/B.zip\"]\r\nincompatibleResourcePacks:[\"file/A.zip\",\"high_contrast\"]\r\nlang:zh_cn\r\n";
        assert_eq!(
            enabled(options, &["B.zip", "新.zip"]),
            "version:3955\r\nresourcePacks:[\"vanilla\",\"fabric\",\"file/B.zip\",\"file/\\u65b0.zip\",\"programmer_art\"]\r\nincompatibleResourcePacks:[\"high_contrast\",\"file/B.zip\",\"file/\\u65b0.zip\"]\r\nlang:zh_cn\r\n"
        );
        assert_eq!(
            enabled(options, &[]),
            "version:3955\r\nresourcePacks:[\"vanilla\",\"fabric\",\"programmer_art\"]\r\nincompatibleResourcePacks:[\"high_contrast\"]\r\nlang:zh_cn\r\n"
        );
        // 只有内置包时仍是新写法，启用的接在最上面。
        assert_eq!(
            enabled("resourcePacks:[\"vanilla\"]\n", &["A.zip"]),
            "resourcePacks:[\"vanilla\",\"file/A.zip\"]\nincompatibleResourcePacks:[\"file/A.zip\"]\n"
        );
    }

    /// 1.12.2 及更早只写文件名，换上的也不带前缀；还没有这两行时补在末尾，原文最后一行没有换行先补上。
    #[test]
    fn legacy_or_missing_lists_are_written_without_the_prefix() {
        assert_eq!(
            enabled(
                "resourcePacks:[\"a.zip\"]\nincompatibleResourcePacks:[]\n",
                &["b.zip", "a.zip"]
            ),
            "resourcePacks:[\"b.zip\",\"a.zip\"]\nincompatibleResourcePacks:[\"b.zip\",\"a.zip\"]\n"
        );
        assert_eq!(
            enabled("lang:zh_cn", &["X.zip"]),
            "lang:zh_cn\nresourcePacks:[\"X.zip\"]\nincompatibleResourcePacks:[\"X.zip\"]\n"
        );
    }

    /// 写进去的顺序读回来就是加载顺序；options.txt 不在时不新建，报没有写。
    #[tokio::test]
    async fn enabled_packs_read_back_in_their_order() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for name in ["A.zip", "B.zip", "C.zip"] {
            std::fs::create_dir_all(dir.join("resourcepacks")).unwrap();
            std::fs::write(dir.join("resourcepacks").join(name), b"PK").unwrap();
        }
        assert!(
            !set_enabled_resource_packs(dir, &names(&["A.zip"]))
                .await
                .unwrap()
        );
        assert!(!dir.join("options.txt").exists());

        std::fs::write(
            dir.join("options.txt"),
            "resourcePacks:[\"vanilla\",\"file/A.zip\"]\n",
        )
        .unwrap();
        assert!(
            set_enabled_resource_packs(dir, &names(&["C.zip", "A.zip"]))
                .await
                .unwrap()
        );
        let content = crate::read_instance_content(dir).await.unwrap();
        let order: Vec<(&str, Option<u32>)> = content
            .resource_packs
            .iter()
            .map(|p| (p.pack.file_name.as_str(), p.load_order))
            .collect();
        assert_eq!(
            order,
            vec![("A.zip", Some(2)), ("B.zip", None), ("C.zip", Some(1))]
        );
    }

    /// 经目录联接（别的系统上是符号链接）放进 resourcepacks 的包不在资源包列表里，启停别的包时它在启用列表与「仍要使用」
    /// 列表里都留在原处；已经不在盘上的照旧去掉。
    #[tokio::test]
    async fn linked_packs_stay_enabled_when_others_change() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let packs = dir.join("resourcepacks");
        let target = dir.join("outside").join("Linked");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join("A.zip"), b"PK").unwrap();
        std::fs::write(packs.join("B.zip"), b"PK").unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(packs.join("Linked"))
                .arg(&target)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, packs.join("Linked")).unwrap();
        std::fs::write(
            dir.join("options.txt"),
            "resourcePacks:[\"vanilla\",\"file/Linked\",\"file/A.zip\",\"file/Gone.zip\"]\nincompatibleResourcePacks:[\"file/Linked\"]\n",
        )
        .unwrap();

        assert!(
            set_enabled_resource_packs(dir, &names(&["A.zip", "B.zip"]))
                .await
                .unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("options.txt")).unwrap(),
            "resourcePacks:[\"vanilla\",\"file/Linked\",\"file/A.zip\",\"file/B.zip\"]\nincompatibleResourcePacks:[\"file/Linked\",\"file/A.zip\",\"file/B.zip\"]\n"
        );
    }

    /// 选用光影写进在的每一份设置：Iris 两项都写、缺的补在末尾，OptiFine 写文件名；关闭时 Iris 只关开关，OptiFine 写 OFF。
    /// 一份设置都没有时不新建，报没有写。
    #[tokio::test]
    async fn selecting_a_shader_writes_every_settings_file_present() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(!select_shader(dir, Some("x.zip")).await.unwrap());
        assert!(!dir.join("config").exists());

        std::fs::create_dir(dir.join("config")).unwrap();
        let iris = dir.join("config/iris.properties");
        let optifine = dir.join("optionsshaders.txt");
        std::fs::write(&iris, "#Iris\r\nenableShaders=false\r\n").unwrap();
        std::fs::write(&optifine, "shaderPack=OFF\nantialiasingLevel=0\n").unwrap();

        assert!(select_shader(dir, Some("光影 #2.zip")).await.unwrap());
        assert_eq!(
            std::fs::read_to_string(&iris).unwrap(),
            "#Iris\r\nenableShaders=true\r\nshaderPack=\\u5149\\u5f71 \\#2.zip\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(&optifine).unwrap(),
            "shaderPack=\\u5149\\u5f71 \\#2.zip\nantialiasingLevel=0\n"
        );
        assert!(
            is_pack_active(dir, PackKind::Shader, "光影 #2.zip")
                .await
                .unwrap()
        );

        assert!(select_shader(dir, None).await.unwrap());
        assert_eq!(
            std::fs::read_to_string(&iris).unwrap(),
            "#Iris\r\nenableShaders=false\r\nshaderPack=\\u5149\\u5f71 \\#2.zip\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(&optifine).unwrap(),
            "shaderPack=OFF\nantialiasingLevel=0\n"
        );
        assert!(
            !is_pack_active(dir, PackKind::Shader, "光影 #2.zip")
                .await
                .unwrap()
        );
        assert!(!dir.join("config/oculus.properties").exists());
    }

    /// 三份光影设置里指着旧文件的都改，指着别的、不存在的不动；改完在不在用按 Iris 优先判。
    #[tokio::test]
    async fn every_shader_setting_that_points_at_the_old_file_moves() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir(dir.join("config")).unwrap();
        let iris = dir.join("config/iris.properties");
        let optifine = dir.join("optionsshaders.txt");
        std::fs::write(&iris, "enableShaders=true\nshaderPack=old.zip\n").unwrap();
        std::fs::write(&optifine, "shaderPack=other.zip\r\n").unwrap();

        assert_eq!(
            selected_packs(dir, PackKind::Shader).await.unwrap(),
            names(&["old.zip", "other.zip"])
        );
        reselect_packs(dir, PackKind::Shader, &names(&["old.zip"]), "new.zip")
            .await
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(&iris).unwrap(),
            "enableShaders=true\nshaderPack=new.zip\n"
        );
        assert_eq!(
            std::fs::read_to_string(&optifine).unwrap(),
            "shaderPack=other.zip\r\n"
        );
        assert!(!dir.join("config/oculus.properties").exists());
        assert!(
            is_pack_active(dir, PackKind::Shader, "new.zip")
                .await
                .unwrap()
        );
        assert!(
            !is_pack_active(dir, PackKind::Shader, "other.zip")
                .await
                .unwrap()
        );
    }
}
