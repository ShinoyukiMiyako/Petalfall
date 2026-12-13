//! 存档里的数据包：列出 `datapacks` 文件夹里的包，读写 `level.dat` 的 `Data.DataPacks`（停用、启用一个包，换版本时把旧文件的
//! 位置让给新文件）。
//!
//! 记的是包 id，`datapacks` 文件夹里的写作 `file/<文件名>`，模组与游戏自带的另有各自的写法，一律原样留着。启用列表先加载的
//! 在前、越靠后越优先。游戏打开存档时，停用列表里没有的包一律启用（新出现的排到最后），已经不在的包去掉，所以「停用」只看
//! 停用列表，装进来、移走文件都不用改这里。
//!
//! 只换掉这两个列表的字节，其余内容逐字节保留：level.dat 里有地形生成设置、玩家数据与各个模组自己写的东西，不认识的标签不能
//! 丢。开着的存档随时会被游戏按内存里的状态重写，改动只在游戏没开着时才留得住，由调用方保证。

use std::io::{Read, Write as _};
use std::ops::Range;
use std::path::Path;

use crate::content::{PACK_FILE_PREFIX, blocking, footprint, is_pack, millis, read_dir_entries};
use crate::error::{Error, Result};
use crate::level::{
    LevelDatError, Reader, TAG_COMPOUND, TAG_END, TAG_LIST, TAG_STRING, inflate_level_dat,
};

/// 包里的 `pack.png` 超过这么大就不给：界面只把它画成几十像素的缩略图，整份经 IPC 传过去不划算。常见的图标只有几 KB 到几十 KB。
pub const MAX_ICON_BYTES: u64 = 256 * 1024;

/// `pack.mcmeta` 超过这么大就当读不懂：正常的只有几百字节，不为一份畸形的文件读进几十 MB。
const MAX_META_BYTES: u64 = 64 * 1024;

/// 一个存档里的数据包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldDataPacks {
    /// level.dat 里记着启用状态。没记着的存档没被 1.13 及以后的版本打开过，进入时全部启用，这时停用不了。
    pub recorded: bool,
    /// 按文件名排序。
    pub packs: Vec<DataPackEntry>,
}

/// `datapacks` 文件夹里的一个数据包：`.zip` 文件或文件夹，与游戏认包的口径相同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPackEntry {
    pub file_name: String,
    pub is_dir: bool,
    /// 文件大小；文件夹为其内总字节数。
    pub size_bytes: u64,
    pub modified_at: Option<u64>,
    /// 进入存档时会不会加载。
    pub enabled: bool,
    pub meta: PackMeta,
    /// 包里的 `pack.png`；没有、超过 [`MAX_ICON_BYTES`] 或读不出来时为 `None`。
    pub icon_png: Option<Vec<u8>>,
}

/// 包里 `pack.mcmeta` 的读取情况。游戏不加载缺它或读不懂它的包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackMeta {
    /// 说明已去掉格式代码、拼成纯文本；作者没写时为 `None`。
    Read {
        description: Option<String>,
    },
    Missing,
    /// 附原因。
    Unreadable(String),
}

/// 列出存档 `world_dir` 里的数据包；没有 `datapacks` 文件夹即没有。
pub async fn list_data_packs(world_dir: &Path) -> Result<WorldDataPacks> {
    let selection = read_data_pack_selection(world_dir).await?;
    let dir = world_dir.join("datapacks");
    let recorded = selection.is_some();
    let scanned = dir.clone();
    let packs = blocking(&dir, move || scan_data_packs(&scanned, selection.as_ref())).await?;
    Ok(WorldDataPacks { recorded, packs })
}

fn scan_data_packs(
    dir: &Path,
    selection: Option<&DataPackSelection>,
) -> Result<Vec<DataPackEntry>> {
    let Some(entries) = read_dir_entries(dir)? else {
        return Ok(Vec::new());
    };
    let mut packs = Vec::new();
    for entry in entries {
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(Error::Io { path, source }),
        };
        // 包 id 要写进 level.dat、文件名要交给界面再传回来，转不成 UTF-8 的名字两头都用不了。
        let Ok(file_name) = entry.file_name().into_string() else {
            tracing::warn!(path = %path.display(), "数据包的文件名不是合法的 Unicode，不列出");
            continue;
        };
        if !is_pack(&file_name, meta.file_type()) {
            continue;
        }
        let (size_bytes, contents) = if meta.is_dir() {
            (footprint(&path)?.0, folder_contents(&path))
        } else {
            (meta.len(), zip_contents(&path))
        };
        packs.push(DataPackEntry {
            enabled: selection.is_none_or(|selection| selection.is_enabled(&file_name)),
            file_name,
            is_dir: meta.is_dir(),
            size_bytes,
            modified_at: millis(meta.modified()),
            meta: contents.meta,
            icon_png: contents.icon,
        });
    }
    packs.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok(packs)
}

/// 包根上的 `pack.mcmeta` 与 `pack.png`。
struct Contents {
    meta: PackMeta,
    icon: Option<Vec<u8>>,
}

/// 读一个包里的文件，最多 `limit` 字节。
enum Limited {
    Absent,
    TooLarge,
    Bytes(Vec<u8>),
}

fn read_limited(reader: impl Read, limit: u64) -> std::io::Result<Limited> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(if bytes.len() as u64 > limit {
        Limited::TooLarge
    } else {
        Limited::Bytes(bytes)
    })
}

fn folder_contents(dir: &Path) -> Contents {
    let read = |name: &str, limit: u64| match std::fs::File::open(dir.join(name)) {
        Ok(file) => read_limited(file, limit),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Limited::Absent),
        Err(err) => Err(err),
    };
    Contents {
        meta: meta_of(read("pack.mcmeta", MAX_META_BYTES)),
        icon: icon_of(dir, read("pack.png", MAX_ICON_BYTES)),
    }
}

fn zip_contents(path: &Path) -> Contents {
    let opened = std::fs::File::open(path)
        .map_err(|err| err.to_string())
        .and_then(|file| zip::ZipArchive::new(file).map_err(|err| err.to_string()));
    let mut archive = match opened {
        Ok(archive) => archive,
        Err(reason) => {
            return Contents {
                meta: PackMeta::Unreadable(reason),
                icon: None,
            };
        }
    };
    let mut read = |name: &str, limit: u64| match archive.by_name(name) {
        Ok(entry) => read_limited(entry, limit),
        Err(zip::result::ZipError::FileNotFound) => Ok(Limited::Absent),
        Err(err) => Err(std::io::Error::other(err)),
    };
    let meta = meta_of(read("pack.mcmeta", MAX_META_BYTES));
    let icon = icon_of(path, read("pack.png", MAX_ICON_BYTES));
    Contents { meta, icon }
}

fn meta_of(read: std::io::Result<Limited>) -> PackMeta {
    match read {
        Ok(Limited::Bytes(bytes)) => parse_pack_meta(&bytes),
        Ok(Limited::Absent) => PackMeta::Missing,
        Ok(Limited::TooLarge) => {
            PackMeta::Unreadable(format!("pack.mcmeta 超过 {} KB", MAX_META_BYTES / 1024))
        }
        Err(err) => PackMeta::Unreadable(err.to_string()),
    }
}

/// 图标读不出来不影响包本身，界面画回落图形；读失败记一笔。
fn icon_of(pack: &Path, read: std::io::Result<Limited>) -> Option<Vec<u8>> {
    match read {
        Ok(Limited::Bytes(bytes)) => Some(bytes),
        Ok(Limited::Absent | Limited::TooLarge) => None,
        Err(err) => {
            tracing::warn!(pack = %pack.display(), error = %err, "数据包的 pack.png 读取失败");
            None
        }
    }
}

/// `pack.mcmeta` 里的说明。说明是游戏的文本组件：字符串，带 `text`、`extra` 的对象，或它们的数组；拼成纯文本，去掉 `§`
/// 格式代码。
fn parse_pack_meta(bytes: &[u8]) -> PackMeta {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(err) => return PackMeta::Unreadable(err.to_string()),
    };
    let Some(pack) = value.get("pack").filter(|pack| pack.is_object()) else {
        return PackMeta::Unreadable("缺少 pack 字段".to_owned());
    };
    let description = pack.get("description").and_then(|component| {
        let mut text = String::new();
        plain_text(component, &mut text);
        let text = strip_formatting(&text);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    });
    PackMeta::Read { description }
}

fn plain_text(component: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match component {
        Value::String(text) => out.push_str(text),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Array(parts) => parts.iter().for_each(|part| plain_text(part, out)),
        Value::Object(fields) => {
            // 翻译键在数据包里没有对应的译文，游戏显示 fallback，没有时显示键本身。
            let own = fields
                .get("text")
                .or_else(|| fields.get("fallback"))
                .or_else(|| fields.get("translate"));
            if let Some(own) = own {
                plain_text(own, out);
            }
            if let Some(extra) = fields.get("extra") {
                plain_text(extra, out);
            }
        }
        Value::Null => {}
    }
}

/// 去掉 `§` 与紧跟的格式字符。
fn strip_formatting(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// 存档记着的数据包，各项是包 id。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DataPackSelection {
    /// 先加载的在前。
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

impl DataPackSelection {
    /// `datapacks` 文件夹里的 `file_name` 进入存档时会不会加载。
    pub fn is_enabled(&self, file_name: &str) -> bool {
        !self.disabled.contains(&pack_id(file_name))
    }

    fn set_enabled(&mut self, file_name: &str, enabled: bool) -> bool {
        if self.is_enabled(file_name) == enabled {
            return false;
        }
        let id = pack_id(file_name);
        if enabled {
            self.disabled.retain(|known| *known != id);
            self.enabled.push(id);
        } else {
            self.enabled.retain(|known| *known != id);
            self.disabled.push(id);
        }
        true
    }

    /// `from` 的几项换成 `to`：有启用着的，`to` 落在其中最靠后的那个的位置上；都停用着的，`to` 也停用。
    fn reselect(&mut self, from: &[String], to: &str) -> bool {
        let from: Vec<String> = from.iter().map(|name| pack_id(name)).collect();
        let to = pack_id(to);
        let list = if self.enabled.iter().any(|id| from.contains(id)) {
            &mut self.enabled
        } else {
            &mut self.disabled
        };
        let Some(slot) = list.iter().rposition(|id| from.contains(id)) else {
            return false;
        };
        list[slot] = to.clone();
        for list in [&mut self.enabled, &mut self.disabled] {
            list.retain(|id| *id == to || !from.contains(id));
        }
        true
    }
}

fn pack_id(file_name: &str) -> String {
    format!("{PACK_FILE_PREFIX}{file_name}")
}

/// 存档记着的数据包；没有 level.dat，或存档没被 1.13 及以后的版本打开过（那之前没有数据包）时为 `None`。
pub async fn read_data_pack_selection(world_dir: &Path) -> Result<Option<DataPackSelection>> {
    let path = world_dir.join("level.dat");
    let Some(bytes) = read_optional(&path).await? else {
        return Ok(None);
    };
    let located = inflate_level_dat(&bytes)
        .and_then(|raw| locate(&raw))
        .map_err(|err| unreadable(&path, err))?;
    Ok(located.map(|located| located.selection))
}

/// 启用或停用 `datapacks` 文件夹里的 `file_name`；本来就是这个状态时不写文件。
pub async fn set_data_pack_enabled(world_dir: &Path, file_name: &str, enabled: bool) -> Result<()> {
    let path = world_dir.join("level.dat");
    let recorded = match read_optional(&path).await? {
        Some(bytes) => edit(&path, &bytes, |selection| {
            selection.set_enabled(file_name, enabled)
        })?,
        None => Edited::Unrecorded,
    };
    match recorded {
        Edited::Unrecorded => Err(unreadable(
            &path,
            LevelDatError("没有记录数据包的启用状态".into()),
        )),
        Edited::Unchanged => Ok(()),
        Edited::Changed(bytes) => write(&path, &bytes).await,
    }
}

/// 换版本：记着 `from` 的改记 `to`，加载顺序与停用状态不变。一个都没记着时不写文件，游戏打开存档时自己认新文件。
pub async fn reselect_data_packs(world_dir: &Path, from: &[String], to: &str) -> Result<()> {
    let path = world_dir.join("level.dat");
    let Some(bytes) = read_optional(&path).await? else {
        return Ok(());
    };
    match edit(&path, &bytes, |selection| selection.reselect(from, to))? {
        Edited::Changed(bytes) => write(&path, &bytes).await,
        Edited::Unrecorded | Edited::Unchanged => Ok(()),
    }
}

enum Edited {
    /// 存档里没有这份记录。
    Unrecorded,
    Unchanged,
    /// 改好、压好的整份 level.dat。
    Changed(Vec<u8>),
}

fn edit(
    path: &Path,
    bytes: &[u8],
    change: impl FnOnce(&mut DataPackSelection) -> bool,
) -> Result<Edited> {
    let raw = inflate_level_dat(bytes).map_err(|err| unreadable(path, err))?;
    let Some(mut located) = locate(&raw).map_err(|err| unreadable(path, err))? else {
        return Ok(Edited::Unrecorded);
    };
    if !change(&mut located.selection) {
        return Ok(Edited::Unchanged);
    }
    let mut lists = [
        (located.enabled, &located.selection.enabled),
        (located.disabled, &located.selection.disabled),
    ];
    lists.sort_by_key(|(at, _)| at.start);
    let mut written = Vec::with_capacity(raw.len());
    let mut done = 0;
    for (at, ids) in lists {
        written.extend_from_slice(&raw[done..at.start]);
        push_string_list(&mut written, ids);
        done = at.end;
    }
    written.extend_from_slice(&raw[done..]);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let packed = gzip.write_all(&written).and_then(|()| gzip.finish());
    packed.map(Edited::Changed).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// 解压后的 level.dat 里的两个列表，与各自的负载（元素类型起）占的字节。
struct Located {
    selection: DataPackSelection,
    enabled: Range<usize>,
    disabled: Range<usize>,
}

fn locate(raw: &[u8]) -> std::result::Result<Option<Located>, LevelDatError> {
    let mut found = None;
    Reader::open(raw)?.compound(0, |r, tag, name| {
        if tag != TAG_COMPOUND || name != "Data" {
            return Ok(false);
        }
        r.compound(1, |r, tag, name| {
            if tag != TAG_COMPOUND || name != "DataPacks" {
                return Ok(false);
            }
            let (mut enabled, mut disabled) = (None, None);
            r.compound(2, |r, tag, name| {
                let list = match name {
                    "Enabled" if tag == TAG_LIST => &mut enabled,
                    "Disabled" if tag == TAG_LIST => &mut disabled,
                    _ => return Ok(false),
                };
                let start = r.position();
                let ids = r.string_list()?;
                *list = Some((ids, start..r.position()));
                Ok(true)
            })?;
            let (Some((enabled, enabled_at)), Some((disabled, disabled_at))) = (enabled, disabled)
            else {
                return Err(LevelDatError("DataPacks 缺少 Enabled 或 Disabled".into()));
            };
            found = Some(Located {
                selection: DataPackSelection { enabled, disabled },
                enabled: enabled_at,
                disabled: disabled_at,
            });
            Ok(true)
        })?;
        Ok(true)
    })?;
    Ok(found)
}

/// 字符串列表的负载。空列表的元素类型写 End，与游戏自己写的一致。
fn push_string_list(out: &mut Vec<u8>, items: &[String]) {
    out.push(if items.is_empty() {
        TAG_END
    } else {
        TAG_STRING
    });
    let count = i32::try_from(items.len()).expect("数据包的个数装得进 i32");
    out.extend(count.to_be_bytes());
    for item in items {
        let encoded = modified_utf8(item);
        let len = u16::try_from(encoded.len()).expect("包 id 不超过 NBT 字符串的长度上限");
        out.extend(len.to_be_bytes());
        out.extend(encoded);
    }
}

/// Java 的修改版 UTF-8，规则见 [`crate::level`] 的解码。
pub(crate) fn modified_utf8(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for unit in text.encode_utf16() {
        let low = |shift: u16| 0x80 | (unit >> shift & 0x3F) as u8;
        match unit {
            0x01..=0x7F => out.push(unit as u8),
            0..=0x7FF => out.extend([0xC0 | (unit >> 6) as u8, low(0)]),
            _ => out.extend([0xE0 | (unit >> 12) as u8, low(6), low(0)]),
        }
    }
    out
}

fn unreadable(path: &Path, err: LevelDatError) -> Error {
    Error::LevelDat {
        path: path.to_path_buf(),
        reason: err.0,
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

async fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    petalfall_base::fs::atomic_write(path, bytes).await?;
    tracing::info!(path = %path.display(), "改写了存档里数据包的启用状态");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::parse_level_dat;
    use crate::level::tests::NbtWriter;

    /// 一份带数据包记录的 level.dat，记录前后都有别的标签。
    fn level_with(enabled: &[&str], disabled: &[&str]) -> NbtWriter {
        let mut w = NbtWriter::default();
        w.open("")
            .open("Data")
            .string("LevelName", "甲".as_bytes())
            .list_of_compounds("Players", 2)
            .open("DataPacks")
            .string_list("Enabled", enabled)
            .byte("别家写的", 7)
            .string_list("Disabled", disabled)
            .close()
            .long_array("Seeds", &[1, 2, 3])
            .close()
            .open("fml")
            .string("version", b"1")
            .close()
            .close();
        w
    }

    async fn world(level: &NbtWriter) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        tokio::fs::write(dir.path().join("level.dat"), level.gzip())
            .await
            .unwrap();
        dir
    }

    async fn raw_level(world_dir: &Path) -> Vec<u8> {
        inflate_level_dat(&tokio::fs::read(world_dir.join("level.dat")).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn disabling_and_enabling_only_rewrites_the_two_lists() {
        // 名字含补充平面字符：写回去要按修改版 UTF-8 编码，游戏才对得上文件名。
        let name = "地形\u{1F338}.zip";
        let id = format!("file/{name}");
        let dir = world(&level_with(&["vanilla", &id, "fabric"], &["bundle"])).await;

        set_data_pack_enabled(dir.path(), name, false)
            .await
            .unwrap();
        assert_eq!(
            raw_level(dir.path()).await,
            level_with(&["vanilla", "fabric"], &["bundle", &id]).0,
            "其余标签逐字节不变"
        );
        let selection = read_data_pack_selection(dir.path()).await.unwrap().unwrap();
        assert!(!selection.is_enabled(name));
        assert!(selection.is_enabled("没记过的.zip"), "新放进来的包自动启用");

        set_data_pack_enabled(dir.path(), name, true).await.unwrap();
        assert_eq!(
            raw_level(dir.path()).await,
            level_with(&["vanilla", "fabric", &id], &["bundle"]).0,
            "重新启用的排到最后，与游戏认新包时一致"
        );
        let summary =
            parse_level_dat(&tokio::fs::read(dir.path().join("level.dat")).await.unwrap()).unwrap();
        assert_eq!(summary.name.as_deref(), Some("甲"));
    }

    #[tokio::test]
    async fn a_list_that_becomes_empty_is_written_like_the_game_does() {
        let dir = world(&level_with(&["vanilla"], &["file/a.zip"])).await;
        set_data_pack_enabled(dir.path(), "a.zip", true)
            .await
            .unwrap();
        assert_eq!(
            raw_level(dir.path()).await,
            level_with(&["vanilla", "file/a.zip"], &[]).0
        );
    }

    #[tokio::test]
    async fn updating_keeps_the_place_and_the_disabled_state() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (enabled, disabled, expected) in [
            (
                // 几个旧版本都启用着：落在最靠后的那个上。
                vec!["vanilla", "file/v1.zip", "file/b.zip", "file/v2.zip", "c"],
                vec![],
                (vec!["vanilla", "file/b.zip", "file/v3.zip", "c"], vec![]),
            ),
            (
                vec!["vanilla"],
                vec!["file/v2.zip", "bundle"],
                (vec!["vanilla"], vec!["file/v3.zip", "bundle"]),
            ),
            (
                // 一个启用一个停用：玩家在用这个包，换了版本照样启用。
                vec!["file/v2.zip", "vanilla"],
                vec!["file/v1.zip"],
                (vec!["file/v3.zip", "vanilla"], vec![]),
            ),
        ] {
            let dir = world(&level_with(&enabled, &disabled)).await;
            reselect_data_packs(dir.path(), &names(&["v1.zip", "v2.zip"]), "v3.zip")
                .await
                .unwrap();
            let selection = read_data_pack_selection(dir.path()).await.unwrap().unwrap();
            assert_eq!(
                (selection.enabled, selection.disabled),
                (names(&expected.0), names(&expected.1))
            );
        }
    }

    #[tokio::test]
    async fn worlds_without_a_record_are_left_alone() {
        let mut old = NbtWriter::default();
        old.open("").open("Data").int("GameType", 0).close().close();
        let dir = world(&old).await;
        let before = tokio::fs::read(dir.path().join("level.dat")).await.unwrap();
        assert_eq!(read_data_pack_selection(dir.path()).await.unwrap(), None);
        reselect_data_packs(dir.path(), &["a.zip".to_owned()], "b.zip")
            .await
            .unwrap();
        assert!(matches!(
            set_data_pack_enabled(dir.path(), "a.zip", false)
                .await
                .unwrap_err(),
            Error::LevelDat { .. }
        ));
        assert_eq!(
            tokio::fs::read(dir.path().join("level.dat")).await.unwrap(),
            before
        );

        let empty = tempfile::tempdir().unwrap();
        assert_eq!(read_data_pack_selection(empty.path()).await.unwrap(), None);
    }

    fn zip_with(path: &Path, files: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, bytes) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[tokio::test]
    async fn packs_are_listed_with_what_the_game_reads_from_them() {
        let dir = world(&level_with(&["vanilla", "file/甲.zip"], &["file/乙.zip"])).await;
        let packs = dir.path().join("datapacks");
        std::fs::create_dir_all(packs.join("丙/data")).unwrap();
        let description = r#"{"pack":{"pack_format":48,"description":[{"text":"§6地形","bold":true},{"translate":"pack.key","fallback":" 生成"},{"text":"","extra":["\n第二行"]}]}}"#;
        zip_with(
            &packs.join("甲.zip"),
            &[
                ("pack.mcmeta", description.as_bytes()),
                ("pack.png", b"\x89PNG icon"),
            ],
        );
        zip_with(
            &packs.join("乙.zip"),
            &[
                (
                    "pack.mcmeta",
                    "\u{feff}{\"pack\":{\"description\":\"\"}}".as_bytes(),
                ),
                ("pack.png", &vec![0; MAX_ICON_BYTES as usize + 1]),
            ],
        );
        std::fs::write(
            packs.join("丙/pack.mcmeta"),
            br#"{"pack":{"description":"folder"}}"#,
        )
        .unwrap();
        std::fs::write(packs.join("丙/pack.png"), b"png").unwrap();
        zip_with(&packs.join("没有说明.zip"), &[("data/x.json", b"{}")]);
        std::fs::write(packs.join("坏的.zip"), b"not a zip").unwrap();
        std::fs::write(packs.join("说明.txt"), b"readme").unwrap();

        let listed = list_data_packs(dir.path()).await.unwrap();
        assert!(listed.recorded);
        let seen: Vec<_> = listed
            .packs
            .iter()
            .map(|p| {
                (
                    p.file_name.as_str(),
                    p.is_dir,
                    p.enabled,
                    &p.meta,
                    p.icon_png.as_deref(),
                )
            })
            .collect();
        let read = |text: Option<&str>| PackMeta::Read {
            description: text.map(str::to_owned),
        };
        assert_eq!(
            seen,
            [
                ("丙", true, true, &read(Some("folder")), Some(&b"png"[..])),
                ("乙.zip", false, false, &read(None), None),
                ("坏的.zip", false, true, &listed.packs[2].meta, None),
                ("没有说明.zip", false, true, &PackMeta::Missing, None),
                (
                    "甲.zip",
                    false,
                    true,
                    &read(Some("地形 生成\n第二行")),
                    Some(&b"\x89PNG icon"[..])
                ),
            ]
        );
        assert!(matches!(&listed.packs[2].meta, PackMeta::Unreadable(_)));
        assert_eq!(listed.packs[0].size_bytes, 36);

        let unopened = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(unopened.path().join("datapacks/丁")).unwrap();
        let listed = list_data_packs(unopened.path()).await.unwrap();
        assert!(!listed.recorded, "没有 level.dat 的存档不记启用状态");
        assert!(listed.packs[0].enabled, "进入时全部启用");
    }

    #[tokio::test]
    async fn a_damaged_level_dat_is_reported_and_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("level.dat");
        tokio::fs::write(&path, b"garbage").await.unwrap();
        for err in [
            read_data_pack_selection(dir.path()).await.unwrap_err(),
            set_data_pack_enabled(dir.path(), "a.zip", false)
                .await
                .unwrap_err(),
            reselect_data_packs(dir.path(), &["a.zip".to_owned()], "b.zip")
                .await
                .unwrap_err(),
        ] {
            assert!(
                matches!(&err, Error::LevelDat { path: at, reason } if *at == path && reason.contains("gzip")),
                "{err:?}"
            );
        }
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"garbage");
    }
}
