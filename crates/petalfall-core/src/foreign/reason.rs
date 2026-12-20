//! 从其他启动器读取、导入时给人看的原因：种类加参数。`Display` 是简体中文的一句，用于报错原文与日志；界面按种类与参数
//! 用当前语言写出同一句（`app/src/copy/backend-reasons.ts`），改一处就要改另一处。

use std::fmt;
use std::path::PathBuf;

use petalfall_base::brand::APP_NAME;
use petalfall_version::UnsafePath;
use serde::Serialize;

use crate::failure::display_path;

/// 一项设置读到了却不迁移的原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IgnoredReason {
    #[error("{APP_NAME}没有对应的设置项")]
    NoCounterpart,
    /// 启动前后命令与环境变量：会在玩家电脑上执行或影响游戏进程，只由玩家本人填写，不从别处带进来。
    #[error("不自动导入，可在实例设置中自行填写")]
    EnterManually,
    #[error("{APP_NAME}只设置最大内存")]
    MaxMemoryOnly,
    #[error("{APP_NAME}不支持以最大化窗口启动")]
    MaximizedWindow,
    #[error("{APP_NAME}不支持自定义运行目录")]
    CustomRunningDir,
    #[error("取值无效")]
    InvalidValue,
    /// PCL 强制指定的 Java 记在别的文件里。
    #[error("PCL 将此项保存在其他文件中，{APP_NAME}无法读取")]
    PclJavaElsewhere,
    /// HMCL 以后加的取值。`value` 是文件里的原样。
    #[error("无法识别 HMCL 中的取值 {value}")]
    HmclUnknownValue { value: String },
    #[error("HMCL 按版本号选择 Java，{APP_NAME}没有对应的设置项")]
    HmclJavaByVersion,
    #[error("HMCL 未保存所选 Java 的路径")]
    HmclJavaPathUnsaved,
    #[error("最大内存为 0 MB")]
    ZeroMemory,
    #[error("Java 路径不是绝对路径：{path}")]
    JavaNotAbsolute {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
    },
    #[error("未找到 {path}")]
    JavaNotFound {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
    },
    /// 指定的是文件夹，里面没有 Java。
    #[error("{path} 中未找到 Java")]
    JavaNotInFolder {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
    },
    #[error("{path} 不是 Java 可执行文件")]
    NotJava {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
    },
    #[error("窗口大小 {width} × {height} 超出{APP_NAME}允许的范围")]
    WindowOutOfRange { width: u32, height: u32 },
}

/// 来源里有、落樱不导入的一个组件。`name` 是来源启动器里的组件名，没有时是它的 uid。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnsupportedComponent {
    /// 组件本身不认识（如 OptiFine、LiteLoader）。
    #[error("{name}")]
    Component { name: String },
    /// 组件认识，玩家对它的自定义修改（`patches/<uid>.json`）不导入。
    #[error("{name} 的自定义修改")]
    Customized { name: String },
}

/// JSON 哪里读不懂。只说出错的种类与位置，见 [`super::json_problem`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JsonProblem {
    pub fault: JsonFault,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonFault {
    /// 写法合法，取值的类型或形状不对。
    Value,
    /// 写法不合法，或没写完。
    Syntax,
}

impl fmt::Display for JsonProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            fault,
            line,
            column,
        } = self;
        match fault {
            JsonFault::Value => write!(f, "第 {line} 行第 {column} 列的取值无效"),
            JsonFault::Syntax => write!(f, "JSON 格式无效（第 {line} 行第 {column} 列）"),
        }
    }
}

/// HMCL 的一项设置应是什么类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedType {
    #[error("布尔值")]
    Bool,
    #[error("数字")]
    Number,
    #[error("字符串")]
    String,
    #[error("字符串或数字")]
    StringOrNumber,
    #[error("字符串数组")]
    StringArray,
}

/// 来源的文件读不懂的原因。不照抄文件内容；带着的 `error` 是解析库或 SQLite 的原文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForeignInvalidReason {
    #[error("文件不是 UTF-8 编码的文本")]
    NotUtf8,
    #[error("{0}")]
    Json(JsonProblem),
    #[error("内容不是 JSON 对象")]
    NotObject,
    /// 以下五种是 PCL 的 Setup.ini 里一项的取值不对，`key` 是键名。
    #[error("{key} 的值超出范围")]
    OutOfRange { key: String },
    #[error("{key} 的值不是整数")]
    NotInteger { key: String },
    #[error("{key} 的值不是 True 或 False")]
    NotTrueFalse { key: String },
    #[error("{key} 不是有效的 JSON：{error}")]
    ValueNotJson { key: String, error: String },
    #[error("{key} 中没有 Java 路径")]
    NoJavaPath { key: String },
    /// HMCL 的一项设置类型不对。
    #[error("{key} 应为{expected}")]
    WrongType { key: String, expected: ExpectedType },
    /// mmc-pack.json 的 formatVersion 不是 1。
    #[error("只支持格式版本 1")]
    PackFormat,
    #[error("缺少 Minecraft 组件")]
    NoMinecraft,
    #[error("缺少 {uid} 的版本号")]
    NoComponentVersion { uid: String },
    #[error("{uid} 的版本号「{version}」无效：{problem}")]
    UnsafeComponentVersion {
        uid: String,
        version: String,
        problem: UnsafePath,
    },
    #[error("游戏版本号「{version}」无效：{problem}")]
    UnsafeGameVersion {
        version: String,
        problem: UnsafePath,
    },
    /// CurseForge 的 baseModLoader 写了却没有名字。
    #[error("baseModLoader.name 为空")]
    NoLoaderName,
    #[error("加载器 {loader} 缺少版本号")]
    NoLoaderVersion { loader: String },
    #[error("加载器 {loader} 的版本号「{version}」无效：{problem}")]
    UnsafeLoaderVersion {
        loader: String,
        version: String,
        problem: UnsafePath,
    },
    /// Modrinth App 的库打不开，多半是它正开着。
    #[error("无法以只读方式打开（{error}）。请关闭 Modrinth App 后重试")]
    DbUnopened { error: String },
    /// 库被 Modrinth App 锁着。
    #[error("无法读取实例库（{error}）。请关闭 Modrinth App 后重试")]
    DbLocked { error: String },
    /// 不是 SQLite 库，或表结构对不上。
    #[error("无法读取实例库（{error}）")]
    DbUnreadable { error: String },
    #[error("无法识别 Modrinth App 的数据格式")]
    DbUnknown,
    #[error("实例文件夹名无效：{name}")]
    UnsafeFolderName { name: String },
    #[error("实例缺少游戏版本")]
    NoInstanceGameVersion,
    #[error("实例缺少加载器版本")]
    NoInstanceLoaderVersion,
    #[error("加载器版本号「{version}」无效：{problem}")]
    UnsafeInstanceLoaderVersion {
        version: String,
        problem: UnsafePath,
    },
    /// Modrinth App 库里这个实例的启动设置读不懂。
    #[error("实例的启动设置无效（{0}）")]
    LaunchSettings(JsonProblem),
}

/// 读得懂但导入不了，或文件夹里认不出实例的原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForeignUnsupportedReason {
    #[error("未识别出其他启动器的实例")]
    Unrecognized,
    #[error("路径不是绝对路径")]
    NotAbsolute,
    #[error("Modrinth App 的实例须按设置目录与实例文件夹名读取")]
    ModrinthByFolder,
    #[error("官方启动器的安装配置须按配置文件与配置名读取")]
    OfficialByFolder,
    #[error("缺少游戏版本")]
    NoGameVersion,
    /// CurseForge 实例的加载器，`name` 带版本号（如 `liteloader-1.12.2`）。
    #[error("不支持加载器 {name}")]
    CurseforgeLoader { name: String },
    /// Modrinth App 实例的加载器，`name` 是它库里的写法。
    #[error("不支持的加载器：{name}")]
    ModrinthLoader { name: String },
    /// Prism、MultiMC 实例里借用 Forge、Fabric 组件的加载器，`name` 是加载器名（Cleanroom、Legacy Fabric、Ornithe、
    /// Babric）。
    #[error("不支持加载器 {name}")]
    PrismLoader { name: String },
    /// Prism、MultiMC 的旧式实例。
    #[error("不支持此类实例")]
    InstanceType,
    #[error("实例同时使用了多个加载器：{}", names.join("、"))]
    SeveralLoaders { names: Vec<String> },
    #[error("Modrinth App 中未找到此实例")]
    NotInModrinth,
    #[error("官方启动器中未找到此安装配置")]
    ProfileNotFound,
    #[error("Modrinth App 中尚未安装完成")]
    NotInstalled,
    #[error("实例文件夹不存在")]
    NoInstanceFolder,
    #[error("实例文件夹中的 {name} 与新实例的版本文件同名。请使用其他实例名称")]
    VersionFileName { name: String },
    /// 选的是 PCL、HMCL 这类启动器的游戏目录（`launcher_profiles.json` 是它们为 Forge 安装器放的，或没有这个文件、
    /// `versions/` 下却有版本）：按游戏目录打开，不从这里导入。
    #[error(
        "此文件夹是其他启动器的游戏目录。请在「游戏目录」中切换到或添加此文件夹，其中的版本将直接作为实例显示"
    )]
    GameDirectory,
    /// 本该按 [`Self::GameDirectory`] 报的文件夹就是落樱当前的游戏目录：其中的版本已在实例库里。
    #[error("此文件夹已是{APP_NAME}的当前游戏目录，其中的版本已显示在实例库中")]
    CurrentGameDirectory,
    /// 本该按 [`Self::GameDirectory`] 报的文件夹已添加为落樱的游戏目录、此刻没在用：切换过去即可。
    #[error(
        "此文件夹已是{APP_NAME}的游戏目录。请在「游戏目录」中切换到此文件夹，其中的版本将直接作为实例显示"
    )]
    AddedGameDirectory,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn check<T: Serialize + fmt::Display>(cases: Vec<(T, &str, Value)>) {
        for (reason, text, wire) in cases {
            assert_eq!(reason.to_string(), text);
            assert_eq!(serde_json::to_value(&reason).unwrap(), wire, "{text}");
        }
    }

    #[test]
    fn ignored_settings_say_why_and_carry_parameters() {
        use IgnoredReason::*;
        let java = PathBuf::from(r"C:\Java\javaw.exe");
        check(vec![
            (
                NoCounterpart,
                "落樱没有对应的设置项",
                json!({ "kind": "no_counterpart" }),
            ),
            (
                EnterManually,
                "不自动导入，可在实例设置中自行填写",
                json!({ "kind": "enter_manually" }),
            ),
            (
                MaxMemoryOnly,
                "落樱只设置最大内存",
                json!({ "kind": "max_memory_only" }),
            ),
            (
                MaximizedWindow,
                "落樱不支持以最大化窗口启动",
                json!({ "kind": "maximized_window" }),
            ),
            (
                CustomRunningDir,
                "落樱不支持自定义运行目录",
                json!({ "kind": "custom_running_dir" }),
            ),
            (InvalidValue, "取值无效", json!({ "kind": "invalid_value" })),
            (
                PclJavaElsewhere,
                "PCL 将此项保存在其他文件中，落樱无法读取",
                json!({ "kind": "pcl_java_elsewhere" }),
            ),
            (
                HmclUnknownValue {
                    value: "BUNDLED".into(),
                },
                "无法识别 HMCL 中的取值 BUNDLED",
                json!({ "kind": "hmcl_unknown_value", "value": "BUNDLED" }),
            ),
            (
                HmclJavaByVersion,
                "HMCL 按版本号选择 Java，落樱没有对应的设置项",
                json!({ "kind": "hmcl_java_by_version" }),
            ),
            (
                HmclJavaPathUnsaved,
                "HMCL 未保存所选 Java 的路径",
                json!({ "kind": "hmcl_java_path_unsaved" }),
            ),
            (
                ZeroMemory,
                "最大内存为 0 MB",
                json!({ "kind": "zero_memory" }),
            ),
            (
                JavaNotAbsolute { path: java.clone() },
                r"Java 路径不是绝对路径：C:\Java\javaw.exe",
                json!({ "kind": "java_not_absolute", "path": r"C:\Java\javaw.exe" }),
            ),
            (
                JavaNotFound { path: java.clone() },
                r"未找到 C:\Java\javaw.exe",
                json!({ "kind": "java_not_found", "path": r"C:\Java\javaw.exe" }),
            ),
            (
                JavaNotInFolder {
                    path: r"C:\Java".into(),
                },
                r"C:\Java 中未找到 Java",
                json!({ "kind": "java_not_in_folder", "path": r"C:\Java" }),
            ),
            (
                NotJava { path: java },
                r"C:\Java\javaw.exe 不是 Java 可执行文件",
                json!({ "kind": "not_java", "path": r"C:\Java\javaw.exe" }),
            ),
            (
                WindowOutOfRange {
                    width: 0,
                    height: 480,
                },
                "窗口大小 0 × 480 超出落樱允许的范围",
                json!({ "kind": "window_out_of_range", "width": 0, "height": 480 }),
            ),
        ]);
    }

    #[test]
    fn unsupported_components_say_whether_only_the_patch_is_dropped() {
        use UnsupportedComponent::*;
        check(vec![
            (
                Component {
                    name: "OptiFine HD U G5".into(),
                },
                "OptiFine HD U G5",
                json!({ "kind": "component", "name": "OptiFine HD U G5" }),
            ),
            (
                Customized {
                    name: "Minecraft".into(),
                },
                "Minecraft 的自定义修改",
                json!({ "kind": "customized", "name": "Minecraft" }),
            ),
        ]);
    }

    #[test]
    fn invalid_files_say_what_is_wrong_and_carry_parameters() {
        use ForeignInvalidReason::*;
        let key = || "VersionRamType".to_owned();
        let problem = || JsonProblem {
            fault: JsonFault::Value,
            line: 2,
            column: 7,
        };
        check(vec![
            (
                NotUtf8,
                "文件不是 UTF-8 编码的文本",
                json!({ "kind": "not_utf8" }),
            ),
            (
                Json(JsonProblem {
                    fault: JsonFault::Syntax,
                    line: 3,
                    column: 3,
                }),
                "JSON 格式无效（第 3 行第 3 列）",
                json!({ "kind": "json", "fault": "syntax", "line": 3, "column": 3 }),
            ),
            (
                Json(problem()),
                "第 2 行第 7 列的取值无效",
                json!({ "kind": "json", "fault": "value", "line": 2, "column": 7 }),
            ),
            (
                NotObject,
                "内容不是 JSON 对象",
                json!({ "kind": "not_object" }),
            ),
            (
                OutOfRange { key: key() },
                "VersionRamType 的值超出范围",
                json!({ "kind": "out_of_range", "key": "VersionRamType" }),
            ),
            (
                NotInteger { key: key() },
                "VersionRamType 的值不是整数",
                json!({ "kind": "not_integer", "key": "VersionRamType" }),
            ),
            (
                NotTrueFalse { key: key() },
                "VersionRamType 的值不是 True 或 False",
                json!({ "kind": "not_true_false", "key": "VersionRamType" }),
            ),
            (
                ValueNotJson {
                    key: key(),
                    error: "EOF while parsing".into(),
                },
                "VersionRamType 不是有效的 JSON：EOF while parsing",
                json!({
                    "kind": "value_not_json",
                    "key": "VersionRamType",
                    "error": "EOF while parsing",
                }),
            ),
            (
                NoJavaPath { key: key() },
                "VersionRamType 中没有 Java 路径",
                json!({ "kind": "no_java_path", "key": "VersionRamType" }),
            ),
            (
                WrongType {
                    key: "width".into(),
                    expected: ExpectedType::StringOrNumber,
                },
                "width 应为字符串或数字",
                json!({ "kind": "wrong_type", "key": "width", "expected": "string_or_number" }),
            ),
            (
                WrongType {
                    key: "permSize".into(),
                    expected: ExpectedType::StringArray,
                },
                "permSize 应为字符串数组",
                json!({ "kind": "wrong_type", "key": "permSize", "expected": "string_array" }),
            ),
            (
                PackFormat,
                "只支持格式版本 1",
                json!({ "kind": "pack_format" }),
            ),
            (
                NoMinecraft,
                "缺少 Minecraft 组件",
                json!({ "kind": "no_minecraft" }),
            ),
            (
                NoComponentVersion {
                    uid: "net.minecraft".into(),
                },
                "缺少 net.minecraft 的版本号",
                json!({ "kind": "no_component_version", "uid": "net.minecraft" }),
            ),
            (
                UnsafeComponentVersion {
                    uid: "net.minecraft".into(),
                    version: "..".into(),
                    problem: UnsafePath::DotSegment,
                },
                "net.minecraft 的版本号「..」无效：含 . 或 .. 段",
                json!({
                    "kind": "unsafe_component_version",
                    "uid": "net.minecraft",
                    "version": "..",
                    "problem": "dot_segment",
                }),
            ),
            (
                UnsafeGameVersion {
                    version: "a:b".into(),
                    problem: UnsafePath::Colon,
                },
                "游戏版本号「a:b」无效：含冒号（盘符或备用数据流）",
                json!({ "kind": "unsafe_game_version", "version": "a:b", "problem": "colon" }),
            ),
            (
                NoLoaderName,
                "baseModLoader.name 为空",
                json!({ "kind": "no_loader_name" }),
            ),
            (
                NoLoaderVersion {
                    loader: "forge-".into(),
                },
                "加载器 forge- 缺少版本号",
                json!({ "kind": "no_loader_version", "loader": "forge-" }),
            ),
            (
                UnsafeLoaderVersion {
                    loader: "forge-x ".into(),
                    version: "x ".into(),
                    problem: UnsafePath::TrailingDotOrSpace,
                },
                "加载器 forge-x  的版本号「x 」无效：有段以点或空格结尾",
                json!({
                    "kind": "unsafe_loader_version",
                    "loader": "forge-x ",
                    "version": "x ",
                    "problem": "trailing_dot_or_space",
                }),
            ),
            (
                DbUnopened {
                    error: "unable to open database file".into(),
                },
                "无法以只读方式打开（unable to open database file）。请关闭 Modrinth App 后重试",
                json!({ "kind": "db_unopened", "error": "unable to open database file" }),
            ),
            (
                DbLocked {
                    error: "database is locked".into(),
                },
                "无法读取实例库（database is locked）。请关闭 Modrinth App 后重试",
                json!({ "kind": "db_locked", "error": "database is locked" }),
            ),
            (
                DbUnreadable {
                    error: "file is not a database".into(),
                },
                "无法读取实例库（file is not a database）",
                json!({ "kind": "db_unreadable", "error": "file is not a database" }),
            ),
            (
                DbUnknown,
                "无法识别 Modrinth App 的数据格式",
                json!({ "kind": "db_unknown" }),
            ),
            (
                UnsafeFolderName {
                    name: "../a".into(),
                },
                "实例文件夹名无效：../a",
                json!({ "kind": "unsafe_folder_name", "name": "../a" }),
            ),
            (
                NoInstanceGameVersion,
                "实例缺少游戏版本",
                json!({ "kind": "no_instance_game_version" }),
            ),
            (
                NoInstanceLoaderVersion,
                "实例缺少加载器版本",
                json!({ "kind": "no_instance_loader_version" }),
            ),
            (
                UnsafeInstanceLoaderVersion {
                    version: "a/b".into(),
                    problem: UnsafePath::Separator,
                },
                "加载器版本号「a/b」无效：含路径分隔符",
                json!({
                    "kind": "unsafe_instance_loader_version",
                    "version": "a/b",
                    "problem": "separator",
                }),
            ),
            (
                LaunchSettings(problem()),
                "实例的启动设置无效（第 2 行第 7 列的取值无效）",
                json!({ "kind": "launch_settings", "fault": "value", "line": 2, "column": 7 }),
            ),
        ]);
    }

    #[test]
    fn unsupported_instances_say_why_and_carry_parameters() {
        use ForeignUnsupportedReason::*;
        check(vec![
            (
                Unrecognized,
                "未识别出其他启动器的实例",
                json!({ "kind": "unrecognized" }),
            ),
            (
                NotAbsolute,
                "路径不是绝对路径",
                json!({ "kind": "not_absolute" }),
            ),
            (
                ModrinthByFolder,
                "Modrinth App 的实例须按设置目录与实例文件夹名读取",
                json!({ "kind": "modrinth_by_folder" }),
            ),
            (
                OfficialByFolder,
                "官方启动器的安装配置须按配置文件与配置名读取",
                json!({ "kind": "official_by_folder" }),
            ),
            (
                NoGameVersion,
                "缺少游戏版本",
                json!({ "kind": "no_game_version" }),
            ),
            (
                CurseforgeLoader {
                    name: "liteloader-x".into(),
                },
                "不支持加载器 liteloader-x",
                json!({ "kind": "curseforge_loader", "name": "liteloader-x" }),
            ),
            (
                ModrinthLoader {
                    name: "liteloader".into(),
                },
                "不支持的加载器：liteloader",
                json!({ "kind": "modrinth_loader", "name": "liteloader" }),
            ),
            (
                PrismLoader {
                    name: "Cleanroom".into(),
                },
                "不支持加载器 Cleanroom",
                json!({ "kind": "prism_loader", "name": "Cleanroom" }),
            ),
            (
                InstanceType,
                "不支持此类实例",
                json!({ "kind": "instance_type" }),
            ),
            (
                SeveralLoaders {
                    names: vec!["Fabric Loader".into(), "Forge".into()],
                },
                "实例同时使用了多个加载器：Fabric Loader、Forge",
                json!({ "kind": "several_loaders", "names": ["Fabric Loader", "Forge"] }),
            ),
            (
                NotInModrinth,
                "Modrinth App 中未找到此实例",
                json!({ "kind": "not_in_modrinth" }),
            ),
            (
                ProfileNotFound,
                "官方启动器中未找到此安装配置",
                json!({ "kind": "profile_not_found" }),
            ),
            (
                NotInstalled,
                "Modrinth App 中尚未安装完成",
                json!({ "kind": "not_installed" }),
            ),
            (
                NoInstanceFolder,
                "实例文件夹不存在",
                json!({ "kind": "no_instance_folder" }),
            ),
            (
                VersionFileName {
                    name: "生存.json".into(),
                },
                "实例文件夹中的 生存.json 与新实例的版本文件同名。请使用其他实例名称",
                json!({ "kind": "version_file_name", "name": "生存.json" }),
            ),
            (
                GameDirectory,
                "此文件夹是其他启动器的游戏目录。请在「游戏目录」中切换到或添加此文件夹，其中的版本将直接作为实例显示",
                json!({ "kind": "game_directory" }),
            ),
            (
                CurrentGameDirectory,
                "此文件夹已是落樱的当前游戏目录，其中的版本已显示在实例库中",
                json!({ "kind": "current_game_directory" }),
            ),
            (
                AddedGameDirectory,
                "此文件夹已是落樱的游戏目录。请在「游戏目录」中切换到此文件夹，其中的版本将直接作为实例显示",
                json!({ "kind": "added_game_directory" }),
            ),
        ]);
    }
}
