//! 游戏设置里启用着的资源包与光影：读出设置指着哪些文件，换版本时把指着旧文件的那一项改指新文件。
//!
//! 资源包记在 `options.txt` 的 `resourcePacks`（启用列表，先加载的在前）与 `incompatibleResourcePacks`（玩家确认过
//! 「为别的游戏版本制作」仍要用的）；光影由 Iris、Oculus 与 OptiFine 各记各的，三份里指着旧文件的都改。数据包的启用状态
//! 记在存档的 level.dat 里，不在这里：游戏打开存档时自动启用新出现的数据包，去掉已经不在的。
//!
//! 这些文件由游戏自己读写，运行中的游戏会按内存里的状态重写它们，改动只在游戏没开着时才留得住，由调用方保证。
//! 一律按字节改：老版本的游戏按系统代码页写 `options.txt`，整份读成字符串再写回会毁掉别的内容。写进去的名字只用 ASCII
//! （`\uXXXX`），与文件原来是什么编码无关。

use std::fmt::Write as _;
use std::path::Path;

use crate::content::{PACK_FILE_PREFIX, active_shader, blocking, unescape_property};
use crate::error::{Error, Result};

/// 启用状态记在设置文件里的两种包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackKind {
    ResourcePack,
    Shader,
}

const ENABLED_PACKS: &[u8] = b"resourcePacks:";
const ACCEPTED_INCOMPATIBLE_PACKS: &[u8] = b"incompatibleResourcePacks:";

impl PackKind {
    /// 记着这种包的设置文件，相对工作目录。
    fn settings_files(self) -> &'static [&'static str] {
        match self {
            Self::ResourcePack => &["options.txt"],
            Self::Shader => &[
                "config/iris.properties",
                "config/oculus.properties",
                "optionsshaders.txt",
            ],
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
fn lines(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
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
