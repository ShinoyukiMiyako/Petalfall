//! 玩家拖进窗口、或在导入整合包时选到的本地压缩包装的是什么：整合包、存档、资源包、光影、数据包，或者都不是。
//! 界面据此决定交给哪一处（导入整合包、导入存档、添加资源包与光影、添加数据包）。只读条目表，必要时读一份清单，
//! 不解压任何文件。
//!
//! 先后次序：
//!
//! 1. 整合包，按 [`petalfall_modpack::identify`] 的认法（根目录与下一层文件夹里的各家清单）。整合包的覆盖文件里
//!    可能带着存档、资源包，所以排在最前。
//! 2. 存档：包里任何一层有 `level.dat`（不分大小写），与导入存档找存档同一口径（[`is_level_dat_entry`]）。
//!    存档自己有 `data/` 与 `datapacks/`，排在包之前才不会被认成数据包。
//! 3. 资源包、光影、数据包：先按游戏的要求看根上（[`classify_pack_entries`]，区分大小写）；根上没有，再看下一层的
//!    各个文件夹，这时不分大小写。下一层认出来的包游戏不认，不能原样放进去，结果里带上它所在的文件夹名，界面据此
//!    说明要先解压。
//! 4. 都不是。打不开的（不是 zip、已损坏）单列，界面说得出是读不了，而不是认不出。

use std::collections::HashSet;
use std::path::Path;

use petalfall_instance::{PackContent, classify_pack_entries, is_level_dat_entry};
use petalfall_modpack::archive::PackZip;
use petalfall_modpack::{ArchiveKind, Error as ModpackError};

use crate::error::Result;

/// 本地压缩包按内容认出来的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFileKind {
    Modpack,
    World,
    ResourcePack,
    Shader,
    DataPack,
    /// 打开得了，但都不是上面几种。
    Unknown,
    /// 不是能读的压缩包：不是 zip、已损坏，或用了不支持的压缩方式。
    Unreadable,
}

/// [`identify_local_file`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFile {
    pub kind: LocalFileKind,
    /// 资源包、光影或数据包不在压缩包根上、而在下一层的这个文件夹里：游戏只认根上的，这样的包要先解压。在根上，或是
    /// 别的种类时为 `None`。
    pub folder: Option<String>,
}

impl LocalFile {
    fn of(kind: LocalFileKind) -> Self {
        Self { kind, folder: None }
    }
}

/// 认出 `path` 这个压缩包装的是什么，规则见模块说明。文件打不开（不存在、没有权限）时报错；不是 zip 或已损坏时
/// 不报错，种类为 [`LocalFileKind::Unreadable`]。
pub async fn identify_local_file(path: &Path) -> Result<LocalFile> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || identify(&path)).await?
}

fn identify(path: &Path) -> Result<LocalFile> {
    let mut zip = match PackZip::open(path) {
        Ok(zip) => zip,
        Err(err) if is_unreadable(&err) => {
            tracing::info!(path = %path.display(), error = %err, "拖入或选择的文件不是能读的压缩包");
            return Ok(LocalFile::of(LocalFileKind::Unreadable));
        }
        Err(err) => return Err(err.into()),
    };
    match zip.identify() {
        Ok(ArchiveKind::Unknown) => {}
        Ok(_) => return Ok(LocalFile::of(LocalFileKind::Modpack)),
        Err(err) if is_unreadable(&err) => {
            tracing::info!(path = %path.display(), error = %err, "压缩包里的整合包清单读不出来");
            return Ok(LocalFile::of(LocalFileKind::Unreadable));
        }
        // 只有根上或下一层有 manifest.json 才会去读它：读出来不成形也是整合包，原因由导入整合包那一步报。
        Err(ModpackError::ManifestInvalid { .. }) => {
            return Ok(LocalFile::of(LocalFileKind::Modpack));
        }
        Err(err) => return Err(err.into()),
    }
    let names: Vec<String> = zip
        .entries()
        .iter()
        .map(|meta| meta.name.replace('\\', "/"))
        .collect();
    Ok(classify(&names))
}

fn is_unreadable(err: &ModpackError) -> bool {
    matches!(
        err,
        ModpackError::Corrupt { .. } | ModpackError::UnsupportedCompression { .. }
    )
}

fn classify(names: &[String]) -> LocalFile {
    if names.iter().any(|name| is_level_dat_entry(name)) {
        return LocalFile::of(LocalFileKind::World);
    }
    if let Some(kind) = pack_kind(classify_pack_entries(names.iter().cloned())) {
        return LocalFile::of(kind);
    }
    let mut seen = HashSet::new();
    for name in names {
        let Some((folder, _)) = name.split_once('/') else {
            continue;
        };
        if folder.is_empty() || !seen.insert(folder) {
            continue;
        }
        let prefix = format!("{folder}/");
        let inner = names
            .iter()
            .filter_map(|name| name.strip_prefix(&prefix))
            .map(str::to_ascii_lowercase);
        if let Some(kind) = pack_kind(classify_pack_entries(inner)) {
            return LocalFile {
                kind,
                folder: Some(folder.to_owned()),
            };
        }
    }
    LocalFile::of(LocalFileKind::Unknown)
}

/// 包的种类；整合包清单（`manifest.json` 一类）已由整合包的认法看过，这里认出的不算。
fn pack_kind(content: PackContent) -> Option<LocalFileKind> {
    match content {
        PackContent::ResourcePack => Some(LocalFileKind::ResourcePack),
        PackContent::Shader => Some(LocalFileKind::Shader),
        PackContent::DataPack => Some(LocalFileKind::DataPack),
        PackContent::Modpack | PackContent::Unknown | PackContent::Unreadable => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn zip_with(path: &Path, entries: &[&str]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for name in entries {
            let options = zip::write::SimpleFileOptions::default();
            if name.ends_with('/') {
                zip.add_directory(*name, options).unwrap();
            } else {
                zip.start_file(*name, options).unwrap();
                zip.write_all(b"{}").unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn at(kind: LocalFileKind, folder: Option<&str>) -> LocalFile {
        LocalFile {
            kind,
            folder: folder.map(str::to_owned),
        }
    }

    /// 各种压缩包按模块说明的先后认：整合包排在带着存档的覆盖文件之前，存档排在它自己的 data/ 之前；包在根上的
    /// 区分大小写，在下一层文件夹里的不分大小写并带上文件夹名；都不是与读不了分开报，文件不在时报错。
    #[tokio::test]
    async fn archives_are_told_apart_by_their_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let cases: &[(&str, &[&str], LocalFile)] = &[
            (
                "modpack.zip",
                &[
                    "modrinth.index.json",
                    "overrides/saves/Sky/level.dat",
                    "overrides/resourcepacks/a.zip",
                ],
                at(LocalFileKind::Modpack, None),
            ),
            (
                "nested-modpack.zip",
                &["Pack/manifest.json", "Pack/overrides/mods/a.jar"],
                at(LocalFileKind::Modpack, None),
            ),
            (
                "world.zip",
                &["level.dat", "region/r.0.0.mca", "data/raids.dat"],
                at(LocalFileKind::World, None),
            ),
            (
                "map.zip",
                &["地图/Sky/LEVEL.DAT", "地图/Sky/datapacks/x/pack.mcmeta"],
                at(LocalFileKind::World, None),
            ),
            (
                "res.zip",
                &["pack.mcmeta", "assets/minecraft/x.png"],
                at(LocalFileKind::ResourcePack, None),
            ),
            (
                "shader.zip",
                &["shaders/composite.fsh"],
                at(LocalFileKind::Shader, None),
            ),
            (
                "datapack.zip",
                &["pack.mcmeta", "data/ns/function/a.mcfunction"],
                at(LocalFileKind::DataPack, None),
            ),
            (
                "wrapped-res.zip",
                &[
                    "__MACOSX/Faithful/._pack.mcmeta",
                    "Faithful/Pack.mcmeta",
                    "Faithful/Assets/minecraft/x.png",
                ],
                at(LocalFileKind::ResourcePack, Some("Faithful")),
            ),
            (
                "wrapped-shader.zip",
                &["BSL_v8/Shaders/final.fsh"],
                at(LocalFileKind::Shader, Some("BSL_v8")),
            ),
            (
                "wrapped-datapack.zip",
                &["Tweaks/pack.mcmeta", "Tweaks/data/ns/tags/x.json"],
                at(LocalFileKind::DataPack, Some("Tweaks")),
            ),
            (
                "case-at-root.zip",
                &["Pack.mcmeta", "assets/x.png"],
                at(LocalFileKind::Unknown, None),
            ),
            (
                "jar.zip",
                &["META-INF/MANIFEST.MF", "com/example/A.class"],
                at(LocalFileKind::Unknown, None),
            ),
        ];
        for (name, entries, expected) in cases {
            let path = tmp.path().join(name);
            zip_with(&path, entries);
            assert_eq!(
                &identify_local_file(&path).await.unwrap(),
                expected,
                "{name}"
            );
        }

        let broken = tmp.path().join("broken.zip");
        std::fs::write(&broken, b"PK not really").unwrap();
        assert_eq!(
            identify_local_file(&broken).await.unwrap(),
            at(LocalFileKind::Unreadable, None)
        );
        assert!(
            identify_local_file(&tmp.path().join("missing.zip"))
                .await
                .is_err()
        );
    }
}
