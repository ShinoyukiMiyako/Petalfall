//! 打开要导入的整合包文件：按内容认出格式（`petalfall_modpack::identify`），读成统一的 [`PackArchive`]。
//!
//! 平台的两种格式与 MCBBS、HMCL 格式的清单由 petalfall-modpack 读；MultiMC 与 Prism Launcher 导出的实例借「从其他
//! 启动器导入」的解析读 instance.cfg 与 mmc-pack.json，游戏文件夹整个作为覆盖文件；带启动器的压缩包先把里面的
//! 整合包取到下载缓存目录下的一个临时目录，再按里层的格式读，只取一层。外面多套一层文件夹的，那一层当根目录。

use std::path::{Path, PathBuf};

use petalfall_modpack::{
    ArchiveKind, LeftOut, PackArchive, PackFormat, PackManifest, PackZip, RemoteFiles, SourceFormat,
};

use crate::blocked::PACK_CACHE_DIR;
use crate::error::Result;
use crate::facade::Petalfall;
use crate::foreign::{Patches, UnsupportedComponent, read_exported_instance};

/// MultiMC 实例的配置与组件清单。
const INSTANCE_CFG: &str = "instance.cfg";
const MMC_PACK: &str = "mmc-pack.json";
/// 实例对组件的自定义修改所在的文件夹，也是读它们出错时说的文件名。
const PATCHES: &str = "patches";

/// 打开好的整合包。
#[derive(Debug)]
pub(crate) struct OpenedPack {
    pub(crate) archive: PackArchive,
    /// 覆盖文件从哪个文件里解：带启动器的压缩包是取出来的里层包，其余就是打开的那个文件。
    pub(crate) overrides_from: PathBuf,
    /// 取出来的里层包所在的临时目录，随它一起删。
    pub(crate) unwrapped: Option<UnwrappedPack>,
}

/// 从带启动器的压缩包里取出来的整合包所在的临时目录，放下时删掉。
///
/// 目录建在下载缓存根下：进程中途被杀留下的，由清下载缓存残留的那一道按七天清掉。删不掉只是占着缓存，不影响导入，
/// 留日志即可。
#[derive(Debug)]
pub(crate) struct UnwrappedPack {
    dir: PathBuf,
}

impl Drop for UnwrappedPack {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.dir)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %self.dir.display(), error = %err, "取出的整合包临时目录未能删除");
        }
    }
}

impl Petalfall {
    /// 打开整合包文件，见模块说明。不是认得出的整合包报 `ManifestMissing`；任务取消时取出里层包的那一步中止。
    pub(crate) async fn open_pack_file(&self, path: &Path) -> Result<OpenedPack> {
        let path = path.to_path_buf();
        let scratch = self.cache_root().join(PACK_CACHE_DIR);
        let cancel = self.cancel_token().cloned();
        tokio::task::spawn_blocking(move || {
            let is_cancelled = || cancel.as_ref().is_some_and(|t| t.is_cancelled());
            open_blocking(&path, &scratch, &is_cancelled)
        })
        .await?
    }
}

fn open_blocking(
    path: &Path,
    scratch: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<OpenedPack> {
    petalfall_modpack::check_extension(path)?;
    let mut zip = PackZip::open(path)?;
    let kind = zip.identify()?;
    tracing::info!(path = %path.display(), ?kind, "已识别整合包格式");
    let entry = match kind {
        ArchiveKind::Bundled { entry } => entry,
        other => {
            return Ok(OpenedPack {
                archive: read_kind(&mut zip, other)?,
                overrides_from: path.to_path_buf(),
                unwrapped: None,
            });
        }
    };

    std::fs::create_dir_all(scratch).map_err(|source| petalfall_base::Error::Io {
        path: scratch.to_path_buf(),
        source,
    })?;
    let dir = scratch.join(format!("unwrap-{:08x}", fastrand::u32(..)));
    std::fs::create_dir(&dir).map_err(|source| petalfall_base::Error::Io {
        path: dir.clone(),
        source,
    })?;
    let unwrapped = UnwrappedPack { dir };
    let file_name = entry
        .rsplit_once('/')
        .map_or(entry.as_str(), |(_, name)| name);
    let inner = unwrapped.dir.join(file_name);
    zip.extract_entry(&entry, &inner, is_cancelled)?;
    drop(zip);

    let mut zip = PackZip::open(&inner)?;
    let kind = zip.identify()?;
    tracing::info!(entry, ?kind, "已识别带启动器的压缩包里的整合包");
    let archive = match kind {
        // 只取一层：里面再套一层的不是哪家导出的样子。
        ArchiveKind::Bundled { .. } | ArchiveKind::Unknown => {
            return Err(petalfall_modpack::Error::ManifestMissing {
                path: path.to_path_buf(),
            }
            .into());
        }
        other => read_kind(&mut zip, other)?,
    };
    Ok(OpenedPack {
        archive,
        overrides_from: inner,
        unwrapped: Some(unwrapped),
    })
}

/// 读认出来的整合包；带启动器的压缩包由调用方先取出里层的包，到这里与不是整合包一样报 `ManifestMissing`。
fn read_kind(zip: &mut PackZip, kind: ArchiveKind) -> Result<PackArchive> {
    match kind {
        ArchiveKind::Pack(layout) => Ok(zip.read_pack(&layout)?),
        ArchiveKind::MultiMcInstance { root } => read_multimc(zip, &root),
        ArchiveKind::Bundled { .. } | ArchiveKind::Unknown => {
            Err(petalfall_modpack::Error::ManifestMissing {
                path: zip.path().to_path_buf(),
            }
            .into())
        }
    }
}

/// MultiMC、Prism Launcher 导出的实例：实例名、游戏与加载器版本按「从其他启动器导入」的读法取，游戏文件夹
/// （`.minecraft/` 只在没有 `minecraft/` 时用，与启动器自己的选法一致）整个作为覆盖文件，没有要下载的文件。
/// 实例单独设置的 JVM 参数与启动前后的命令、落樱装不了的组件不带入，记进 [`LeftOut`]。
fn read_multimc(zip: &mut PackZip, root: &str) -> Result<PackArchive> {
    let cfg = zip.read_document(&format!("{root}{INSTANCE_CFG}"), INSTANCE_CFG)?;
    let pack = zip.read_document(&format!("{root}{MMC_PACK}"), MMC_PACK)?;
    // 报错时指到压缩包里的位置：`<压缩包>\<外层文件夹>\mmc-pack.json`。
    let dir = match root.strip_suffix('/') {
        Some(folder) => zip.path().join(folder),
        None => zip.path().to_path_buf(),
    };
    let instance = read_exported_instance(&cfg, &pack, &dir, &mut ZipPatches { zip, root })?;

    let has_dir = |dir: &str| {
        let prefix = format!("{root}{dir}/");
        zip.entries().iter().any(|e| e.name.starts_with(&prefix))
    };
    let game = if has_dir(".minecraft") && !has_dir("minecraft") {
        ".minecraft/"
    } else {
        "minecraft/"
    };
    let name = match instance.name {
        Some(name) => name,
        None => fallback_name(zip.path(), root)?,
    };

    let mut left_out = Vec::new();
    if instance.jvm_args {
        left_out.push(LeftOut::JvmArgs);
    }
    if instance.commands {
        left_out.push(LeftOut::Commands);
    }
    left_out.extend(
        instance
            .unsupported
            .into_iter()
            .map(|component| match component {
                UnsupportedComponent::Component { name } => LeftOut::Component { name },
                UnsupportedComponent::Customized { name } => LeftOut::Customized { name },
            }),
    );

    let manifest = PackManifest {
        format: PackFormat::Modrinth,
        source_format: Some(SourceFormat::MultiMc),
        name,
        version: None,
        summary: instance.notes,
        author: None,
        minecraft: instance.minecraft,
        loader: instance.loader,
        remote: RemoteFiles::Modrinth(Vec::new()),
        override_layers: vec![format!("{root}{game}")],
        recommended_ram_mb: None,
    };
    Ok(zip.pack_with(manifest, left_out)?)
}

/// 压缩包里实例的 `patches/`，`root` 是实例所在的那一层。
struct ZipPatches<'a> {
    zip: &'a mut PackZip,
    root: &'a str,
}

impl ZipPatches<'_> {
    fn entry(&self, uid: &str) -> String {
        format!("{}{PATCHES}/{uid}.json", self.root)
    }
}

impl Patches for ZipPatches<'_> {
    fn has(&self, uid: &str) -> bool {
        self.zip.has_file(&self.entry(uid))
    }

    fn read(&mut self, uid: &str) -> Result<Vec<u8>> {
        let entry = self.entry(uid);
        Ok(self.zip.read_document(&entry, PATCHES)?)
    }
}

/// cfg 里没写实例名时用外层文件夹名，没有外层文件夹时用压缩包的文件名（与 HMCL 读这类包的取法一致）。
fn fallback_name(path: &Path, root: &str) -> Result<String> {
    if let Some(folder) = root.strip_suffix('/') {
        return Ok(folder.to_owned());
    }
    let stem = path
        .file_stem()
        .ok_or_else(|| petalfall_modpack::Error::ManifestInvalid {
            document: INSTANCE_CFG,
            reason: "没有实例名".to_owned(),
        })?;
    Ok(stem.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::modpack::tests::{mount_vanilla, petalfall};
    use crate::modpack::{ImportSelection, ModpackSource};
    use wiremock::MockServer;

    fn write_zip(dest: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    fn unwrap_dirs(petalfall: &Petalfall) -> Vec<String> {
        match std::fs::read_dir(petalfall.cache_root().join(PACK_CACHE_DIR)) {
            Ok(entries) => entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("unwrap-"))
                .collect(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => panic!("{err}"),
        }
    }

    /// PCL 勾选「带上启动器」导出的包：整合包是里面的 modpack.mrpack。预览与导入都读里层的包，覆盖文件从它解出，
    /// 取出来的临时文件用完即删。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pack_bundled_with_a_launcher_imports_the_pack_inside() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let inner = tmp.path().join("inner.mrpack");
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "测试包",
            "files": [], "dependencies": {"minecraft": "test"}
        });
        write_zip(
            &inner,
            &[
                ("modrinth.index.json", &serde_json::to_vec(&index).unwrap()),
                ("overrides/config/a.txt", b"from-inner"),
            ],
        );
        let outer = tmp.path().join("测试包-带启动器.zip");
        write_zip(
            &outer,
            &[
                ("Plain Craft Launcher 2.exe", b"MZ"),
                ("PCL/Setup.ini", b"x"),
                ("modpack.mrpack", &std::fs::read(&inner).unwrap()),
            ],
        );
        let petalfall = petalfall(tmp.path(), &server);

        let preview = petalfall.preview_modpack_file(&outer).await.unwrap();
        assert_eq!(
            (preview.name.as_str(), preview.minecraft.as_str()),
            ("测试包", "test")
        );
        assert_eq!(preview.override_files, 1);
        assert!(preview.left_out.is_empty());
        assert!(unwrap_dirs(&petalfall).is_empty(), "预览读完即删取出的包");

        let outcome = petalfall
            .install_modpack(
                &ModpackSource::File {
                    path: outer.clone(),
                },
                None,
                &ImportSelection::default(),
                "task-1",
                None,
            )
            .await
            .unwrap();
        assert_eq!(outcome.version_id, "测试包");
        assert_eq!(
            std::fs::read(outcome.version_dir.join("config").join("a.txt")).unwrap(),
            b"from-inner"
        );
        assert!(
            !outcome
                .version_dir
                .join("Plain Craft Launcher 2.exe")
                .exists()
        );
        assert!(unwrap_dirs(&petalfall).is_empty(), "导入结束删掉取出的包");
    }

    const MMC_CFG: &str = "[General]\r\nConfigVersion=1.2\r\nInstanceType=OneSix\r\nname=樱花林 MMC\r\n\
        OverrideJavaArgs=true\r\nJvmArgs=-XX:+UseG1GC\r\nOverrideCommands=true\r\nPreLaunchCommand=echo hi\r\n\
        notes=导出的实例\r\n";

    fn mmc_pack() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1,
            "components": [
                {"uid": "net.minecraft", "version": "test", "cachedName": "Minecraft"},
                {"uid": "org.lwjgl3", "version": "3.3.3", "dependencyOnly": true},
                {"uid": "optifine.OptiFine", "version": "1.20.1_HD_U_I6", "cachedName": "OptiFine"}
            ]
        }))
        .unwrap()
    }

    /// Prism 导出的实例：实例名、版本按「从其他启动器导入」的读法取，.minecraft 整个作为覆盖文件；单独设置的 JVM
    /// 参数、启动前的命令、OptiFine 与对 Minecraft 的自定义修改不带入，预览里逐项列出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_multimc_export_imports_its_game_folder_and_lists_what_it_leaves_out() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("樱花林.zip");
        write_zip(
            &path,
            &[
                ("樱花林/instance.cfg", MMC_CFG.as_bytes()),
                ("樱花林/mmc-pack.json", &mmc_pack()),
                ("樱花林/patches/net.minecraft.json", b"{}"),
                ("樱花林/.minecraft/options.txt", b"fov:70"),
                ("樱花林/.minecraft/mods/sodium.jar", b"jar"),
            ],
        );
        let petalfall = petalfall(tmp.path(), &server);

        let preview = petalfall.preview_modpack_file(&path).await.unwrap();
        assert_eq!(preview.name, "樱花林 MMC");
        assert_eq!(preview.summary.as_deref(), Some("导出的实例"));
        assert_eq!(
            (preview.minecraft.as_str(), preview.loader.as_ref()),
            ("test", None)
        );
        assert_eq!(
            (
                preview.remote_files,
                preview.override_files,
                preview.mod_files
            ),
            (0, 2, 1)
        );
        assert_eq!(
            preview.left_out,
            vec![
                LeftOut::JvmArgs,
                LeftOut::Commands,
                LeftOut::Customized {
                    name: "Minecraft".into()
                },
                LeftOut::Component {
                    name: "OptiFine".into()
                },
            ]
        );

        let outcome = petalfall
            .install_modpack(
                &ModpackSource::File { path },
                Some("MMC 实例"),
                &ImportSelection::default(),
                "task-1",
                None,
            )
            .await
            .unwrap();
        let dir = outcome.version_dir;
        assert_eq!(std::fs::read(dir.join("options.txt")).unwrap(), b"fov:70");
        assert_eq!(
            std::fs::read(dir.join("mods").join("sodium.jar")).unwrap(),
            b"jar"
        );
        assert!(!dir.join("instance.cfg").exists());
        assert!(!dir.join("patches").exists());
        assert_eq!(outcome.modpack.name, "樱花林 MMC");
        assert_eq!(outcome.modpack.source_format, Some(SourceFormat::MultiMc));
    }

    /// 只有 `minecraft/` 时用它；两个都有时也用它，与启动器自己的选法一致。
    #[test]
    fn a_multimc_export_prefers_the_plain_minecraft_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pack.zip");
        write_zip(
            &path,
            &[
                ("instance.cfg", b"InstanceType=OneSix\n"),
                ("mmc-pack.json", &mmc_pack()),
                (".minecraft/old.txt", b"old"),
                ("minecraft/new.txt", b"new"),
            ],
        );
        let opened = open_blocking(&path, &tmp.path().join("scratch"), &|| false).unwrap();
        let paths: Vec<_> = opened
            .archive
            .overrides
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(paths, vec!["new.txt"]);
        // cfg 没写实例名时用压缩包的文件名。
        assert_eq!(opened.archive.manifest.name, "pack");
        assert!(opened.unwrapped.is_none());
        assert_eq!(opened.overrides_from, path);
    }

    /// Legacy Fabric 的实例模板借 Fabric 的组件、把中间映射的补丁换成自己的库：落樱装不了，整包拒收，不按 Fabric 导入。
    #[test]
    fn a_multimc_export_on_legacy_fabric_is_unsupported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("legacy.zip");
        let pack = serde_json::json!({
            "formatVersion": 1,
            "components": [
                {"uid": "net.minecraft", "version": "1.8.9", "cachedName": "Minecraft"},
                {"uid": "net.fabricmc.intermediary", "version": "1.8.9", "cachedName": "Intermediary Mappings"},
                {"uid": "net.fabricmc.fabric-loader", "version": "0.16.7", "cachedName": "Fabric Loader"}
            ]
        });
        let patch = serde_json::json!({
            "formatVersion": 1, "uid": "net.fabricmc.intermediary",
            "+libraries": [{"name": "net.legacyfabric:intermediary:1.8.9", "url": "https://maven.legacyfabric.net/"}]
        });
        write_zip(
            &path,
            &[
                ("1.8.9/instance.cfg", b"InstanceType=OneSix\n"),
                ("1.8.9/mmc-pack.json", &serde_json::to_vec(&pack).unwrap()),
                (
                    "1.8.9/patches/net.fabricmc.intermediary.json",
                    &serde_json::to_vec(&patch).unwrap(),
                ),
                ("1.8.9/.minecraft/mods/a.jar", b"jar"),
            ],
        );
        let err = open_blocking(&path, &tmp.path().join("scratch"), &|| false).unwrap_err();
        assert!(
            matches!(&err, crate::error::CoreError::ForeignInstanceUnsupported { dir, reason }
                if *dir == path.join("1.8.9")
                    && *reason == crate::foreign::ForeignUnsupportedReason::PrismLoader { name: "Legacy Fabric".into() }),
            "{err:?}"
        );
    }
}
