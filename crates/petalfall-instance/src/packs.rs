//! 实例页管理资源包与光影要读的东西：列表里每个包的图标（`pack.png`）与说明（`pack.mcmeta` 的 description），
//! 设置文件在不在，以及从本地添加时按内容认出是资源包还是光影。
//!
//! 只读。启停、排序与切换光影写游戏设置，见 [`crate::pack_settings`]。

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::content::{
    ResourcePackEntry, ShaderPackEntry, blocking, resource_packs_in, shader_packs_in,
};
use crate::error::{Error, Result};
use crate::pack_settings::{PackKind, has_settings};

/// 图标超过这个大小就不读：列表里只画 40px，几 MB 的图读进来既占内存又拖慢列表。
const MAX_ICON_BYTES: u64 = 1024 * 1024;
/// `pack.mcmeta` 超过这个大小就不读，正常的只有几百字节。
const MAX_META_BYTES: u64 = 64 * 1024;

/// 包里自带的说明与图标；没有或读不出的为 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackInfo {
    /// `pack.mcmeta` 里 `pack.description` 化成的纯文本：文本组件拼成一句，去掉 `§` 格式代码。
    pub description: Option<String>,
    /// `pack.png` 的字节。
    pub icon: Option<Vec<u8>>,
}

/// 列表里的一个资源包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedResourcePack {
    pub entry: ResourcePackEntry,
    pub info: PackInfo,
}

/// 列表里的一个光影包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedShaderPack {
    pub entry: ShaderPackEntry,
    pub info: PackInfo,
}

/// 实例工作目录里的资源包与光影包，按名称排序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancePacks {
    pub resource_packs: Vec<ListedResourcePack>,
    pub shader_packs: Vec<ListedShaderPack>,
    /// `options.txt` 在不在。游戏第一次运行才写出它，之前改不了资源包的启用列表。
    pub resource_settings: bool,
    /// Iris、Oculus、OptiFine 的光影设置有没有一份在。光影 Mod 第一次运行才写出它，之前切换不了光影。
    pub shader_settings: bool,
}

/// 读工作目录里的资源包与光影包，连同包信息。某个包的信息读不出（压缩包坏了、`pack.mcmeta` 不是 JSON）只让它没有
/// 图标与说明，不让整个列表失败：游戏同样照常列出这样的包。
pub async fn read_instance_packs(working_dir: &Path) -> Result<InstancePacks> {
    let dir = working_dir.to_path_buf();
    blocking(working_dir, move || read_packs(&dir)).await
}

fn read_packs(working_dir: &Path) -> Result<InstancePacks> {
    let resource_dir = working_dir.join("resourcepacks");
    let shader_dir = working_dir.join("shaderpacks");
    Ok(InstancePacks {
        resource_packs: resource_packs_in(working_dir)?
            .into_iter()
            .map(|entry| ListedResourcePack {
                info: info_of(&resource_dir.join(&entry.pack.file_name), entry.pack.is_dir),
                entry,
            })
            .collect(),
        shader_packs: shader_packs_in(working_dir)?
            .into_iter()
            .map(|entry| ListedShaderPack {
                info: info_of(&shader_dir.join(&entry.pack.file_name), entry.pack.is_dir),
                entry,
            })
            .collect(),
        resource_settings: has_settings(working_dir, PackKind::ResourcePack)?,
        shader_settings: has_settings(working_dir, PackKind::Shader)?,
    })
}

fn info_of(path: &Path, is_dir: bool) -> PackInfo {
    let read = if is_dir {
        dir_info(path)
    } else {
        zip_info(path)
    };
    match read {
        Ok(info) => info,
        Err(reason) => {
            tracing::warn!(path = %path.display(), %reason, "读取包里的图标与说明失败，列表里不显示它们");
            PackInfo::default()
        }
    }
}

fn dir_info(dir: &Path) -> std::result::Result<PackInfo, String> {
    let read = |name: &str, limit: u64| -> std::result::Result<Option<Vec<u8>>, String> {
        let path = dir.join(name);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("打开 {name} 失败：{err}")),
        };
        let len = file
            .metadata()
            .map_err(|err| format!("读取 {name} 失败：{err}"))?
            .len();
        if len > limit {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(len as usize);
        file.take(limit)
            .read_to_end(&mut bytes)
            .map_err(|err| format!("读取 {name} 失败：{err}"))?;
        Ok(Some(bytes))
    };
    Ok(PackInfo {
        description: read("pack.mcmeta", MAX_META_BYTES)?
            .as_deref()
            .and_then(description_of),
        icon: read("pack.png", MAX_ICON_BYTES)?,
    })
}

fn zip_info(path: &Path) -> std::result::Result<PackInfo, String> {
    let file = File::open(path).map_err(|err| format!("打开失败：{err}"))?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|err| format!("不是有效的压缩包：{err}"))?;
    let mut read = |name: &str, limit: u64| -> std::result::Result<Option<Vec<u8>>, String> {
        let Some(index) = archive.index_for_name(name) else {
            return Ok(None);
        };
        let entry = archive
            .by_index(index)
            .map_err(|err| format!("读取 {name} 失败：{err}"))?;
        if entry.size() > limit {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(|err| format!("解压 {name} 失败：{err}"))?;
        Ok(Some(bytes))
    };
    let meta = read("pack.mcmeta", MAX_META_BYTES)?;
    let icon = read("pack.png", MAX_ICON_BYTES)?;
    Ok(PackInfo {
        description: meta.as_deref().and_then(description_of),
        icon,
    })
}

/// `pack.mcmeta` 里的说明。不是 JSON 或没有这一项为 `None`：游戏遇到这样的包照样列出，只是没有说明。
fn description_of(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let meta: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let text = strip_formatting(&component_text(meta.get("pack")?.get("description")?));
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// 文本组件拼成纯文本：字符串原样，数组逐项拼接，对象取 `text`（翻译键取 `fallback`，没有就不写）再接 `extra`。
fn component_text(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(component_text).collect(),
        Value::Object(fields) => {
            let own = match (fields.get("text"), fields.get("fallback")) {
                (Some(Value::String(text)), _) => text.clone(),
                (_, Some(Value::String(fallback))) => fallback.clone(),
                _ => String::new(),
            };
            let extra: String = match fields.get("extra") {
                Some(Value::Array(items)) => items.iter().map(component_text).collect(),
                _ => String::new(),
            };
            own + &extra
        }
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
    }
}

/// 去掉 `§` 加一个字符的颜色与样式代码。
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

/// 一个本地文件或文件夹按内容认出来是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackContent {
    /// 根上有 `pack.mcmeta`，且有 `assets/`，或者也没有 `data/`。
    ResourcePack,
    /// 根上有 `shaders/`：Iris、Oculus 与 OptiFine 都按它认光影包。
    Shader,
    /// 根上有 `pack.mcmeta` 与 `data/`、没有 `assets/`：要放进存档的 `datapacks/`，不是资源包。
    DataPack,
    /// 根上有 `modrinth.index.json` 或 `manifest.json`、不是上面几种：整合包。
    Modpack,
    /// 都不是。
    Unknown,
    /// 不是能读的压缩包。
    Unreadable,
}

/// 按内容认出 `path`（`.zip` 文件或文件夹）是什么。只看根上的条目，与游戏和光影 Mod 读包的位置一致：多套了一层文件夹的
/// 包放进去游戏也不认，这里同样不认。
pub async fn identify_pack(path: &Path) -> Result<PackContent> {
    let owned = path.to_path_buf();
    blocking(path, move || identify(&owned)).await
}

fn identify(path: &Path) -> Result<PackContent> {
    let meta = std::fs::metadata(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.is_dir() {
        return identify_dir(path);
    }
    let file = File::open(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    match zip::ZipArchive::new(BufReader::new(file)) {
        Ok(archive) => Ok(classify_pack_entries(
            archive.file_names().map(|name| name.replace('\\', "/")),
        )),
        Err(err) => {
            tracing::info!(path = %path.display(), error = %err, "拖入或选择的文件不是能读的压缩包");
            Ok(PackContent::Unreadable)
        }
    }
}

fn identify_dir(dir: &Path) -> Result<PackContent> {
    let mut names = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|source| Error::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let file_type = entry.file_type().map_err(|source| Error::Io {
            path: entry.path(),
            source,
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // 与压缩包里的目录条目同一写法，交给同一套判断。
        names.push(if file_type.is_dir() {
            format!("{name}/")
        } else {
            name
        });
    }
    Ok(classify_pack_entries(names.into_iter()))
}

/// 按根上的条目名（以 `/` 分隔，目录以 `/` 结尾）认出包的种类，规则见 [`PackContent`]。名字区分大小写：游戏与光影 Mod
/// 从压缩包里按原样的名字取 `pack.mcmeta` 与 `shaders/`。
pub fn classify_pack_entries(names: impl Iterator<Item = String>) -> PackContent {
    let (mut meta, mut shaders, mut assets, mut data, mut modpack) =
        (false, false, false, false, false);
    for name in names {
        match name.as_str() {
            "pack.mcmeta" => meta = true,
            "modrinth.index.json" | "manifest.json" => modpack = true,
            other if other.starts_with("shaders/") => shaders = true,
            other if other.starts_with("assets/") => assets = true,
            other if other.starts_with("data/") => data = true,
            _ => {}
        }
    }
    if shaders {
        PackContent::Shader
    } else if meta && data && !assets {
        PackContent::DataPack
    } else if meta {
        PackContent::ResourcePack
    } else if modpack {
        PackContent::Modpack
    } else {
        PackContent::Unknown
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            if name.ends_with('/') {
                zip.add_directory(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
            } else {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(bytes).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    /// 压缩包与文件夹两种包都读出图标与说明：说明是文本组件时拼成一句、去掉格式代码；没有 pack.mcmeta、
    /// 压缩包坏了的照常列出，只是没有包信息；设置文件在不在分两种包各报一项。
    #[tokio::test]
    async fn packs_carry_icon_and_description() {
        let tmp = tempfile::tempdir().unwrap();
        let wd = tmp.path();
        zip_with(
            &wd.join("resourcepacks").join("Faithful.zip"),
            &[
                (
                    "pack.mcmeta",
                    r#"{"pack":{"pack_format":34,"description":[{"text":"§6Faithful "},{"text":"32x","extra":[" §lfor 1.21"]}]}}"#.as_bytes(),
                ),
                ("pack.png", b"\x89PNG icon"),
                ("assets/", b""),
            ],
        );
        write(
            &wd.join("resourcepacks")
                .join("樱花材质")
                .join("pack.mcmeta"),
            "\u{feff}{\"pack\":{\"description\":\"粉色的树叶\"}}".as_bytes(),
        );
        write(&wd.join("resourcepacks").join("broken.zip"), b"not a zip");
        write(
            &wd.join("shaderpacks")
                .join("BSL")
                .join("shaders")
                .join("final.fsh"),
            b"x",
        );
        write(
            &wd.join("options.txt"),
            b"resourcePacks:[\"vanilla\",\"file/Faithful.zip\"]\n",
        );

        let packs = read_instance_packs(wd).await.unwrap();
        let resource: Vec<_> = packs
            .resource_packs
            .iter()
            .map(|p| {
                (
                    p.entry.pack.file_name.as_str(),
                    p.entry.load_order,
                    p.info.description.as_deref(),
                    p.info.icon.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            resource,
            vec![
                (
                    "Faithful.zip",
                    Some(1),
                    Some("Faithful 32x for 1.21"),
                    Some(&b"\x89PNG icon"[..])
                ),
                ("broken.zip", None, None, None),
                ("樱花材质", None, Some("粉色的树叶"), None),
            ]
        );
        assert_eq!(packs.shader_packs.len(), 1);
        assert_eq!(packs.shader_packs[0].info, PackInfo::default());
        assert!(packs.resource_settings);
        assert!(!packs.shader_settings);

        write(&wd.join("optionsshaders.txt"), b"shaderPack=OFF\n");
        assert!(read_instance_packs(wd).await.unwrap().shader_settings);
    }

    /// 说明是翻译键时取 fallback，没有就当没有说明；不是 JSON 的 pack.mcmeta 同样没有说明。
    #[test]
    fn descriptions_from_odd_metadata() {
        assert_eq!(
            description_of(
                br#"{"pack":{"description":{"translate":"pack.x","fallback":"Mod resources"}}}"#
            ),
            Some("Mod resources".to_owned())
        );
        assert_eq!(
            description_of(br#"{"pack":{"description":{"translate":"pack.x"}}}"#),
            None
        );
        assert_eq!(
            description_of(r#"{"pack":{"description":"  §r  "}}"#.as_bytes()),
            None
        );
        assert_eq!(description_of(b"pack_format=3"), None);
    }

    /// 只看根上的条目：shaders/ 是光影；pack.mcmeta 加 assets/ 或什么都没有是资源包，只有 data/ 的是数据包；
    /// 只有整合包清单的是整合包；多套一层文件夹的、坏掉的压缩包认不出。
    #[tokio::test]
    async fn identifies_packs_by_their_root_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| tmp.path().join(name);
        zip_with(
            &at("res.zip"),
            &[("pack.mcmeta", b"{}"), ("assets/minecraft/x.png", b"x")],
        );
        zip_with(
            &at("both.zip"),
            &[("pack.mcmeta", b"{}"), ("assets/", b""), ("data/", b"")],
        );
        zip_with(&at("bare.zip"), &[("pack.mcmeta", b"{}")]);
        zip_with(&at("shader.zip"), &[("shaders/composite.fsh", b"x")]);
        zip_with(
            &at("datapack.zip"),
            &[
                ("pack.mcmeta", b"{}"),
                ("data/ns/function/a.mcfunction", b"x"),
            ],
        );
        zip_with(
            &at("modpack.zip"),
            &[("manifest.json", b"{}"), ("overrides/config/a.toml", b"x")],
        );
        zip_with(
            &at("nested.zip"),
            &[("Pack/pack.mcmeta", b"{}"), ("Pack/assets/", b"")],
        );
        write(&at("broken.zip"), b"PK but not really");
        write(&at("Folder Shader").join("shaders").join("final.fsh"), b"x");
        write(&at("Folder Pack").join("pack.mcmeta"), b"{}");

        for (name, expected) in [
            ("res.zip", PackContent::ResourcePack),
            ("both.zip", PackContent::ResourcePack),
            ("bare.zip", PackContent::ResourcePack),
            ("shader.zip", PackContent::Shader),
            ("datapack.zip", PackContent::DataPack),
            ("modpack.zip", PackContent::Modpack),
            ("nested.zip", PackContent::Unknown),
            ("broken.zip", PackContent::Unreadable),
            ("Folder Shader", PackContent::Shader),
            ("Folder Pack", PackContent::ResourcePack),
        ] {
            assert_eq!(identify_pack(&at(name)).await.unwrap(), expected, "{name}");
        }
        assert!(matches!(
            identify_pack(&at("missing.zip")).await.unwrap_err(),
            Error::Io { .. }
        ));
    }
}
