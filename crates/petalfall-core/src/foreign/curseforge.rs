//! CurseForge 客户端：`Instances/<文件夹>/minecraftinstance.json`，游戏文件直接在实例文件夹里。

use std::fs;
use std::path::{Path, PathBuf};

use petalfall_modpack::{PackLoader, PackLoaderKind};
use serde::Deserialize;

use crate::error::{CoreError, Result};
use crate::failure::FailureReason;

use super::{
    CURSEFORGE_INSTANCES, CURSEFORGE_MANIFEST, ForeignBroken, ForeignInstance, ForeignInstanceRef,
    ForeignInvalidReason, ForeignLaunchSettings, ForeignLauncher, ForeignSource,
    ForeignUnsupportedReason, IgnoredReason, IgnoredSetting, json_problem,
};

/// `minecraftinstance.json` 里用到的键。文件里还有几十个别的键（整合包信息、已装 Mod 清单等），一概不读。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstanceManifest {
    name: Option<String>,
    game_version: Option<String>,
    /// 原版实例为 null。
    base_mod_loader: Option<BaseModLoader>,
    /// 为真时 `allocated_memory` 才是本实例单独设置的；为假时那里存着的是全局设置的副本。
    is_memory_override: Option<bool>,
    /// MB。
    allocated_memory: Option<u32>,
    java_args_override: Option<String>,
    java_dir_override: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BaseModLoader {
    /// `<加载器>-<版本>`，如 `forge-36.2.22`、`fabric-0.16.9-1.21.1`。
    name: Option<String>,
}

/// 默认位置：`%USERPROFILE%\curseforge\minecraft\Instances`。只返回存在的。
pub(super) fn default_roots() -> Vec<PathBuf> {
    default_roots_in(std::env::var_os("USERPROFILE").map(PathBuf::from))
}

/// 环境变量为空串时拼出来的是相对路径，会按落樱自己的工作目录去找，所以只认绝对路径。
fn default_roots_in(profile: Option<PathBuf>) -> Vec<PathBuf> {
    profile
        .filter(|profile| profile.is_absolute())
        .map(|profile| {
            profile
                .join("curseforge")
                .join("minecraft")
                .join(CURSEFORGE_INSTANCES)
        })
        .filter(|instances| instances.is_dir())
        .into_iter()
        .collect()
}

/// `root` 是 Instances 文件夹，或含 Instances 子文件夹的上一级。
pub(super) fn scan_root(root: &Path) -> Result<ForeignSource> {
    let nested = root.join(CURSEFORGE_INSTANCES);
    let instances_dir = if nested.is_dir() {
        nested
    } else {
        root.to_owned()
    };

    let mut dirs = Vec::new();
    for entry in fs::read_dir(&instances_dir).map_err(|source| io_error(&instances_dir, source))? {
        let dir = entry
            .map_err(|source| io_error(&instances_dir, source))?
            .path();
        // 没有 minecraftinstance.json 的子文件夹不是实例，不列。
        if dir.join(CURSEFORGE_MANIFEST).is_file() {
            dirs.push(dir);
        }
    }
    dirs.sort();

    let mut instances = Vec::new();
    let mut broken = Vec::new();
    for dir in dirs {
        match read_instance(&dir) {
            Ok(instance) => instances.push(instance),
            Err(err) => {
                let reason = FailureReason::from(&err);
                tracing::warn!(dir = %dir.display(), error = %reason, "无法读取 CurseForge 实例");
                broken.push(ForeignBroken { dir, reason });
            }
        }
    }

    Ok(ForeignSource {
        launcher: ForeignLauncher::CurseForge,
        root: root.to_owned(),
        instances,
        broken,
    })
}

pub(super) fn read_instance(dir: &Path) -> Result<ForeignInstance> {
    let path = dir.join(CURSEFORGE_MANIFEST);
    let bytes = fs::read(&path).map_err(|source| io_error(&path, source))?;
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let manifest: InstanceManifest = serde_json::from_slice(text)
        .map_err(|err| invalid(&path, ForeignInvalidReason::Json(json_problem(&err))))?;

    let name = manifest
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| folder_name(dir), str::to_owned);

    let minecraft = manifest
        .game_version
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .ok_or_else(|| CoreError::ForeignInstanceUnsupported {
            dir: dir.to_owned(),
            reason: ForeignUnsupportedReason::NoGameVersion,
        })?
        .to_owned();
    // 游戏版本号会拼成 `versions/<版本号>` 去读盘、装原版，必须是单个安全的路径段。
    petalfall_version::check_path_segment(&minecraft).map_err(|problem| {
        invalid(
            &path,
            ForeignInvalidReason::UnsafeGameVersion {
                version: minecraft.clone(),
                problem,
            },
        )
    })?;

    let loader = match &manifest.base_mod_loader {
        None => None,
        Some(BaseModLoader { name }) => {
            let name = name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| invalid(&path, ForeignInvalidReason::NoLoaderName))?;
            Some(parse_loader(name, &minecraft, dir, &path)?)
        }
    };

    Ok(ForeignInstance {
        source: ForeignInstanceRef::Folder {
            launcher: ForeignLauncher::CurseForge,
            dir: dir.to_owned(),
        },
        name,
        game_dir: dir.to_owned(),
        skip_top_level: vec![CURSEFORGE_MANIFEST.to_owned()],
        minecraft,
        loader,
        settings: launch_settings(&manifest),
        unsupported: Vec::new(),
    })
}

/// 按第一个连字符切成加载器与版本；版本可能带 `<游戏版本>-` 前缀或 `-<游戏版本>` 后缀，去掉后不能为空。
fn parse_loader(name: &str, minecraft: &str, dir: &Path, path: &Path) -> Result<PackLoader> {
    let (kind, version) = name.split_once('-').unwrap_or((name, ""));
    let kind = match kind.to_ascii_lowercase().as_str() {
        "forge" => PackLoaderKind::Forge,
        "neoforge" => PackLoaderKind::NeoForge,
        "fabric" => PackLoaderKind::Fabric,
        "quilt" => PackLoaderKind::Quilt,
        _ => {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: dir.to_owned(),
                reason: ForeignUnsupportedReason::CurseforgeLoader {
                    name: name.to_owned(),
                },
            });
        }
    };
    let version = version
        .strip_prefix(minecraft)
        .and_then(|rest| rest.strip_prefix('-'))
        .unwrap_or(version);
    let version = version
        .strip_suffix(minecraft)
        .and_then(|rest| rest.strip_suffix('-'))
        .unwrap_or(version);
    if version.is_empty() {
        return Err(invalid(
            path,
            ForeignInvalidReason::NoLoaderVersion {
                loader: name.to_owned(),
            },
        ));
    }
    // 加载器版本号会拼进安装器的下载地址、缓存文件名与版本 id。
    petalfall_version::check_path_segment(version).map_err(|problem| {
        invalid(
            path,
            ForeignInvalidReason::UnsafeLoaderVersion {
                loader: name.to_owned(),
                version: version.to_owned(),
                problem,
            },
        )
    })?;
    Ok(PackLoader {
        kind,
        version: version.to_owned(),
    })
}

fn launch_settings(manifest: &InstanceManifest) -> ForeignLaunchSettings {
    let mut settings = ForeignLaunchSettings::default();
    if manifest.is_memory_override == Some(true) {
        settings.max_memory_mb = manifest.allocated_memory;
    }
    settings.jvm_args = manifest
        .java_args_override
        .as_deref()
        .filter(|args| !args.trim().is_empty())
        .map(str::to_owned);
    if let Some(raw) = manifest
        .java_dir_override
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
    {
        match java_executable(Path::new(raw)) {
            Ok(java) => settings.java = Some(java),
            Err(reason) => settings.ignored.push(IgnoredSetting {
                key: "javaDirOverride".to_owned(),
                reason,
            }),
        }
    }
    settings
}

/// `javaDirOverride` 存的是目录还是可执行文件没有定论：是名为 `java.exe`、`javaw.exe` 的文件就用它；是目录就依次找
/// `bin\javaw.exe`、`bin\java.exe`。相对路径与不存在的路径原样交回，由映射一步说明为什么不迁移。
fn java_executable(path: &Path) -> std::result::Result<PathBuf, IgnoredReason> {
    if !path.is_absolute() {
        return Ok(path.to_owned());
    }
    if path.is_dir() {
        let bin = path.join("bin");
        return ["javaw.exe", "java.exe"]
            .into_iter()
            .map(|exe| bin.join(exe))
            .find(|exe| exe.is_file())
            .ok_or_else(|| IgnoredReason::JavaNotInFolder {
                path: path.to_owned(),
            });
    }
    if path.is_file() {
        let is_java = path.file_name().is_some_and(|file| {
            let file = file.to_string_lossy();
            file.eq_ignore_ascii_case("java.exe") || file.eq_ignore_ascii_case("javaw.exe")
        });
        if !is_java {
            return Err(IgnoredReason::NotJava {
                path: path.to_owned(),
            });
        }
    }
    Ok(path.to_owned())
}

fn folder_name(dir: &Path) -> String {
    dir.file_name().map_or_else(
        || dir.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn invalid(path: &Path, reason: ForeignInvalidReason) -> CoreError {
    CoreError::ForeignInstanceInvalid {
        path: path.to_owned(),
        reason,
    }
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// 照公开仓库里一份真实 `minecraftinstance.json`（CurseForge 客户端 2021 年写出）的键形，`installedAddons` 清空，
    /// `baseModLoader` 只留部分键。
    fn real_manifest() -> Value {
        json!({
            "baseModLoader": {
                "id": 5968,
                "gameVersionId": 8885,
                "minecraftGameVersionId": 70,
                "forgeVersion": "36.2.22",
                "name": "forge-36.2.22",
                "type": 1,
                "downloadUrl": "https://modloaders.forgecdn.net/647622546/maven/net/minecraftforge/forge/1.16.5-36.2.22/forge-1.16.5-36.2.22.jar",
                "filename": "forge-1.16.5-36.2.22.jar",
                "installMethod": 3,
                "latest": true,
                "recommended": false,
                "approved": false,
                "dateModified": "2021-12-14T20:06:00Z",
                "mavenVersionString": "net.minecraftforge:forge:1.16.5-36.2.22",
                "versionJson": "{\r\n  \"id\": \"forge-36.2.22\"\r\n}",
                "minecraftVersion": "1.16.5"
            },
            "isUnlocked": true,
            "javaArgsOverride": null,
            "javaDirOverride": null,
            "lastPlayed": "2021-12-17T06:56:36.0592864Z",
            "playedCount": 81,
            "manifest": null,
            "fileDate": "0001-01-01T00:00:00",
            "installedModpack": null,
            "projectID": 0,
            "fileID": 0,
            "customAuthor": null,
            "modpackOverrides": null,
            "isMemoryOverride": false,
            "allocatedMemory": 7008,
            "profileImagePath": null,
            "guid": "9838a4ee-d5a3-4020-a61f-55d4f6ec0f52",
            "gameTypeID": 432,
            "installPath": "C:\\Users\\Player\\Curseforge\\Minecraft\\Instances\\CreateTogether\\",
            "name": "CreateTogether",
            "cachedScans": [],
            "isValid": true,
            "isEnabled": true,
            "isPinned": false,
            "gameVersion": "1.16.5",
            "gameVersionFlavor": null,
            "preferenceAlternateFile": false,
            "preferenceAutoInstallUpdates": false,
            "preferenceReleaseType": 3,
            "preferenceModdingFolderPath": null,
            "syncProfile": {},
            "installDate": "2021-05-03T19:47:46.6844682Z",
            "installedAddons": [],
            "isMigrated": false,
            "wasNameManuallyChanged": false
        })
    }

    fn with(mut manifest: Value, changes: Value) -> Value {
        for (key, value) in changes.as_object().unwrap() {
            manifest[key] = value.clone();
        }
        manifest
    }

    fn with_loader(game_version: &str, loader: &str) -> Value {
        let mut manifest = with(real_manifest(), json!({ "gameVersion": game_version }));
        manifest["baseModLoader"]["name"] = json!(loader);
        manifest
    }

    /// 在 `parent` 下建实例文件夹并写入清单。
    fn write_instance(parent: &Path, folder: &str, manifest: &[u8]) -> PathBuf {
        let dir = parent.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(CURSEFORGE_MANIFEST), manifest).unwrap();
        dir
    }

    fn read_value(manifest: &Value) -> Result<ForeignInstance> {
        let temp = tempfile::tempdir().unwrap();
        let dir = write_instance(
            temp.path(),
            "CreateTogether",
            manifest.to_string().as_bytes(),
        );
        read_instance(&dir)
    }

    fn loader(kind: PackLoaderKind, version: &str) -> Option<PackLoader> {
        Some(PackLoader {
            kind,
            version: version.to_owned(),
        })
    }

    #[test]
    fn reads_the_real_file_shape() {
        let temp = tempfile::tempdir().unwrap();
        let dir = write_instance(
            temp.path(),
            "CreateTogether",
            real_manifest().to_string().as_bytes(),
        );
        assert_eq!(
            read_instance(&dir).unwrap(),
            ForeignInstance {
                source: ForeignInstanceRef::Folder {
                    launcher: ForeignLauncher::CurseForge,
                    dir: dir.clone(),
                },
                name: "CreateTogether".to_owned(),
                game_dir: dir.clone(),
                skip_top_level: vec!["minecraftinstance.json".to_owned()],
                minecraft: "1.16.5".to_owned(),
                loader: loader(PackLoaderKind::Forge, "36.2.22"),
                // isMemoryOverride 为假：7008 是全局设置的副本，不迁移。
                settings: ForeignLaunchSettings::default(),
                unsupported: Vec::new(),
            }
        );
    }

    #[test]
    fn splits_each_loader_name() {
        for (game_version, name, expected) in [
            (
                "1.16.5",
                "forge-36.2.22",
                loader(PackLoaderKind::Forge, "36.2.22"),
            ),
            (
                "1.21.1",
                "neoforge-21.1.77",
                loader(PackLoaderKind::NeoForge, "21.1.77"),
            ),
            (
                "1.21.1",
                "fabric-0.16.9-1.21.1",
                loader(PackLoaderKind::Fabric, "0.16.9"),
            ),
            (
                "1.20.1",
                "quilt-0.26.0",
                loader(PackLoaderKind::Quilt, "0.26.0"),
            ),
            (
                "1.20.1",
                "neoforge-1.20.1-47.1.106",
                loader(PackLoaderKind::NeoForge, "47.1.106"),
            ),
            (
                "1.20.1",
                "Forge-47.2.0",
                loader(PackLoaderKind::Forge, "47.2.0"),
            ),
        ] {
            let instance = read_value(&with_loader(game_version, name)).unwrap();
            assert_eq!(instance.minecraft, game_version, "{name}");
            assert_eq!(instance.loader, expected, "{name}");
        }
    }

    #[test]
    fn null_loader_is_vanilla() {
        let instance =
            read_value(&with(real_manifest(), json!({ "baseModLoader": null }))).unwrap();
        assert_eq!(instance.minecraft, "1.16.5");
        assert_eq!(instance.loader, None);

        let mut manifest = real_manifest();
        manifest.as_object_mut().unwrap().remove("baseModLoader");
        assert_eq!(read_value(&manifest).unwrap().loader, None);
    }

    #[test]
    fn unknown_loader_is_unsupported() {
        let temp = tempfile::tempdir().unwrap();
        let dir = write_instance(
            temp.path(),
            "Old",
            with_loader("1.12.2", "liteloader-x").to_string().as_bytes(),
        );
        let err = read_instance(&dir).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceUnsupported { dir: at, reason }
                if *at == dir && reason.to_string() == "不支持加载器 liteloader-x"),
            "{err:?}"
        );
    }

    #[test]
    fn loader_without_version_is_invalid() {
        // 去掉游戏版本前缀或后缀后什么都不剩的也算缺版本号。
        for name in ["forge", "forge-", "forge-1.21.1-", "fabric--1.21.1"] {
            let err = read_value(&with_loader("1.21.1", name)).unwrap_err();
            assert!(
                matches!(&err, CoreError::ForeignInstanceInvalid { path, reason }
                    if path.ends_with("minecraftinstance.json")
                        && reason.to_string() == format!("加载器 {name} 缺少版本号")),
                "{name}：{err:?}"
            );
        }
        let mut manifest = real_manifest();
        manifest["baseModLoader"]["name"] = json!(" ");
        let err = read_value(&manifest).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { reason, .. }
                if *reason == ForeignInvalidReason::NoLoaderName),
            "{err:?}"
        );
    }

    #[test]
    fn versions_must_be_single_path_segments() {
        let err = read_value(&with(real_manifest(), json!({ "gameVersion": ".." }))).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { reason, .. }
                if reason.to_string() == "游戏版本号「..」无效：含 . 或 .. 段"),
            "{err:?}"
        );
        let err = read_value(&with_loader("1.20.1", r"forge-..\..\x")).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { reason, .. }
                if reason.to_string().starts_with(r"加载器 forge-..\..\x 的版本号")),
            "{err:?}"
        );
    }

    #[test]
    fn missing_game_version_is_unsupported() {
        for manifest in [
            with(real_manifest(), json!({ "gameVersion": null })),
            with(real_manifest(), json!({ "gameVersion": "  " })),
        ] {
            let err = read_value(&manifest).unwrap_err();
            assert!(
                matches!(&err, CoreError::ForeignInstanceUnsupported { reason, .. }
                    if *reason == ForeignUnsupportedReason::NoGameVersion),
                "{err:?}"
            );
        }
    }

    #[test]
    fn blank_name_falls_back_to_the_folder_name() {
        let instance = read_value(&with(real_manifest(), json!({ "name": " " }))).unwrap();
        assert_eq!(instance.name, "CreateTogether");
        let instance =
            read_value(&with(real_manifest(), json!({ "name": " 樱花 生存 " }))).unwrap();
        assert_eq!(instance.name, "樱花 生存");
    }

    #[test]
    fn memory_is_taken_only_behind_the_override_flag() {
        let instance = read_value(&with(
            real_manifest(),
            json!({ "isMemoryOverride": true, "allocatedMemory": 6144 }),
        ))
        .unwrap();
        assert_eq!(instance.settings.max_memory_mb, Some(6144));

        let instance = read_value(&with(
            real_manifest(),
            json!({ "isMemoryOverride": false, "allocatedMemory": 6144 }),
        ))
        .unwrap();
        assert_eq!(instance.settings.max_memory_mb, None);
    }

    #[test]
    fn jvm_args_are_taken_when_not_blank() {
        let instance = read_value(&with(
            real_manifest(),
            json!({ "javaArgsOverride": "-XX:+UseG1GC -Dfile.encoding=UTF-8" }),
        ))
        .unwrap();
        assert_eq!(
            instance.settings.jvm_args.as_deref(),
            Some("-XX:+UseG1GC -Dfile.encoding=UTF-8")
        );

        let instance =
            read_value(&with(real_manifest(), json!({ "javaArgsOverride": " " }))).unwrap();
        assert_eq!(instance.settings.jvm_args, None);
    }

    fn java_setting(raw: &Path) -> ForeignLaunchSettings {
        read_value(&with(
            real_manifest(),
            json!({ "javaDirOverride": raw.to_str().unwrap() }),
        ))
        .unwrap()
        .settings
    }

    #[test]
    fn java_dir_override_finds_the_executable() {
        let temp = tempfile::tempdir().unwrap();

        // 目录：先找 bin\javaw.exe。
        let jdk = temp.path().join("jdk-17");
        fs::create_dir_all(jdk.join("bin")).unwrap();
        fs::write(jdk.join("bin").join("java.exe"), b"").unwrap();
        fs::write(jdk.join("bin").join("javaw.exe"), b"").unwrap();
        let settings = java_setting(&jdk);
        assert_eq!(settings.java, Some(jdk.join("bin").join("javaw.exe")));
        assert!(settings.ignored.is_empty());

        // 只有 java.exe 时用它。
        let jre = temp.path().join("jre-8");
        fs::create_dir_all(jre.join("bin")).unwrap();
        fs::write(jre.join("bin").join("java.exe"), b"").unwrap();
        assert_eq!(
            java_setting(&jre).java,
            Some(jre.join("bin").join("java.exe"))
        );

        // 直接是可执行文件，名字不分大小写。
        let exe = temp.path().join("JavaW.exe");
        fs::write(&exe, b"").unwrap();
        assert_eq!(java_setting(&exe).java, Some(exe));
    }

    #[test]
    fn java_dir_override_that_is_not_java_is_listed_as_ignored() {
        let temp = tempfile::tempdir().unwrap();
        let empty = temp.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let settings = java_setting(&empty);
        assert_eq!(settings.java, None);
        assert_eq!(
            settings.ignored,
            vec![IgnoredSetting {
                key: "javaDirOverride".to_owned(),
                reason: IgnoredReason::JavaNotInFolder { path: empty },
            }]
        );

        let other = temp.path().join("launcher.exe");
        fs::write(&other, b"").unwrap();
        let settings = java_setting(&other);
        assert_eq!(settings.java, None);
        assert_eq!(
            settings.ignored,
            vec![IgnoredSetting {
                key: "javaDirOverride".to_owned(),
                reason: IgnoredReason::NotJava { path: other },
            }]
        );

        // 不存在的路径原样交给映射一步，由它说明原因。
        let gone = temp.path().join("gone").join("javaw.exe");
        let settings = java_setting(&gone);
        assert_eq!(settings.java, Some(gone));
        assert!(settings.ignored.is_empty());
    }

    #[test]
    fn tolerates_a_byte_order_mark() {
        let temp = tempfile::tempdir().unwrap();
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend(real_manifest().to_string().into_bytes());
        let dir = write_instance(temp.path(), "Bom", &bytes);
        assert_eq!(read_instance(&dir).unwrap().minecraft, "1.16.5");
    }

    #[test]
    fn unreadable_json_says_where_without_quoting_values() {
        let temp = tempfile::tempdir().unwrap();
        let dir = write_instance(temp.path(), "Broken", b"{\n  \"name\": \"x\",\n  oops\n}");
        let err = read_instance(&dir).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { path, reason }
                if *path == dir.join("minecraftinstance.json")
                    && reason.to_string() == "JSON 格式无效（第 3 行第 3 列）"),
            "{err:?}"
        );

        let dir = write_instance(
            temp.path(),
            "WrongType",
            b"{\"gameVersion\": \"1.20.1\", \"allocatedMemory\": \"secret\"}",
        );
        let err = read_instance(&dir).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { reason, .. }
                if reason.to_string().ends_with("的取值无效")
                    && !reason.to_string().contains("secret")),
            "{err:?}"
        );
    }

    #[test]
    fn missing_manifest_is_an_io_error() {
        let temp = tempfile::tempdir().unwrap();
        let err = read_instance(temp.path()).unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, source })
                if *path == temp.path().join("minecraftinstance.json")
                    && source.kind() == std::io::ErrorKind::NotFound),
            "{err:?}"
        );
    }

    fn instance_names(source: &ForeignSource) -> Vec<&str> {
        source.instances.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn scans_an_instances_folder_and_its_parent() {
        let temp = tempfile::tempdir().unwrap();
        let minecraft = temp.path().join("curseforge").join("minecraft");
        let instances = minecraft.join("Instances");
        let beta = with(
            with_loader("1.21.1", "neoforge-21.1.77"),
            json!({ "name": "Beta" }),
        );
        write_instance(&instances, "B Pack", beta.to_string().as_bytes());
        write_instance(&instances, "A Pack", real_manifest().to_string().as_bytes());
        let broken = write_instance(
            &instances,
            "C Pack",
            with_loader("1.12.2", "liteloader-x").to_string().as_bytes(),
        );
        // 没有清单的文件夹与散落的文件不是实例。
        fs::create_dir_all(instances.join("Downloads")).unwrap();
        fs::write(instances.join("notes.txt"), b"").unwrap();

        for root in [&instances, &minecraft] {
            let source = scan_root(root).unwrap();
            assert_eq!(source.launcher, ForeignLauncher::CurseForge);
            assert_eq!(source.root, *root);
            assert_eq!(instance_names(&source), ["CreateTogether", "Beta"]);
            assert_eq!(source.instances[1].game_dir, instances.join("B Pack"));
            assert_eq!(
                source.instances[1].loader,
                loader(PackLoaderKind::NeoForge, "21.1.77")
            );
            assert_eq!(
                source.broken,
                vec![ForeignBroken {
                    dir: broken.clone(),
                    reason: FailureReason::ForeignUnsupported {
                        dir: broken.clone(),
                        reason: ForeignUnsupportedReason::CurseforgeLoader {
                            name: "liteloader-x".to_owned(),
                        },
                    },
                }]
            );
        }
    }

    #[test]
    fn scanning_a_missing_folder_fails() {
        let temp = tempfile::tempdir().unwrap();
        let gone = temp.path().join("gone");
        let err = scan_root(&gone).unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if *path == gone),
            "{err:?}"
        );
    }

    #[test]
    fn default_root_is_under_the_user_profile_when_present() {
        let temp = tempfile::tempdir().unwrap();
        assert!(default_roots_in(Some(temp.path().to_owned())).is_empty());

        let instances = temp
            .path()
            .join("curseforge")
            .join("minecraft")
            .join("Instances");
        fs::create_dir_all(&instances).unwrap();
        assert_eq!(default_roots_in(Some(temp.path().to_owned())), [instances]);

        assert!(default_roots_in(None).is_empty());
        assert!(default_roots_in(Some(PathBuf::new())).is_empty());
    }
}
