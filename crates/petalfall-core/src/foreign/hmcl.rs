//! HMCL 为单个版本保存的设置：新格式 `versions/<id>/.hmcl/config/instance-game-settings.json`，旧格式
//! `versions/<id>/hmclversion.cfg`。两种都是 JSON。
//!
//! 新格式里每一项都可以继承 HMCL 的全局预设，只有列在 `overrideProperties` 里的才是这个版本单独设置的。预设
//! 文件不读，继承来的项一律视为没有单独设置。旧格式 `usesGlobal` 为真时整份跟随全局，否则每一项都是这个版本的。
//! HMCL 读到旧文件会转成新文件并留下旧文件，所以两份都在时以新文件为准。

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Map, Number, Value};

use crate::error::{CoreError, Result};

use super::{
    ExpectedType, ForeignInvalidReason, ForeignLaunchSettings, IgnoredReason, IgnoredSetting,
    json_problem,
};

/// 新格式文件相对版本目录的位置。
const INSTANCE_SETTINGS: [&str; 3] = [".hmcl", "config", "instance-game-settings.json"];
/// 旧格式文件名，直接放在版本目录里。
const LEGACY_SETTINGS: &str = "hmclversion.cfg";

/// HMCL 选 Java 的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JavaType {
    Auto,
    /// 按版本号挑一个已安装的 Java。
    Version,
    /// 用户从检测到的 Java 里选的一个。
    Detected,
    Custom,
}

/// 新格式的 `javaType`。
const JAVA_TYPES: [(&str, JavaType); 4] = [
    ("AUTO", JavaType::Auto),
    ("VERSION", JavaType::Version),
    ("DETECTED", JavaType::Detected),
    ("CUSTOM", JavaType::Custom),
];

/// 旧格式的 `javaVersionType`，顺序即旧版本写的序号：0 是改名前的 DEFAULT，与 AUTO 同义。
const LEGACY_JAVA_TYPES: [(&str, JavaType); 5] = [
    ("DEFAULT", JavaType::Auto),
    ("AUTO", JavaType::Auto),
    ("VERSION", JavaType::Version),
    ("DETECTED", JavaType::Detected),
    ("CUSTOM", JavaType::Custom),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowType {
    Windowed,
    Fullscreen,
    Maximized,
}

const WINDOW_TYPES: [(&str, WindowType); 3] = [
    ("WINDOWED", WindowType::Windowed),
    ("FULLSCREEN", WindowType::Fullscreen),
    ("MAXIMIZED", WindowType::Maximized),
];

/// 旧格式的运行目录：游戏目录根、版本目录（隔离）或自定义目录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GameDirType {
    Root,
    Version,
    Custom,
}

/// 顺序即旧版本写的序号。
const GAME_DIR_TYPES: [(&str, GameDirType); 3] = [
    ("ROOT_FOLDER", GameDirType::Root),
    ("VERSION_FOLDER", GameDirType::Version),
    ("CUSTOM", GameDirType::Custom),
];

/// 读到非空值时列为不迁移的键与原因，新格式与旧格式各一份。游戏参数与包装命令落樱没有对应的设置项；启动前后
/// 命令与环境变量有，但只由玩家本人填写。
const NOT_MIGRATED: [(&str, IgnoredReason); 5] = [
    ("gameArguments", IgnoredReason::NoCounterpart),
    ("environmentVariables", IgnoredReason::EnterManually),
    ("commandWrapper", IgnoredReason::NoCounterpart),
    ("preLaunchCommand", IgnoredReason::EnterManually),
    ("postExitCommand", IgnoredReason::EnterManually),
];
const LEGACY_NOT_MIGRATED: [(&str, IgnoredReason); 5] = [
    ("minecraftArgs", IgnoredReason::NoCounterpart),
    ("environmentVariables", IgnoredReason::EnterManually),
    ("wrapper", IgnoredReason::NoCounterpart),
    ("precalledCommand", IgnoredReason::EnterManually),
    ("postExitCommand", IgnoredReason::EnterManually),
];

/// 有新格式读 `version_dir/.hmcl/config/instance-game-settings.json`，否则读 `version_dir/hmclversion.cfg`；都没有为 Ok(None)。
pub(super) fn read_version_settings(
    version_dir: &Path,
) -> Result<Option<(ForeignLaunchSettings, SystemTime)>> {
    let path = INSTANCE_SETTINGS
        .iter()
        .fold(version_dir.to_owned(), |path, part| path.join(part));
    if let Some((object, modified)) = read_object(&path)? {
        let fields = Fields {
            path: &path,
            object: &object,
        };
        return Ok(Some((fields.instance_settings()?, modified)));
    }
    let path = version_dir.join(LEGACY_SETTINGS);
    let Some((object, modified)) = read_object(&path)? else {
        return Ok(None);
    };
    let fields = Fields {
        path: &path,
        object: &object,
    };
    Ok(Some((fields.legacy_settings()?, modified)))
}

/// 读一份 JSON 对象与文件修改时间；文件不在为 `Ok(None)`。
fn read_object(path: &Path) -> Result<Option<(Map<String, Value>, SystemTime)>> {
    let io_error = |source| petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    };
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(source).into()),
    };
    let modified = file
        .metadata()
        .and_then(|meta| meta.modified())
        .map_err(io_error)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    let text =
        String::from_utf8(bytes).map_err(|_| invalid(path, ForeignInvalidReason::NotUtf8))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: Value = serde_json::from_str(text)
        .map_err(|err| invalid(path, ForeignInvalidReason::Json(json_problem(&err))))?;
    match value {
        Value::Object(object) => Ok(Some((object, modified))),
        _ => Err(invalid(path, ForeignInvalidReason::NotObject)),
    }
}

/// 一份设置文件里的键值。取值时缺键与 `null` 都当作没写；类型不对说明文件已损坏，整份报读不出。
struct Fields<'a> {
    path: &'a Path,
    object: &'a Map<String, Value>,
}

impl Fields<'_> {
    /// 新格式：只取 `overrideProperties` 里列出的属性。
    fn instance_settings(&self) -> Result<ForeignLaunchSettings> {
        let overrides = self.overrides()?;
        let own = |key: &str| overrides.contains(key);
        let mut settings = ForeignLaunchSettings::default();
        let ignored = &mut settings.ignored;

        // autoMemory 没有单独设置时取的是预设里的值，读不到；只有它在这里明确为真（自动分配）时才不迁移内存。
        // 缺值按 HMCL 的默认值真处理。
        let auto_memory = own("autoMemory") && self.bool("autoMemory")?.unwrap_or(true);
        if own("maxMemory") && !auto_memory {
            settings.max_memory_mb = self.memory("maxMemory")?;
        }
        if own("minMemory") && self.memory("minMemory")?.is_some() {
            ignored.push(min_memory("minMemory"));
        }

        if own("javaType") {
            settings.java = match self.choice("javaType", &JAVA_TYPES, false, ignored)? {
                // 路径没有单独设置时取的是预设里的路径，读不到。
                Some(JavaType::Custom) if own("customJavaPath") => self.path("customJavaPath")?,
                Some(JavaType::Version) => {
                    ignored.push(java_by_version("javaType"));
                    None
                }
                // 新格式只记所选 Java 的版本号与路径摘要，没有路径。
                Some(JavaType::Detected) => {
                    ignored.push(java_without_path("javaType"));
                    None
                }
                _ => None,
            };
        }

        if own("jvmOptions") {
            settings.jvm_args = self.str("jvmOptions")?.map(str::to_owned);
        }

        if own("windowType") {
            match self.choice("windowType", &WINDOW_TYPES, false, ignored)? {
                Some(WindowType::Windowed) => settings.fullscreen = Some(false),
                Some(WindowType::Fullscreen) => settings.fullscreen = Some(true),
                Some(WindowType::Maximized) => ignored.push(maximized("windowType")),
                None => {}
            }
        }
        // 宽高各自可以继承预设；只单独设置了一边时另一边读不到，整项不迁移。
        if own("width")
            && own("height")
            && let (Some(width), Some(height)) = (self.number("width")?, self.number("height")?)
        {
            settings.resolution = Some((whole(width), whole(height)));
        }

        // 运行目录单独设置且为空时 HMCL 用版本目录运行，即隔离；没有单独设置时取预设，读不到。
        if own("runningDirectory") {
            match self.str("runningDirectory")? {
                Some(dir) if !dir.trim().is_empty() => {
                    ignored.push(custom_running_dir("runningDirectory"))
                }
                _ => settings.isolation = Some(true),
            }
        }

        for (key, reason) in NOT_MIGRATED {
            if own(key) && self.non_blank(key)? {
                ignored.push(not_migrated(key, reason));
            }
        }
        Ok(settings)
    }

    /// 旧格式：`usesGlobal` 为真时整份跟随全局，返回空设置。
    fn legacy_settings(&self) -> Result<ForeignLaunchSettings> {
        let mut settings = ForeignLaunchSettings::default();
        if self.bool("usesGlobal")?.unwrap_or(false) {
            return Ok(settings);
        }
        let ignored = &mut settings.ignored;

        settings.isolation = match self.choice("gameDirType", &GAME_DIR_TYPES, true, ignored)? {
            Some(GameDirType::Root) => Some(false),
            Some(GameDirType::Version) => Some(true),
            Some(GameDirType::Custom) => {
                ignored.push(custom_running_dir("gameDirType"));
                None
            }
            None => None,
        };

        settings.java = self.legacy_java(ignored)?;
        settings.jvm_args = self.str("javaArgs")?.map(str::to_owned);

        // autoMemory 缺省为真（HMCL 的默认值），为真时 maxMemory 不生效。
        if !self.bool("autoMemory")?.unwrap_or(true) {
            settings.max_memory_mb = self.memory("maxMemory")?;
        }
        if self.memory("minMemory")?.is_some() {
            ignored.push(min_memory("minMemory"));
        }

        settings.fullscreen = self.bool("fullscreen")?;
        // 宽高写 0 是没有设置。
        if let (Some(width), Some(height)) = (self.number("width")?, self.number("height")?)
            && width > 0.0
            && height > 0.0
        {
            settings.resolution = Some((whole(width), whole(height)));
        }

        for (key, reason) in LEGACY_NOT_MIGRATED {
            if self.non_blank(key)? {
                ignored.push(not_migrated(key, reason));
            }
        }
        Ok(settings)
    }

    /// 有 `javaVersionType` 时以它为准（序号或名字）。更早的版本只有 `java`：`Default`、`Auto` 为自动，`Custom` 为
    /// 自定义，其余是按版本号从检测到的 Java 里选中的一个，选中的路径记在 `defaultJavaPath`。
    fn legacy_java(&self, ignored: &mut Vec<IgnoredSetting>) -> Result<Option<PathBuf>> {
        let (key, java_type) = if self.value("javaVersionType").is_some() {
            let java_type = self.choice("javaVersionType", &LEGACY_JAVA_TYPES, true, ignored)?;
            ("javaVersionType", java_type)
        } else {
            let java_type = match self.str("java")? {
                None | Some("" | "Default" | "Auto") => JavaType::Auto,
                Some("Custom") => JavaType::Custom,
                Some(_) => JavaType::Detected,
            };
            ("java", Some(java_type))
        };
        Ok(match java_type {
            Some(JavaType::Custom) => self.path("javaDir")?,
            Some(JavaType::Detected) => {
                let path = self.path("defaultJavaPath")?;
                if path.is_none() {
                    ignored.push(java_without_path(key));
                }
                path
            }
            Some(JavaType::Version) => {
                ignored.push(java_by_version(key));
                None
            }
            Some(JavaType::Auto) | None => None,
        })
    }

    /// `overrideProperties`：字符串数组，缺省为空。
    fn overrides(&self) -> Result<HashSet<&str>> {
        const KEY: &str = "overrideProperties";
        match self.object.get(KEY) {
            None | Some(Value::Null) => Ok(HashSet::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .ok_or_else(|| self.wrong_type(KEY, ExpectedType::StringArray))
                })
                .collect(),
            Some(_) => Err(self.wrong_type(KEY, ExpectedType::StringArray)),
        }
    }

    fn value(&self, key: &str) -> Option<&Value> {
        self.object.get(key).filter(|value| !value.is_null())
    }

    fn bool(&self, key: &str) -> Result<Option<bool>> {
        self.value(key)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| self.wrong_type(key, ExpectedType::Bool))
            })
            .transpose()
    }

    fn str(&self, key: &str) -> Result<Option<&str>> {
        self.value(key)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| self.wrong_type(key, ExpectedType::String))
            })
            .transpose()
    }

    fn number(&self, key: &str) -> Result<Option<f64>> {
        self.value(key)
            .map(|value| {
                value
                    .as_number()
                    .and_then(Number::as_f64)
                    .ok_or_else(|| self.wrong_type(key, ExpectedType::Number))
            })
            .transpose()
    }

    fn non_blank(&self, key: &str) -> Result<bool> {
        Ok(self.str(key)?.is_some_and(|text| !text.trim().is_empty()))
    }

    /// 非空的路径。不去首尾空白：路径原样交给映射去查文件在不在。
    fn path(&self, key: &str) -> Result<Option<PathBuf>> {
        Ok(self
            .str(key)?
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from))
    }

    /// 内存（MB）。不大于 0 时 HMCL 改用它自己估算的值，视为没有设置。
    fn memory(&self, key: &str) -> Result<Option<u32>> {
        Ok(self.number(key)?.filter(|&mb| mb > 0.0).map(whole))
    }

    /// 枚举项：名字不分大小写；`ordinals` 为真时也认序号（旧格式里更早的版本写序号）。认不出的取值记为不迁移，
    /// 不把整份文件当作读不出：HMCL 以后加的取值落樱不认识，其余各项照样能迁移。
    fn choice<T: Copy>(
        &self,
        key: &str,
        table: &[(&str, T)],
        ordinals: bool,
        ignored: &mut Vec<IgnoredSetting>,
    ) -> Result<Option<T>> {
        let Some(value) = self.value(key) else {
            return Ok(None);
        };
        let found = match value {
            Value::String(name) => table
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
                .map(|&(_, item)| item),
            Value::Number(index) if ordinals => index
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| table.get(index))
                .map(|&(_, item)| item),
            Value::Number(_) => None,
            _ => return Err(self.wrong_type(key, ExpectedType::StringOrNumber)),
        };
        if found.is_none() {
            let shown = match value {
                Value::String(name) => name.clone(),
                other => other.to_string(),
            };
            ignored.push(IgnoredSetting {
                key: key.to_owned(),
                reason: IgnoredReason::HmclUnknownValue { value: shown },
            });
        }
        Ok(found)
    }

    fn wrong_type(&self, key: &str, expected: ExpectedType) -> CoreError {
        invalid(
            self.path,
            ForeignInvalidReason::WrongType {
                key: key.to_owned(),
                expected,
            },
        )
    }
}

/// 取最近的整数：HMCL 启动时同样四舍五入。`as` 越界时取边界值，负数为 0，过大为 `u32::MAX`，交给映射按范围判断。
fn whole(value: f64) -> u32 {
    value.round() as u32
}

fn invalid(path: &Path, reason: ForeignInvalidReason) -> CoreError {
    CoreError::ForeignInstanceInvalid {
        path: path.to_owned(),
        reason,
    }
}

fn not_migrated(key: &str, reason: IgnoredReason) -> IgnoredSetting {
    IgnoredSetting {
        key: key.to_owned(),
        reason,
    }
}

fn min_memory(key: &str) -> IgnoredSetting {
    not_migrated(key, IgnoredReason::MaxMemoryOnly)
}

fn maximized(key: &str) -> IgnoredSetting {
    not_migrated(key, IgnoredReason::MaximizedWindow)
}

fn custom_running_dir(key: &str) -> IgnoredSetting {
    not_migrated(key, IgnoredReason::CustomRunningDir)
}

fn java_by_version(key: &str) -> IgnoredSetting {
    not_migrated(key, IgnoredReason::HmclJavaByVersion)
}

fn java_without_path(key: &str) -> IgnoredSetting {
    not_migrated(key, IgnoredReason::HmclJavaPathUnsaved)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    /// 临时游戏目录里的一个版本目录。
    struct Version {
        _temp: tempfile::TempDir,
        dir: PathBuf,
    }

    impl Version {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("versions").join("1.20.1-Fabric");
            fs::create_dir_all(&dir).unwrap();
            Self { _temp: temp, dir }
        }

        fn instance_file(&self) -> PathBuf {
            self.dir
                .join(".hmcl")
                .join("config")
                .join("instance-game-settings.json")
        }

        fn legacy_file(&self) -> PathBuf {
            self.dir.join("hmclversion.cfg")
        }

        fn write_instance(&self, value: Value) {
            write(&self.instance_file(), &value);
        }

        fn write_legacy(&self, value: Value) {
            write(&self.legacy_file(), &value);
        }

        fn read(&self) -> ForeignLaunchSettings {
            read_version_settings(&self.dir).unwrap().unwrap().0
        }
    }

    fn write(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    }

    fn ignored(key: &str, reason: IgnoredReason) -> IgnoredSetting {
        not_migrated(key, reason)
    }

    fn invalid_reason(version: &Version, expected_path: &Path) -> String {
        match read_version_settings(&version.dir) {
            Err(CoreError::ForeignInstanceInvalid { path, reason }) => {
                assert_eq!(path, expected_path);
                reason.to_string()
            }
            other => panic!("期望 ForeignInstanceInvalid，得到 {other:?}"),
        }
    }

    /// HMCL 新格式文件的样子：每一项都写出来，`overrideProperties` 决定哪些是这个版本自己的。
    fn instance_file(overrides: &[&str], values: Value) -> Value {
        let mut file = json!({
            "$schema": "https://schemas.glavo.site/hmcl/instance-game-settings/1.0.1",
            "parent": "game-settings-preset:0f8fad5b-d9cb-469f-a165-70867728950e",
            "icon": "FABRIC",
            "overrideProperties": overrides,
            "javaType": "AUTO",
            "customJavaPath": "",
            "jvmOptions": "",
            "autoMemory": true,
            "maxMemory": 4096,
            "windowType": "WINDOWED",
            "width": 854.0,
            "height": 480.0,
            "runningDirectory": "",
            "gameArguments": "",
            "environmentVariables": "",
            "commandWrapper": "",
            "preLaunchCommand": "",
            "postExitCommand": "",
        });
        let object = file.as_object_mut().unwrap();
        for (key, value) in values.as_object().unwrap() {
            object.insert(key.clone(), value.clone());
        }
        file
    }

    /// HMCL 旧格式文件的样子（`hmclversion.cfg`）。
    fn legacy_file(values: Value) -> Value {
        let mut file = json!({
            "usesGlobal": false,
            "javaArgs": "",
            "minecraftArgs": "",
            "maxMemory": 2048,
            "autoMemory": true,
            "permSize": "",
            "width": 854,
            "height": 480,
            "javaDir": "",
            "precalledCommand": "",
            "serverIp": "",
            "java": "Default",
            "wrapper": "",
            "fullscreen": false,
            "noJVMArgs": false,
            "notCheckGame": false,
            "notCheckJVM": false,
            "showLogs": false,
            "gameDir": "",
            "launcherVisibility": 1,
            "processPriority": 2,
            "gameDirType": 1,
            "defaultJavaPath": "",
        });
        let object = file.as_object_mut().unwrap();
        for (key, value) in values.as_object().unwrap() {
            object.insert(key.clone(), value.clone());
        }
        file
    }

    #[test]
    fn no_settings_file_is_none() {
        let version = Version::new();
        assert!(read_version_settings(&version.dir).unwrap().is_none());
    }

    #[test]
    fn instance_file_takes_only_overridden_properties() {
        let version = Version::new();
        version.write_instance(instance_file(
            &[
                "maxMemory",
                "autoMemory",
                "javaType",
                "customJavaPath",
                "windowType",
                "width",
                "height",
            ],
            json!({
                "autoMemory": false,
                "maxMemory": 6144,
                "javaType": "CUSTOM",
                "customJavaPath": "C:\\Program Files\\Zulu\\zulu-17\\bin\\javaw.exe",
                "windowType": "FULLSCREEN",
                "width": 1600.4,
                "height": 899.5,
                // 下面几项有值但继承自预设，不迁移，也不列为不迁移。
                "jvmOptions": "-XX:+UseG1GC",
                "minMemory": 1024,
                "gameArguments": "--demo",
                "runningDirectory": "D:\\worlds",
            }),
        ));
        assert_eq!(
            version.read(),
            ForeignLaunchSettings {
                max_memory_mb: Some(6144),
                java: Some(PathBuf::from(
                    r"C:\Program Files\Zulu\zulu-17\bin\javaw.exe"
                )),
                resolution: Some((1600, 900)),
                fullscreen: Some(true),
                ..Default::default()
            }
        );
    }

    #[test]
    fn instance_file_without_overrides_migrates_nothing() {
        let version = Version::new();
        let mut file = instance_file(&[], json!({ "maxMemory": 8192, "autoMemory": false }));
        file.as_object_mut().unwrap().remove("overrideProperties");
        version.write_instance(file);
        assert_eq!(version.read(), ForeignLaunchSettings::default());
    }

    #[test]
    fn instance_file_memory_follows_auto_memory_only_when_overridden() {
        let read = |overrides: &[&str], auto_memory: bool| {
            let version = Version::new();
            version.write_instance(instance_file(
                overrides,
                json!({ "autoMemory": auto_memory, "maxMemory": 3000 }),
            ));
            version.read().max_memory_mb
        };
        assert_eq!(read(&["maxMemory", "autoMemory"], true), None);
        assert_eq!(read(&["maxMemory", "autoMemory"], false), Some(3000));
        // 自动分配没有单独设置（预设里的值读不到）时，单独设置的最大内存照样迁移。
        assert_eq!(read(&["maxMemory"], true), Some(3000));
        assert_eq!(read(&["autoMemory"], false), None);
    }

    #[test]
    fn instance_file_isolation_cases() {
        let read = |overrides: &[&str], dir: &str| {
            let version = Version::new();
            version.write_instance(instance_file(overrides, json!({ "runningDirectory": dir })));
            version.read()
        };
        // 单独设置且为空：在版本目录里运行。
        let settings = read(&["runningDirectory"], "");
        assert_eq!(settings.isolation, Some(true));
        assert!(settings.ignored.is_empty());
        // 单独设置了自定义目录。
        let settings = read(&["runningDirectory"], "D:\\mc\\shared");
        assert_eq!(settings.isolation, None);
        assert_eq!(
            settings.ignored,
            vec![ignored("runningDirectory", IgnoredReason::CustomRunningDir)]
        );
        // 没有单独设置：取预设，读不到。
        let settings = read(&[], "");
        assert_eq!(settings.isolation, None);
        assert!(settings.ignored.is_empty());
    }

    #[test]
    fn instance_file_lists_what_is_not_migrated() {
        let version = Version::new();
        version.write_instance(instance_file(
            &[
                "javaType",
                "minMemory",
                "windowType",
                "jvmOptions",
                "gameArguments",
                "environmentVariables",
                "commandWrapper",
                "preLaunchCommand",
                "postExitCommand",
            ],
            json!({
                "javaType": "DETECTED",
                "detectedJava": { "version": "21.0.5", "pathHash": "9f2c" },
                "minMemory": 1024,
                "windowType": "MAXIMIZED",
                "jvmOptions": "  -Xss4M ",
                "gameArguments": "--quickPlayPath x",
                "environmentVariables": "A=1",
                "commandWrapper": "prime-run",
                "preLaunchCommand": "echo start",
                "postExitCommand": " ",
            }),
        ));
        assert_eq!(
            version.read(),
            ForeignLaunchSettings {
                jvm_args: Some("  -Xss4M ".to_owned()),
                ignored: vec![
                    ignored("minMemory", IgnoredReason::MaxMemoryOnly),
                    ignored("javaType", IgnoredReason::HmclJavaPathUnsaved),
                    ignored("windowType", IgnoredReason::MaximizedWindow),
                    ignored("gameArguments", IgnoredReason::NoCounterpart),
                    ignored("environmentVariables", IgnoredReason::EnterManually),
                    ignored("commandWrapper", IgnoredReason::NoCounterpart),
                    ignored("preLaunchCommand", IgnoredReason::EnterManually),
                ],
                ..Default::default()
            }
        );
    }

    #[test]
    fn instance_file_java_types() {
        let read = |overrides: &[&str], java_type: &str| {
            let version = Version::new();
            version.write_instance(instance_file(
                overrides,
                json!({ "javaType": java_type, "customJavaPath": "C:\\jdk\\bin\\javaw.exe" }),
            ));
            version.read()
        };
        let custom = read(&["javaType", "customJavaPath"], "CUSTOM");
        assert_eq!(custom.java, Some(PathBuf::from(r"C:\jdk\bin\javaw.exe")));
        // 路径继承自预设时读不到。
        assert_eq!(read(&["javaType"], "CUSTOM").java, None);
        assert_eq!(read(&["javaType", "customJavaPath"], "AUTO").java, None);
        let by_version = read(&["javaType"], "VERSION");
        assert_eq!(by_version.java, None);
        assert_eq!(
            by_version.ignored,
            vec![ignored("javaType", IgnoredReason::HmclJavaByVersion)]
        );
        let unknown = read(&["javaType"], "BUNDLED");
        assert_eq!(unknown.java, None);
        assert_eq!(
            unknown.ignored,
            vec![ignored(
                "javaType",
                IgnoredReason::HmclUnknownValue {
                    value: "BUNDLED".to_owned()
                }
            )]
        );
    }

    #[test]
    fn instance_file_wins_over_legacy_file_and_reports_its_own_time() {
        let version = Version::new();
        version.write_legacy(legacy_file(
            json!({ "autoMemory": false, "maxMemory": 2048 }),
        ));
        version.write_instance(instance_file(
            &["maxMemory", "autoMemory"],
            json!({ "autoMemory": false, "maxMemory": 8192 }),
        ));
        let legacy_time = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000);
        let instance_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for (path, time) in [
            (version.legacy_file(), legacy_time),
            (version.instance_file(), instance_time),
        ] {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let (settings, modified) = read_version_settings(&version.dir).unwrap().unwrap();
        assert_eq!(settings.max_memory_mb, Some(8192));
        assert_eq!(modified, instance_time);

        fs::remove_file(version.instance_file()).unwrap();
        let (settings, modified) = read_version_settings(&version.dir).unwrap().unwrap();
        assert_eq!(settings.max_memory_mb, Some(2048));
        assert_eq!(modified, legacy_time);
    }

    #[test]
    fn legacy_file_maps_each_setting() {
        let version = Version::new();
        version.write_legacy(legacy_file(json!({
            "javaArgs": "-XX:+UseG1GC -Xss4M",
            "autoMemory": false,
            "maxMemory": 5120,
            "minMemory": 1024,
            "width": 1920,
            "height": 1080,
            "fullscreen": true,
            "gameDirType": "VERSION_FOLDER",
            "minecraftArgs": "--server example.org",
            "wrapper": "",
        })));
        assert_eq!(
            version.read(),
            ForeignLaunchSettings {
                isolation: Some(true),
                max_memory_mb: Some(5120),
                jvm_args: Some("-XX:+UseG1GC -Xss4M".to_owned()),
                resolution: Some((1920, 1080)),
                fullscreen: Some(true),
                ignored: vec![
                    ignored("minMemory", IgnoredReason::MaxMemoryOnly),
                    ignored("minecraftArgs", IgnoredReason::NoCounterpart),
                ],
                ..Default::default()
            }
        );
    }

    #[test]
    fn legacy_file_auto_memory_and_unset_window() {
        let version = Version::new();
        version.write_legacy(legacy_file(
            json!({ "maxMemory": 8192, "width": 0, "height": 0 }),
        ));
        let settings = version.read();
        // autoMemory 为真（样例里的默认）时 maxMemory 不生效。
        assert_eq!(settings.max_memory_mb, None);
        assert_eq!(settings.resolution, None);

        let mut file = legacy_file(json!({ "maxMemory": 8192 }));
        file.as_object_mut().unwrap().remove("autoMemory");
        version.write_legacy(file);
        assert_eq!(version.read().max_memory_mb, None);
    }

    #[test]
    fn legacy_game_dir_type_by_name_or_ordinal() {
        let read = |game_dir_type: Value| {
            let version = Version::new();
            version.write_legacy(legacy_file(json!({
                "gameDirType": game_dir_type,
                "gameDir": "D:\\mc\\shared",
            })));
            version.read()
        };
        for (value, isolation) in [
            (json!(0), Some(false)),
            (json!("ROOT_FOLDER"), Some(false)),
            (json!(1), Some(true)),
            (json!("version_folder"), Some(true)),
        ] {
            let settings = read(value.clone());
            assert_eq!(settings.isolation, isolation, "{value}");
            assert!(settings.ignored.is_empty(), "{value}");
        }
        for value in [json!(2), json!("CUSTOM")] {
            let settings = read(value.clone());
            assert_eq!(settings.isolation, None, "{value}");
            assert_eq!(
                settings.ignored,
                vec![ignored("gameDirType", IgnoredReason::CustomRunningDir)],
                "{value}"
            );
        }
        let settings = read(json!(7));
        assert_eq!(settings.isolation, None);
        assert_eq!(
            settings.ignored,
            vec![ignored(
                "gameDirType",
                IgnoredReason::HmclUnknownValue {
                    value: "7".to_owned()
                }
            )]
        );
    }

    #[test]
    fn legacy_uses_global_migrates_nothing_but_still_counts() {
        let version = Version::new();
        version.write_legacy(legacy_file(json!({
            "usesGlobal": true,
            "autoMemory": false,
            "maxMemory": 8192,
            "javaArgs": "-Xss4M",
            "minecraftArgs": "--demo",
            "gameDirType": "VERSION_FOLDER",
        })));
        assert_eq!(version.read(), ForeignLaunchSettings::default());
    }

    #[test]
    fn legacy_java_in_each_spelling() {
        let read = |values: Value| {
            let version = Version::new();
            let mut file = legacy_file(json!({
                "javaDir": "C:\\jdk-17\\bin\\javaw.exe",
                "defaultJavaPath": "C:\\jre-8\\bin\\javaw.exe",
            }));
            let object = file.as_object_mut().unwrap();
            for (key, value) in values.as_object().unwrap() {
                object.insert(key.clone(), value.clone());
            }
            version.write_legacy(file);
            version.read()
        };
        let custom = Some(PathBuf::from(r"C:\jdk-17\bin\javaw.exe"));
        let detected = Some(PathBuf::from(r"C:\jre-8\bin\javaw.exe"));

        // 序号：0 DEFAULT、1 AUTO、2 VERSION、3 DETECTED、4 CUSTOM。
        assert_eq!(read(json!({ "javaVersionType": 4 })).java, custom);
        assert_eq!(read(json!({ "javaVersionType": 3 })).java, detected);
        assert_eq!(read(json!({ "javaVersionType": 0 })).java, None);
        // 名字，不分大小写。
        assert_eq!(read(json!({ "javaVersionType": "custom" })).java, custom);
        assert_eq!(read(json!({ "javaVersionType": "AUTO" })).java, None);
        let by_version = read(json!({ "javaVersionType": "VERSION", "java": "17" }));
        assert_eq!(by_version.java, None);
        assert_eq!(
            by_version.ignored,
            vec![ignored("javaVersionType", IgnoredReason::HmclJavaByVersion)]
        );
        // 有 javaVersionType 时不看更早的 java。
        assert_eq!(
            read(json!({ "javaVersionType": "AUTO", "java": "Custom" })).java,
            None
        );

        // 更早的 java。
        assert_eq!(read(json!({ "java": "Custom" })).java, custom);
        assert_eq!(read(json!({ "java": "Default" })).java, None);
        assert_eq!(read(json!({ "java": "Auto" })).java, None);
        assert_eq!(read(json!({ "java": "1.8.0_381" })).java, detected);
        let no_path = read(json!({ "java": "1.8.0_381", "defaultJavaPath": "" }));
        assert_eq!(no_path.java, None);
        assert_eq!(
            no_path.ignored,
            vec![ignored("java", IgnoredReason::HmclJavaPathUnsaved)]
        );
    }

    #[test]
    fn unreadable_files_are_invalid() {
        let version = Version::new();
        let path = version.instance_file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        fs::write(&path, b"{\"maxMemory\": 4096,\n").unwrap();
        assert!(
            invalid_reason(&version, &path).starts_with("JSON 格式无效（第 2 行"),
            "{}",
            invalid_reason(&version, &path)
        );

        fs::write(&path, b"[1, 2]").unwrap();
        assert_eq!(invalid_reason(&version, &path), "内容不是 JSON 对象");

        fs::write(&path, b"{\"maxMemory\": \xb4\xf3}").unwrap();
        assert_eq!(invalid_reason(&version, &path), "文件不是 UTF-8 编码的文本");

        write(
            &path,
            &instance_file(&["maxMemory"], json!({ "maxMemory": "4096" })),
        );
        assert_eq!(invalid_reason(&version, &path), "maxMemory 应为数字");

        write(&path, &json!({ "overrideProperties": "maxMemory" }));
        assert_eq!(
            invalid_reason(&version, &path),
            "overrideProperties 应为字符串数组"
        );

        // 新文件读不出时不退回旧文件。
        version.write_legacy(legacy_file(json!({})));
        assert_eq!(
            invalid_reason(&version, &path),
            "overrideProperties 应为字符串数组"
        );

        fs::remove_file(&path).unwrap();
        version.write_legacy(legacy_file(json!({ "usesGlobal": "no" })));
        assert_eq!(
            invalid_reason(&version, &version.legacy_file()),
            "usesGlobal 应为布尔值"
        );
    }

    #[test]
    fn byte_order_mark_is_tolerated() {
        let version = Version::new();
        let mut bytes = "\u{feff}".as_bytes().to_vec();
        bytes.extend(
            serde_json::to_vec(&legacy_file(
                json!({ "autoMemory": false, "maxMemory": 4096 }),
            ))
            .unwrap(),
        );
        fs::write(version.legacy_file(), bytes).unwrap();
        assert_eq!(version.read().max_memory_mb, Some(4096));
    }
}
