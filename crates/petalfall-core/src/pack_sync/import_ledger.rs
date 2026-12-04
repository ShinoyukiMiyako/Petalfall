//! 导入时建账：整合包导入完、写 modpack.json 之前，按落盘后的样子记下每个属于整合包的文件。
//!
//! 校验值能从包里拿的都从包里拿，不为远程文件再读一遍盘：远程文件取清单或平台声明的 sha1（下载时已按它核过），
//! 覆盖文件取中央目录里的 CRC32。导入那两步改写过的文件（去掉默认语言行的 options.txt 与模组默认设置）按盘上改写后的
//! 字节重算 written：判「玩家改没改过」比的是落樱写下的样子，不是包里的原样。导入时删掉的空 options.txt 与默认设置
//! 补进来的文件不是整合包的，不入账。来源（哪些是平台上的工程）推到第一次更新时批量查，这里一律记作不知道。

use std::collections::HashSet;
use std::fs::Metadata;
use std::path::Path;

use petalfall_modpack::{PackManifest, SafeRelativePath};

use super::disk::{is_archive, mtime_ms};
use super::hash::{Checksum, ChecksumAlgo, checksum_file};
use super::model::{PathKey, VersionRef};
use super::policy::policy_for;
use super::store::{
    Established, FileOrigin, HashSource, LedgerFile, Lenient, PackRecord, Provenance,
    SYNC_STATE_FORMAT, SyncState,
};
use crate::error::Result;
use crate::game_lang::OPTIONS_FILE;
use crate::modpack::ModpackSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFile {
    pub path: SafeRelativePath,
    pub origin: FileOrigin,
    pub pack: Checksum,
    pub pack_size: u64,
    pub sha512: Option<String>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
}

#[derive(Debug)]
pub struct ImportFacts<'a> {
    pub source: &'a ModpackSource,
    pub manifest: &'a PackManifest,
    pub pack_path: &'a Path,
    /// 按落点去重后的全部文件（覆盖文件压过同落点的远程文件）。
    pub files: Vec<ImportedFile>,
    /// drop_pack_default_language 改过的文件、remove_blank_options_file 删没删、套默认设置补进来的文件。
    pub rewritten: &'a [&'static str],
    pub blank_options_removed: bool,
    pub template_copied: &'a [&'static str],
}

/// 文件按落点比较键排序，逐个取盘上的大小与修改时间；包本身的 sha512 与大小从 `pack_path` 算。本地文件导入的
/// 平台、工程与版本都为空。盘上缺了账里要记的文件照实报错，导入随之失败。
pub async fn build_import_ledger(
    version_dir: &Path,
    facts: ImportFacts<'_>,
    now: u64,
) -> Result<SyncState> {
    let ImportFacts {
        source,
        manifest,
        pack_path,
        mut files,
        rewritten,
        blank_options_removed,
        template_copied,
    } = facts;
    let rewritten: HashSet<PathKey> = rewritten.iter().map(|path| PathKey::of(path)).collect();
    let mut not_from_pack: HashSet<PathKey> = template_copied
        .iter()
        .map(|path| PathKey::of(path))
        .collect();
    if blank_options_removed {
        not_from_pack.insert(PathKey::of(OPTIONS_FILE));
    }
    let (platform, project_id, version_id) = match source {
        ModpackSource::Platform {
            platform,
            project_id,
            version_id,
        } => (
            Some(*platform),
            Some(project_id.clone()),
            Some(version_id.clone()),
        ),
        ModpackSource::File { .. } => (None, None, None),
    };

    files.sort_by_cached_key(|file| PathKey::of(file.path.as_str()));
    let mut ledger = Vec::with_capacity(files.len());
    for file in files {
        let key = PathKey::of(file.path.as_str());
        if not_from_pack.contains(&key) {
            continue;
        }
        let rewritten = rewritten.contains(&key);
        ledger.push(ledger_file(version_dir, file, rewritten, version_id.as_deref()).await?);
    }

    let pack = PackRecord {
        platform,
        project_id,
        version: version_id.map(|version_id| VersionRef {
            version_id,
            version_number: manifest.version.clone(),
            name: None,
            published_at: None,
        }),
        sha512: Some(petalfall_base::fs::sha512_hex(pack_path).await?),
        size: Some(metadata(pack_path).await?.len()),
        hash_source: Lenient::Known(HashSource::Computed),
        minecraft: manifest.minecraft.clone(),
        loader: manifest.loader.clone(),
        extra: Default::default(),
    };
    Ok(SyncState {
        format: SYNC_STATE_FORMAT,
        established: Lenient::Known(Established::Import),
        established_at: now,
        pack,
        files: ledger,
        extra: Default::default(),
    })
}

async fn ledger_file(
    version_dir: &Path,
    file: ImportedFile,
    rewritten: bool,
    from_version: Option<&str>,
) -> Result<LedgerFile> {
    let disk = file.path.resolve_under(version_dir);
    let meta = metadata(&disk).await?;
    let written = if rewritten {
        let algo = match file.origin {
            FileOrigin::Remote => ChecksumAlgo::Sha1,
            FileOrigin::Override => ChecksumAlgo::Crc32,
        };
        checksum_file(&disk, algo).await?
    } else {
        file.pack.clone()
    };
    let sha1 = match file.origin {
        // 远程文件的 pack 就是清单里的 sha1，原样带上，不再读盘。
        FileOrigin::Remote => file.pack.as_str().strip_prefix("sha1:").map(str::to_owned),
        // 覆盖层里的 jar 与 zip 可能是平台上的 Mod 或资源包，按 sha1 才查得到是谁。
        FileOrigin::Override if is_archive(file.path.as_str()) => {
            Some(petalfall_base::fs::sha1_hex(&disk).await?)
        }
        FileOrigin::Override => None,
    };
    Ok(LedgerFile {
        path: file.path.as_str().to_owned(),
        origin: Lenient::Known(file.origin),
        policy: Lenient::Known(policy_for(file.path.as_str())),
        pack: file.pack,
        pack_size: file.pack_size,
        written,
        size: meta.len(),
        mtime_ms: mtime_ms(&meta),
        sha512: file.sha512,
        sha1,
        provenance: Lenient::Known(Provenance::Unknown),
        project_id: file.project_id,
        version_id: file.version_id,
        from_version: from_version.map(str::to_owned),
        kept_away: false,
        extra: Default::default(),
    })
}

async fn metadata(path: &Path) -> Result<Metadata> {
    tokio::fs::metadata(path).await.map_err(|source| {
        petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind, RemoteFiles};
    use petalfall_modplatform::Platform;

    use super::*;
    use crate::error::CoreError;
    use crate::pack_sync::hash::checksum_bytes;
    use crate::pack_sync::policy::FilePolicy;

    const SHA512: &str = "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
                          47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e";

    fn manifest() -> PackManifest {
        PackManifest {
            format: PackFormat::Modrinth,
            name: "樱花整合包".into(),
            version: Some("1.2.0".into()),
            summary: None,
            author: None,
            minecraft: "1.21.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.16.10".into(),
            }),
            remote: RemoteFiles::Modrinth(Vec::new()),
            override_layers: vec!["overrides/".into()],
            recommended_ram_mb: None,
        }
    }

    fn put(root: &Path, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn sha1_of(bytes: &[u8]) -> String {
        checksum_bytes(bytes, ChecksumAlgo::Sha1)
            .as_str()
            .strip_prefix("sha1:")
            .unwrap()
            .to_owned()
    }

    fn remote(path: &str, sha1: &str, size: u64) -> ImportedFile {
        ImportedFile {
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Remote,
            pack: Checksum::sha1(sha1),
            pack_size: size,
            sha512: Some(SHA512.into()),
            project_id: None,
            version_id: None,
        }
    }

    fn bundled(path: &str, original: &[u8]) -> ImportedFile {
        ImportedFile {
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Override,
            pack: checksum_bytes(original, ChecksumAlgo::Crc32),
            pack_size: original.len() as u64,
            sha512: None,
            project_id: None,
            version_id: None,
        }
    }

    fn mtime_of(path: &Path) -> Option<i64> {
        mtime_ms(&std::fs::metadata(path).unwrap())
    }

    /// 远程文件的 pack、written、sha1、sha512 都照抄声明值（声明的 sha512 与盘上内容无关，照样记下，可见没有读盘
    /// 去算）；覆盖文件按 CRC32 记，jar 与 zip 另记 sha1；改写过的 options.txt 与模组默认设置 written 按盘上改写后的
    /// 字节算；删掉的空 options.txt 与默认设置补进来的文件不入账。账里的条目按落点比较键排好，策略按目录记。
    #[tokio::test]
    async fn records_what_landed_and_leaves_out_what_the_import_removed_or_added() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("inst");
        let pack_bytes = b"pack bytes".to_vec();
        let pack_path = put(tmp.path(), "pack.mrpack", &pack_bytes);
        let core = put(&dir, "mods/core.jar", b"core");
        let bundled_jar = put(&dir, "mods/Bundled.jar", b"bundled");
        let config = put(&dir, "config/a.txt", b"cfg");
        let yosbr = put(&dir, "config/yosbr/options.txt", b"fov:0.6\n");
        let gun_pack = "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip";
        let gun = put(&dir, gun_pack, b"gun pack");
        put(&dir, "servers.dat", b"from the template");
        let source = ModpackSource::Platform {
            platform: Platform::Modrinth,
            project_id: "Sakura01".into(),
            version_id: "Ver12345".into(),
        };
        let manifest = manifest();
        let files = vec![
            remote(
                "mods/core.jar",
                "A9993E364706816ABA3E25717850C26C9CD0D89D",
                4,
            ),
            bundled("config/yosbr/options.txt", b"lang:en_us\nfov:0.6\n"),
            bundled(gun_pack, b"gun pack"),
            bundled("mods/Bundled.jar", b"bundled"),
            bundled("Options.txt", b"lang:en_us\n"),
            bundled("config/a.txt", b"cfg"),
        ];

        let state = build_import_ledger(
            &dir,
            ImportFacts {
                source: &source,
                manifest: &manifest,
                pack_path: &pack_path,
                files,
                rewritten: &["options.txt", "config/yosbr/options.txt"],
                blank_options_removed: true,
                template_copied: &["servers.dat"],
            },
            1_767_225_600_000,
        )
        .await
        .unwrap();

        assert_eq!(state.format, SYNC_STATE_FORMAT);
        assert_eq!(state.established, Lenient::Known(Established::Import));
        assert_eq!(state.established_at, 1_767_225_600_000);
        assert_eq!(
            state.pack,
            PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("Sakura01".into()),
                version: Some(VersionRef {
                    version_id: "Ver12345".into(),
                    version_number: Some("1.2.0".into()),
                    name: None,
                    published_at: None,
                }),
                sha512: Some(
                    checksum_bytes(&pack_bytes, ChecksumAlgo::Sha512)
                        .as_str()
                        .strip_prefix("sha512:")
                        .unwrap()
                        .to_owned()
                ),
                size: Some(pack_bytes.len() as u64),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.21.1".into(),
                loader: manifest.loader.clone(),
                extra: Default::default(),
            }
        );
        let entry = |path: &str,
                     origin: FileOrigin,
                     policy: FilePolicy,
                     pack: Checksum,
                     pack_size: u64,
                     written: Checksum,
                     disk: &Path| LedgerFile {
            path: path.into(),
            origin: Lenient::Known(origin),
            policy: Lenient::Known(policy),
            pack,
            pack_size,
            written,
            size: std::fs::metadata(disk).unwrap().len(),
            mtime_ms: mtime_of(disk),
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Unknown),
            project_id: None,
            version_id: None,
            from_version: Some("Ver12345".into()),
            kept_away: false,
            extra: Default::default(),
        };
        let crc = |bytes: &[u8]| checksum_bytes(bytes, ChecksumAlgo::Crc32);
        let core_pack = Checksum::sha1("a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            state.files,
            vec![
                entry(
                    "config/a.txt",
                    FileOrigin::Override,
                    FilePolicy::Soft,
                    crc(b"cfg"),
                    3,
                    crc(b"cfg"),
                    &config,
                ),
                entry(
                    "config/yosbr/options.txt",
                    FileOrigin::Override,
                    FilePolicy::Soft,
                    crc(b"lang:en_us\nfov:0.6\n"),
                    19,
                    crc(b"fov:0.6\n"),
                    &yosbr,
                ),
                LedgerFile {
                    sha1: Some(sha1_of(b"bundled")),
                    ..entry(
                        "mods/Bundled.jar",
                        FileOrigin::Override,
                        FilePolicy::Managed,
                        crc(b"bundled"),
                        7,
                        crc(b"bundled"),
                        &bundled_jar,
                    )
                },
                LedgerFile {
                    sha512: Some(SHA512.into()),
                    sha1: Some("a9993e364706816aba3e25717850c26c9cd0d89d".into()),
                    ..entry(
                        "mods/core.jar",
                        FileOrigin::Remote,
                        FilePolicy::Managed,
                        core_pack.clone(),
                        4,
                        core_pack,
                        &core,
                    )
                },
                LedgerFile {
                    sha1: Some(sha1_of(b"gun pack")),
                    ..entry(
                        gun_pack,
                        FileOrigin::Override,
                        FilePolicy::Managed,
                        crc(b"gun pack"),
                        8,
                        crc(b"gun pack"),
                        &gun,
                    )
                },
            ]
        );
        assert!(state.files.iter().all(|file| file.mtime_ms.is_some()));
    }

    /// 本地文件导入：平台、工程、版本与逐文件的来源版本都为空，包的 sha512 与大小照样记；调用方给的 CurseForge
    /// 工程号与文件号原样进账。
    #[tokio::test]
    async fn local_imports_record_no_platform_or_version() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("inst");
        let pack_path = put(tmp.path(), "pack.zip", b"zip");
        put(&dir, "mods/jei.jar", b"jei");
        let source = ModpackSource::File {
            path: pack_path.clone(),
        };
        let manifest = PackManifest {
            format: PackFormat::CurseForge,
            version: None,
            loader: None,
            ..manifest()
        };
        let files = vec![ImportedFile {
            project_id: Some("238222".into()),
            version_id: Some("4712866".into()),
            sha512: None,
            ..remote("mods/jei.jar", &sha1_of(b"jei"), 3)
        }];

        let state = build_import_ledger(
            &dir,
            ImportFacts {
                source: &source,
                manifest: &manifest,
                pack_path: &pack_path,
                files,
                rewritten: &[],
                blank_options_removed: false,
                template_copied: &[],
            },
            7,
        )
        .await
        .unwrap();

        assert_eq!(state.pack.platform, None);
        assert_eq!(state.pack.project_id, None);
        assert_eq!(state.pack.version, None);
        assert_eq!(state.pack.loader, None);
        assert_eq!(state.pack.size, Some(3));
        let [file] = state.files.as_slice() else {
            panic!("应只有一条：{:?}", state.files);
        };
        assert_eq!(file.from_version, None);
        assert_eq!(file.project_id.as_deref(), Some("238222"));
        assert_eq!(file.version_id.as_deref(), Some("4712866"));
        assert_eq!(file.sha512, None);
        assert_eq!(file.written, Checksum::sha1(&sha1_of(b"jei")));
    }

    /// 账里要记的文件盘上没有：照实报出那个位置，不当成没有。
    #[tokio::test]
    async fn a_file_missing_from_disk_fails_the_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("inst");
        let pack_path = put(tmp.path(), "pack.mrpack", b"pack");
        let source = ModpackSource::File {
            path: pack_path.clone(),
        };
        let manifest = manifest();

        let err = build_import_ledger(
            &dir,
            ImportFacts {
                source: &source,
                manifest: &manifest,
                pack_path: &pack_path,
                files: vec![bundled("config/gone.txt", b"x")],
                rewritten: &[],
                blank_options_removed: false,
                template_copied: &[],
            },
            1,
        )
        .await
        .unwrap_err();

        let expected = dir.join("config").join("gone.txt");
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if *path == expected),
            "{err:?}"
        );
    }
}
