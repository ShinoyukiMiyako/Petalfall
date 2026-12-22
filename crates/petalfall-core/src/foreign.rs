//! 从其他启动器导入实例（Prism Launcher、MultiMC、Modrinth App、CurseForge，以及官方启动器的安装配置），以及把 PCL、
//! HMCL 为各版本单独设置的启动参数读进落樱的实例设置。只读来源启动器的文件，不改它们。导入复用整合包导入的落盘流程
//! （见 `import`）。

mod curseforge;
#[cfg(test)]
mod e2e_tests;
mod hmcl;
mod import;
mod modrinth_app;
mod official;
mod pcl;
mod prism;
mod reason;
mod settings_migrate;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use petalfall_base::retry::RetryPolicy;
use petalfall_instance::settings::{
    MEMORY_MIN_MB, MEMORY_STEP_MB, RESOLUTION_HEIGHT, RESOLUTION_WIDTH,
};
use petalfall_instance::{
    IsolationOverride, JavaSelection, Resolution, VERSIONS_DIR, VersionSettings,
};
use petalfall_modpack::PackLoader;
use petalfall_version::LatestVersions;
use serde::{Deserialize, Serialize};
use serde_json::error::Category;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::failure::FailureReason;
use crate::folders::same_path;

pub use import::{ForeignImportOutcome, PreparedForeignImport};
pub(crate) use prism::{Patches, read_exported_instance};
pub use reason::{
    ExpectedType, ForeignInvalidReason, ForeignUnsupportedReason, IgnoredReason, JsonFault,
    JsonProblem, UnsupportedComponent,
};
pub use settings_migrate::{
    LauncherSettingsBroken, LauncherSettingsEntry, LauncherSettingsPreview, SettingsSource,
};

/// 来源启动器。serde 名即 IPC 里的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ForeignLauncher {
    #[serde(rename = "prism")]
    Prism,
    #[serde(rename = "multimc")]
    MultiMc,
    #[serde(rename = "modrinth_app")]
    ModrinthApp,
    #[serde(rename = "curseforge")]
    CurseForge,
    /// 官方启动器（Minecraft Launcher）。
    #[serde(rename = "official")]
    Official,
}

impl ForeignLauncher {
    /// 第三方产品名，原样用于报文与日志。
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Prism => "Prism Launcher",
            Self::MultiMc => "MultiMC",
            Self::ModrinthApp => "Modrinth App",
            Self::CurseForge => "CurseForge",
            Self::Official => "Minecraft Launcher",
        }
    }
}

/// 官方启动器列安装配置的文件：都在 `.minecraft` 下，微软商店版写的是另一个名字。serde 名即 IPC 里的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfilesFile {
    Standard,
    MicrosoftStore,
}

impl ProfilesFile {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Standard => "launcher_profiles.json",
            Self::MicrosoftStore => "launcher_profiles_microsoft_store.json",
        }
    }
}

/// 指向来源启动器里的一个实例。导入时按它重读来源，不信任前端带回的解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForeignInstanceRef {
    /// Prism、MultiMC、CurseForge：实例文件夹（含 instance.cfg 与 mmc-pack.json，或 minecraftinstance.json）。
    /// `launcher` 不会是 ModrinthApp 或 Official。
    Folder {
        launcher: ForeignLauncher,
        dir: PathBuf,
    },
    /// Modrinth App：设置目录（含 app.db）与实例在库里的 `path` 列（profiles 下的文件夹名）。
    ModrinthApp { data_dir: PathBuf, profile: String },
    /// 官方启动器：`.minecraft`、列安装配置的那份文件与配置在文件里的键。
    Official {
        data_dir: PathBuf,
        file: ProfilesFile,
        profile: String,
    },
}

impl ForeignInstanceRef {
    /// 实例所在的启动器。
    pub fn launcher(&self) -> ForeignLauncher {
        match self {
            Self::Folder { launcher, .. } => *launcher,
            Self::ModrinthApp { .. } => ForeignLauncher::ModrinthApp,
            Self::Official { .. } => ForeignLauncher::Official,
        }
    }
}

/// 官方启动器的安装配置选的版本。serde 名即 IPC 里的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    /// 「最新版本」：随官方启动器更新到最新的正式版。
    LatestRelease,
    /// 「最新快照」。
    LatestSnapshot,
    /// 指定了版本。
    Custom,
}

/// 来源实例是官方启动器的安装配置时多带的信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LauncherProfile {
    pub kind: ProfileKind,
    /// 最近游玩的时刻，文件里的原样（ISO 8601）；没玩过为 None。几个配置共用游戏文件夹时，界面据此决定存档随哪个导入。
    pub last_used: Option<String>,
}

/// 读不出的是官方启动器的一个安装配置时，指认它的键、名字与版本类型。默认的两个配置名字是空的，界面按类型称呼。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileLabel {
    pub id: String,
    pub name: String,
    pub kind: ProfileKind,
}

/// 读到了、但落樱不迁移的一项设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IgnoredSetting {
    /// 来源里的键名，如 `MinMemAlloc`、`VersionAdvanceGame`、`extra_launch_args`。映射时才丢下的项来源键名已不可知，
    /// 用落樱这边的字段名（[`SettingField`] 的 serde 名）。
    pub key: String,
    pub reason: IgnoredReason,
}

/// 来源实例里单独设置的启动参数。`None` 表示来源没有单独设置这一项（跟随来源的全局设置），不迁移。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForeignLaunchSettings {
    /// 版本隔离，只有 PCL、HMCL 有：`Some(true)` 隔离，`Some(false)` 不隔离。
    pub isolation: Option<bool>,
    /// 最大内存（MB），来源的原值，未取整。
    pub max_memory_mb: Option<u32>,
    /// 指定的 Java 可执行文件；相对路径已由解析器按来源的规则解析成绝对路径。
    pub java: Option<PathBuf>,
    /// 追加的 JVM 参数，已是落樱的写法（数组来源经 [`join_jvm_args`]）。
    pub jvm_args: Option<String>,
    /// 窗口宽高（像素）。
    pub resolution: Option<(u32, u32)>,
    pub fullscreen: Option<bool>,
    /// 实例介绍（Prism 的 notes）。
    pub description: Option<String>,
    pub ignored: Vec<IgnoredSetting>,
}

/// 来源启动器里一个可导入的实例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignInstance {
    pub source: ForeignInstanceRef,
    /// 来源里的显示名（新实例名的默认值）。官方启动器默认的两个配置是空串，界面按 `profile` 的类型称呼。
    pub name: String,
    /// 要复制进新实例的游戏文件夹：Prism 为 `<实例>/minecraft` 或 `<实例>/.minecraft`，CurseForge 为实例文件夹，
    /// Modrinth App 为 `profiles/<path>`，官方启动器为配置的 `gameDir`（没设时是 `.minecraft` 本身）。
    pub game_dir: PathBuf,
    /// 复制时额外跳过的顶层项（文件或目录名，不分大小写），如 CurseForge 的 `minecraftinstance.json`。
    pub skip_top_level: Vec<String>,
    pub minecraft: String,
    /// 加载器；原版为 `None`。版本不带 MC 前缀。
    pub loader: Option<PackLoader>,
    pub settings: ForeignLaunchSettings,
    /// 来源里有、落樱不导入的组件（如 OptiFine 的 jar 修改、LiteLoader、patches 里的自定义组件）。不为空时仍可导入。
    pub unsupported: Vec<UnsupportedComponent>,
    /// 官方启动器的安装配置才有。
    pub profile: Option<LauncherProfile>,
}

/// 来源里一个读不出的实例（或整个来源读不出时的根目录）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignBroken {
    /// 实例文件夹、来源根目录，或读不出的安装配置的游戏文件夹。
    pub dir: PathBuf,
    pub reason: FailureReason,
    /// 读不出的是官方启动器的安装配置时指认它；按文件夹认的来源为 None，界面显示文件夹名。
    pub profile: Option<ProfileLabel>,
}

/// 一个来源启动器的扫描结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignSource {
    pub launcher: ForeignLauncher,
    /// 启动器数据目录、CurseForge 的 Instances 文件夹，或用户选的文件夹。
    pub root: PathBuf,
    /// 按显示名不分大小写排序。
    pub instances: Vec<ForeignInstance>,
    pub broken: Vec<ForeignBroken>,
}

/// 映射成落樱实例设置的哪一项。serde 名即 IPC 里的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingField {
    MemoryMb,
    Java,
    JvmArgs,
    Resolution,
    Fullscreen,
    Isolation,
    Description,
}

impl SettingField {
    /// serde 名，用作映射时丢下的项在 [`IgnoredSetting::key`] 里的键。
    fn key(self) -> &'static str {
        match self {
            Self::MemoryMb => "memory_mb",
            Self::Java => "java",
            Self::JvmArgs => "jvm_args",
            Self::Resolution => "resolution",
            Self::Fullscreen => "fullscreen",
            Self::Isolation => "isolation",
            Self::Description => "description",
        }
    }
}

/// [`ForeignLaunchSettings`] 映射成落樱取值的结果；`None` 为不改这一项。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MappedSettings {
    /// 已按 512 取整、至少 1024。
    pub memory_mb: Option<u32>,
    pub java: Option<PathBuf>,
    pub jvm_args: Option<String>,
    pub resolution: Option<Resolution>,
    pub fullscreen: Option<bool>,
    pub isolation: Option<IsolationOverride>,
    pub description: Option<String>,
    /// 来源的 ignored 加上映射时丢下的（Java 不存在、窗口超范围、内存为 0）。
    pub ignored: Vec<IgnoredSetting>,
}

impl MappedSettings {
    /// 去掉 `fields` 里的项（ignored 原样保留）。
    pub fn without(&self, fields: &[SettingField]) -> MappedSettings {
        let mut kept = self.clone();
        for field in fields {
            match field {
                SettingField::MemoryMb => kept.memory_mb = None,
                SettingField::Java => kept.java = None,
                SettingField::JvmArgs => kept.jvm_args = None,
                SettingField::Resolution => kept.resolution = None,
                SettingField::Fullscreen => kept.fullscreen = None,
                SettingField::Isolation => kept.isolation = None,
                SettingField::Description => kept.description = None,
            }
        }
        kept
    }

    /// 一项要改的都没有（不看 ignored）。
    pub fn is_empty(&self) -> bool {
        self.memory_mb.is_none()
            && self.java.is_none()
            && self.jvm_args.is_none()
            && self.resolution.is_none()
            && self.fullscreen.is_none()
            && self.isolation.is_none()
            && self.description.is_none()
    }
}

/// 导入前确认要看的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignImportPreview {
    pub instance: ForeignInstance,
    /// 将复制的普通文件数与总字节（规则见 import 模块）。
    pub files: u64,
    pub bytes: u64,
    /// 不复制的符号链接与目录联接，相对 game_dir、正斜杠。
    pub links: Vec<String>,
    pub mapped: MappedSettings,
}

/// 把来源设置映射成落樱的取值（取整、查范围、查 Java 文件在不在）。查文件是阻塞 IO，调用方放进 spawn_blocking。
///
/// 来源明确写了的窗口尺寸与不全屏一律迁移，恰好等于落樱默认值（1280 × 720、不全屏）也一样：实例的窗口可以跟随全局，
/// 当成不改就会用上全局的尺寸或全屏，与来源不符。来源没写的才留给全局。
pub fn map_settings(foreign: &ForeignLaunchSettings) -> MappedSettings {
    let mut ignored = foreign.ignored.clone();

    let memory_mb = match foreign.max_memory_mb {
        Some(0) => {
            ignored.push(dropped(SettingField::MemoryMb, IgnoredReason::ZeroMemory));
            None
        }
        Some(mb) => Some(round_memory(mb)),
        None => None,
    };

    let java = match &foreign.java {
        Some(path) if !path.is_absolute() => {
            ignored.push(dropped(
                SettingField::Java,
                IgnoredReason::JavaNotAbsolute { path: path.clone() },
            ));
            None
        }
        Some(path) if !path.is_file() => {
            ignored.push(dropped(
                SettingField::Java,
                IgnoredReason::JavaNotFound { path: path.clone() },
            ));
            None
        }
        Some(path) => Some(path.clone()),
        None => None,
    };

    let jvm_args = foreign
        .jvm_args
        .as_deref()
        .map(str::trim)
        .filter(|args| !args.is_empty())
        .map(str::to_owned);

    let resolution = match foreign.resolution {
        Some((width, height))
            if in_range(width, RESOLUTION_WIDTH) && in_range(height, RESOLUTION_HEIGHT) =>
        {
            Some(Resolution { width, height })
        }
        Some((width, height)) => {
            ignored.push(dropped(
                SettingField::Resolution,
                IgnoredReason::WindowOutOfRange { width, height },
            ));
            None
        }
        None => None,
    };

    let isolation = foreign.isolation.map(|isolated| {
        if isolated {
            IsolationOverride::Enabled
        } else {
            IsolationOverride::Disabled
        }
    });

    let description = foreign
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);

    MappedSettings {
        memory_mb,
        java,
        jvm_args,
        resolution,
        fullscreen: foreign.fullscreen,
        isolation,
        description,
        ignored,
    }
}

/// 按 [`MEMORY_STEP_MB`] 取最近的倍数，正好居中时向上，至少 [`MEMORY_MIN_MB`]：实例设置只收这样的值。
fn round_memory(mb: u32) -> u32 {
    let rounded = mb.saturating_add(MEMORY_STEP_MB / 2) / MEMORY_STEP_MB * MEMORY_STEP_MB;
    rounded.max(MEMORY_MIN_MB)
}

fn in_range(value: u32, (min, max): (u32, u32)) -> bool {
    (min..=max).contains(&value)
}

fn dropped(field: SettingField, reason: IgnoredReason) -> IgnoredSetting {
    IgnoredSetting {
        key: field.key().to_owned(),
        reason,
    }
}

/// 把映射结果写进一份实例设置。`only_defaults` 为真时只改落樱这边仍是默认值的项，返回因已自定义而保留的项。
///
/// 默认值：内存 `None`、Java `Auto`、JVM 参数为空（只有空白也算）、分辨率等于 `Resolution::default()`、不全屏、
/// 隔离跟随全局、没有介绍；窗口有跟随标记的以标记为准，跟随时两项都算默认，单独设置时都不算。写入了窗口的
/// 尺寸或全屏就改为单独设置。写入前调用方照常 `validate()`。
pub fn apply_mapped(
    settings: &mut VersionSettings,
    mapped: &MappedSettings,
    only_defaults: bool,
) -> Vec<SettingField> {
    let mut kept = Vec::new();
    let mut take = |field: SettingField, is_default: bool| {
        if only_defaults && !is_default {
            kept.push(field);
            false
        } else {
            true
        }
    };

    if let Some(memory) = mapped.memory_mb
        && take(SettingField::MemoryMb, settings.memory_mb.is_none())
    {
        settings.memory_mb = Some(memory);
    }
    if let Some(java) = &mapped.java
        && take(SettingField::Java, settings.java == JavaSelection::Auto)
    {
        settings.java = JavaSelection::Path(java.clone());
    }
    if let Some(args) = &mapped.jvm_args
        && take(SettingField::JvmArgs, settings.jvm_args.trim().is_empty())
    {
        settings.jvm_args = args.clone();
    }
    // 跟随全局时存着的尺寸与全屏不生效：只迁移其中一项时，另一项不能跟着变成实例自己的设置。
    if (mapped.resolution.is_some() || mapped.fullscreen.is_some())
        && settings.follows_global_window()
    {
        settings.resolution = Resolution::default();
        settings.fullscreen = false;
        settings.window_follows_global = None;
    }
    let own_window = settings.window_follows_global == Some(false);
    if let Some(resolution) = mapped.resolution
        && take(
            SettingField::Resolution,
            !own_window && settings.resolution == Resolution::default(),
        )
    {
        settings.resolution = resolution;
        settings.window_follows_global = Some(false);
    }
    if let Some(fullscreen) = mapped.fullscreen
        && take(
            SettingField::Fullscreen,
            !own_window && !settings.fullscreen,
        )
    {
        settings.fullscreen = fullscreen;
        settings.window_follows_global = Some(false);
    }
    if let Some(isolation) = mapped.isolation
        && take(
            SettingField::Isolation,
            settings.isolation == IsolationOverride::FollowGlobal,
        )
    {
        settings.isolation = isolation;
    }
    if let Some(description) = &mapped.description
        && take(SettingField::Description, settings.description.is_none())
    {
        settings.description = Some(description.clone());
    }
    kept
}

/// 把参数数组拼成落樱 `jvm_args` 的写法，`petalfall_launch::split_args` 能原样切回。
///
/// 含空白、双引号、反斜杠或为空的参数用双引号括起，内部 `\` 写成 `\\`、`"` 写成 `\"`：`split_args` 只在引号内
/// 认这两种转义。
pub(crate) fn join_jvm_args(args: &[String]) -> String {
    let mut joined = String::new();
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            joined.push(' ');
        }
        let quoted = arg.is_empty()
            || arg
                .chars()
                .any(|c| c.is_whitespace() || c == '"' || c == '\\');
        if !quoted {
            joined.push_str(arg);
            continue;
        }
        joined.push('"');
        for c in arg.chars() {
            match c {
                '\\' => joined.push_str("\\\\"),
                '"' => joined.push_str("\\\""),
                c => joined.push(c),
            }
        }
        joined.push('"');
    }
    joined
}

/// 来源指定的 Java 是目录还是可执行文件没有定论（CurseForge 的 `javaDirOverride`、官方启动器的 `javaDir`）：是名为
/// `java.exe`、`javaw.exe` 的文件就用它；是目录就依次找 `bin\javaw.exe`、`bin\java.exe`。相对路径与不存在的路径原样
/// 交回，由映射一步说明为什么不迁移。阻塞。
pub(super) fn java_executable(path: &Path) -> std::result::Result<PathBuf, IgnoredReason> {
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

/// 一个版本目录里 PCL 或 HMCL 的版本设置：两份都有时取文件修改时间较新的一份（一样新时取 PCL）；都没有为
/// `Ok(None)`。任一份读不出即报错。阻塞。
pub(crate) fn read_launcher_settings(
    version_dir: &Path,
) -> Result<Option<(SettingsSource, ForeignLaunchSettings)>> {
    let pcl = pcl::read_version_settings(version_dir)?;
    let hmcl = hmcl::read_version_settings(version_dir)?;
    Ok(newer_settings(pcl, hmcl))
}

fn newer_settings(
    pcl: Option<(ForeignLaunchSettings, SystemTime)>,
    hmcl: Option<(ForeignLaunchSettings, SystemTime)>,
) -> Option<(SettingsSource, ForeignLaunchSettings)> {
    match (pcl, hmcl) {
        (None, None) => None,
        (Some((pcl, _)), None) => Some((SettingsSource::Pcl, pcl)),
        (None, Some((hmcl, _))) => Some((SettingsSource::Hmcl, hmcl)),
        (Some((pcl, pcl_time)), Some((hmcl, hmcl_time))) => Some(if hmcl_time > pcl_time {
            (SettingsSource::Hmcl, hmcl)
        } else {
            (SettingsSource::Pcl, pcl)
        }),
    }
}

/// 来源 JSON 读不懂时的原因：只说出错的种类与位置。serde_json 的报文会带上读到的取值（类型不对时整段引出），
/// 可能是文件里的路径或别的私人内容，原因会显示在界面上、写进日志。
fn json_problem(err: &serde_json::Error) -> JsonProblem {
    JsonProblem {
        fault: match err.classify() {
            Category::Data => JsonFault::Value,
            Category::Syntax | Category::Eof | Category::Io => JsonFault::Syntax,
        },
        line: err.line(),
        column: err.column(),
    }
}

/// 认文件夹用到的标志文件名。
const INSTANCE_CFG: &str = "instance.cfg";
const CURSEFORGE_MANIFEST: &str = "minecraftinstance.json";
const MODRINTH_APP_DB: &str = "app.db";
const PRISM_CFGS: [&str; 2] = ["prismlauncher.cfg", "polymc.cfg"];
const MULTIMC_CFG: &str = "multimc.cfg";
const CURSEFORGE_INSTANCES: &str = "Instances";

/// 用户选的文件夹认成了什么。一种标志对应一支。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderShape {
    /// 含 instance.cfg：Prism 系的单个实例。
    PrismInstance,
    /// 含 minecraftinstance.json：CurseForge 的单个实例。
    CurseForgeInstance,
    /// 含 app.db：Modrinth App 的设置目录。
    ModrinthAppData,
    /// 含 prismlauncher.cfg、polymc.cfg（Prism）或 multimc.cfg（MultiMC）：启动器数据目录。
    PrismData(ForeignLauncher),
    /// 含 Instances 子文件夹，或子文件夹里有 minecraftinstance.json：CurseForge 的 Instances 文件夹或其上一级。
    CurseForgeRoot,
    /// 子文件夹里有 instance.cfg：Prism 系放实例的文件夹。上一级是 MultiMC 的数据目录时为 MultiMC，否则为 Prism。
    PrismInstances(ForeignLauncher),
    /// 含 launcher_profiles.json 或微软商店版的同类文件：官方启动器的 `.minecraft`。
    OfficialData,
    /// 含 PCL、HMCL 这类启动器为 Forge 安装器放的 launcher_profiles.json，或没有配置文件、`versions/` 下却有版本：
    /// 那个启动器的游戏目录。
    GameDirectory,
}

/// 按 [`Petalfall::scan_foreign_folder`] 文档里的顺序认文件夹；都不是为 `Ok(None)`。列不出子文件夹时报错。阻塞。
fn classify_folder(path: &Path) -> io::Result<Option<FolderShape>> {
    if path.join(INSTANCE_CFG).is_file() {
        return Ok(Some(FolderShape::PrismInstance));
    }
    if path.join(CURSEFORGE_MANIFEST).is_file() {
        return Ok(Some(FolderShape::CurseForgeInstance));
    }
    if path.join(MODRINTH_APP_DB).is_file() {
        return Ok(Some(FolderShape::ModrinthAppData));
    }
    if let Some(launcher) = data_dir_launcher(path) {
        return Ok(Some(FolderShape::PrismData(launcher)));
    }
    if path.join(CURSEFORGE_INSTANCES).is_dir() {
        return Ok(Some(FolderShape::CurseForgeRoot));
    }
    let mut holds_prism_instance = false;
    for entry in std::fs::read_dir(path)? {
        let child = entry?.path();
        if !child.is_dir() {
            continue;
        }
        // CurseForge 排在 Prism 系前面：两种都有时与上面单个实例的先后一致。
        if child.join(CURSEFORGE_MANIFEST).is_file() {
            return Ok(Some(FolderShape::CurseForgeRoot));
        }
        holds_prism_instance |= child.join(INSTANCE_CFG).is_file();
    }
    if holds_prism_instance {
        let launcher = path
            .parent()
            .and_then(data_dir_launcher)
            .unwrap_or(ForeignLauncher::Prism);
        return Ok(Some(FolderShape::PrismInstances(launcher)));
    }
    // 排在最后：别的启动器为了让 Forge 安装器能用，也会在自己的游戏目录里放一份 launcher_profiles.json。认得出是
    // 这样放的，就不当作官方启动器：那里的版本切换游戏目录后直接是实例，PCL、HMCL 的版本设置也只在那条路上迁移。
    if official::holds_profiles(path) {
        return Ok(Some(if official::holds_placeholder_profiles(path) {
            FolderShape::GameDirectory
        } else {
            FolderShape::OfficialData
        }));
    }
    // PCL 只在装 Forge 或用微软账户启动时才写 launcher_profiles.json，新版 HMCL 已不写：没有它、版本却在的，同样是
    // 别的启动器的游戏目录（官方启动器总会写配置文件）。
    if holds_versions(path)? {
        return Ok(Some(FolderShape::GameDirectory));
    }
    Ok(None)
}

/// `dir/versions/` 下有没有版本：子文件夹里有与它同名的版本 JSON。没有 `versions/` 文件夹时为假，列不出时报错。阻塞。
fn holds_versions(dir: &Path) -> io::Result<bool> {
    let versions = dir.join(VERSIONS_DIR);
    if !versions.is_dir() {
        return Ok(false);
    }
    for entry in std::fs::read_dir(&versions)? {
        let entry = entry?;
        let child = entry.path();
        let json = format!("{}.json", entry.file_name().to_string_lossy());
        if child.is_dir() && child.join(json).is_file() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 含 Prism 系启动器的全局设置文件时是哪一家。Prism 先认自己的文件名，再认改名前的旧名，所以两种都有时算 Prism。
fn data_dir_launcher(dir: &Path) -> Option<ForeignLauncher> {
    if PRISM_CFGS.iter().any(|cfg| dir.join(cfg).is_file()) {
        Some(ForeignLauncher::Prism)
    } else if dir.join(MULTIMC_CFG).is_file() {
        Some(ForeignLauncher::MultiMc)
    } else {
        None
    }
}

/// 各家的默认位置，顺序即 [`Petalfall::scan_foreign_launchers`] 返回的顺序。阻塞。
fn default_roots() -> Vec<(ForeignLauncher, PathBuf)> {
    let mut roots = prism::default_roots();
    roots.extend(
        modrinth_app::default_roots()
            .into_iter()
            .map(|root| (ForeignLauncher::ModrinthApp, root)),
    );
    roots.extend(
        curseforge::default_roots()
            .into_iter()
            .map(|root| (ForeignLauncher::CurseForge, root)),
    );
    roots.extend(
        official::default_roots()
            .into_iter()
            .map(|root| (ForeignLauncher::Official, root)),
    );
    roots
}

/// 阻塞线程上读完的一个来源。官方启动器选「最新」的配置还要按版本清单定下版本，读完交回异步一侧接着做。
#[derive(Debug)]
enum Scanned {
    Done(ForeignSource),
    Official(official::Scan),
}

#[cfg(test)]
impl Scanned {
    /// 按文件夹认的来源读完就是结果。
    fn done(self) -> ForeignSource {
        match self {
            Self::Done(source) => source,
            Self::Official(scan) => panic!("读到的是官方启动器的配置：{scan:?}"),
        }
    }
}

/// 扫一个默认位置。阻塞。
fn scan_default_root(launcher: ForeignLauncher, root: &Path) -> Result<Scanned> {
    Ok(match launcher {
        ForeignLauncher::Prism | ForeignLauncher::MultiMc => {
            Scanned::Done(prism::scan_root(launcher, root)?)
        }
        ForeignLauncher::ModrinthApp => Scanned::Done(modrinth_app::scan_root(root)?),
        ForeignLauncher::CurseForge => Scanned::Done(curseforge::scan_root(root)?),
        ForeignLauncher::Official => Scanned::Official(official::scan_root(root)?),
    })
}

/// 读用户选的文件夹。认成游戏目录时报 `game_dir_reason`：其他启动器的游戏目录是 [`ForeignUnsupportedReason::GameDirectory`]，
/// 落樱自己的由门面换成对应的说法（见 [`Petalfall::scan_foreign_folder`]）。阻塞。
fn scan_folder(path: &Path, game_dir_reason: ForeignUnsupportedReason) -> Result<Scanned> {
    let shape = classify_folder(path).map_err(|source| petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    })?;
    let Some(shape) = shape else {
        return Err(CoreError::ForeignInstanceUnsupported {
            dir: path.to_owned(),
            reason: ForeignUnsupportedReason::Unrecognized,
        });
    };
    Ok(match shape {
        FolderShape::PrismInstance => {
            Scanned::Done(single_instance(path, prism::read_instance(None, path)?))
        }
        FolderShape::CurseForgeInstance => {
            Scanned::Done(single_instance(path, curseforge::read_instance(path)?))
        }
        FolderShape::ModrinthAppData => Scanned::Done(modrinth_app::scan_root(path)?),
        FolderShape::PrismData(launcher) | FolderShape::PrismInstances(launcher) => {
            Scanned::Done(prism::scan_root(launcher, path)?)
        }
        FolderShape::CurseForgeRoot => Scanned::Done(curseforge::scan_root(path)?),
        FolderShape::OfficialData => Scanned::Official(official::scan_root(path)?),
        FolderShape::GameDirectory => {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: path.to_owned(),
                reason: game_dir_reason,
            });
        }
    })
}

/// 选的就是一个实例文件夹：把它包成只有这一个实例的来源。
fn single_instance(root: &Path, instance: ForeignInstance) -> ForeignSource {
    ForeignSource {
        launcher: instance.source.launcher(),
        root: root.to_owned(),
        instances: vec![instance],
        broken: Vec::new(),
    }
}

/// 实例按显示名不分大小写排序；同名的按游戏文件夹排，结果稳定。
fn sort_instances(mut source: ForeignSource) -> ForeignSource {
    source.instances.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.game_dir.cmp(&b.game_dir))
    });
    source
}

/// 整个来源读不出：来源照样返回，`broken` 里记根目录与原因。
fn broken_source(launcher: ForeignLauncher, root: PathBuf, err: &CoreError) -> ForeignSource {
    ForeignSource {
        launcher,
        root: root.clone(),
        instances: Vec::new(),
        broken: vec![ForeignBroken {
            dir: root,
            reason: FailureReason::from(err),
            profile: None,
        }],
    }
}

/// 阻塞线程上按引用读到的一个实例；官方启动器的配置交回异步一侧定版本，理由同 [`Scanned`]。
enum Read {
    Done(ForeignInstance),
    Official(official::Profile),
}

/// 按引用读一个实例。阻塞。
fn read_instance(source: &ForeignInstanceRef) -> Result<Read> {
    let not_by_folder = |dir: &PathBuf, reason| CoreError::ForeignInstanceUnsupported {
        dir: dir.clone(),
        reason,
    };
    Ok(match source {
        ForeignInstanceRef::Folder {
            launcher: launcher @ (ForeignLauncher::Prism | ForeignLauncher::MultiMc),
            dir,
        } => Read::Done(prism::read_instance(Some(*launcher), dir)?),
        ForeignInstanceRef::Folder {
            launcher: ForeignLauncher::CurseForge,
            dir,
        } => Read::Done(curseforge::read_instance(dir)?),
        ForeignInstanceRef::Folder {
            launcher: ForeignLauncher::ModrinthApp,
            dir,
        } => {
            return Err(not_by_folder(
                dir,
                ForeignUnsupportedReason::ModrinthByFolder,
            ));
        }
        ForeignInstanceRef::Folder {
            launcher: ForeignLauncher::Official,
            dir,
        } => {
            return Err(not_by_folder(
                dir,
                ForeignUnsupportedReason::OfficialByFolder,
            ));
        }
        ForeignInstanceRef::ModrinthApp { data_dir, profile } => {
            Read::Done(modrinth_app::read_instance(data_dir, profile)?)
        }
        ForeignInstanceRef::Official {
            data_dir,
            file,
            profile,
        } => Read::Official(official::read_profile(data_dir, *file, profile)?),
    })
}

/// 「最新」配置定版本用的结论留多久。扫描、选文件夹、预览与导入常在几分钟里接连发生，各取一次清单只是重复等；
/// 新版本按周发布，几分钟的陈旧无碍。
const LATEST_VERSIONS_TTL: Duration = Duration::from_secs(5 * 60);

/// 版本清单里的最新正式版与最新快照，连同取到的时刻。放在门面上随快照共享；只记取到的，取不到时下次照常再取。
#[derive(Default)]
pub(crate) struct LatestVersionsCache(Mutex<Option<(Instant, LatestVersions)>>);

impl LatestVersionsCache {
    fn get(&self, now: Instant) -> Option<LatestVersions> {
        // 锁里只有一份可整个换掉的值，中毒时照常读写。
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.as_ref()
            .filter(|(at, _)| now.saturating_duration_since(*at) < LATEST_VERSIONS_TTL)
            .map(|(_, latest)| latest.clone())
    }

    fn put(&self, now: Instant, latest: LatestVersions) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((now, latest));
    }
}

impl Petalfall {
    /// 版本清单里此刻的最新正式版与最新快照，给官方启动器里选「最新」的配置定版本。取到的在门面上留
    /// [`LATEST_VERSIONS_TTL`]，扫描、预览与导入共用。取清单只问一次，连接与首字节各等 3 秒：扫描要等各来源一起返回，
    /// 离线时按默认的几轮退避重试会把别的来源一起拖住，而取不到只是把这些配置列为读不出。
    async fn latest_versions(&self) -> Result<LatestVersions> {
        if let Some(latest) = self.official_latest.get(Instant::now()) {
            return Ok(latest);
        }
        let http = self.gate_http(crate::pack_gate::GATE_FIRST_BYTE_BUDGET)?;
        let once = RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        };
        let latest = self.fetch_manifest_with(&http, &once).await?.latest;
        self.official_latest.put(Instant::now(), latest.clone());
        Ok(latest)
    }

    /// 给官方启动器的配置定版本：指定了版本的原样交出；选「最新」的按版本清单定，清单取不到时这些配置连同原因列进
    /// `broken`，指定了版本的照常列出。只在有选「最新」的配置时才取清单。
    async fn finish_official(&self, scan: official::Scan) -> ForeignSource {
        let official::Scan {
            root,
            profiles,
            mut broken,
        } = scan;
        let mut instances = Vec::with_capacity(profiles.len());
        let mut waiting = Vec::new();
        for profile in profiles {
            match profile.into_pinned() {
                Ok(instance) => instances.push(instance),
                Err(profile) => waiting.push(*profile),
            }
        }
        if !waiting.is_empty() {
            match self.latest_versions().await {
                Ok(latest) => {
                    for profile in waiting {
                        let label = profile.label();
                        let dir = profile.game_dir().to_owned();
                        match profile.pin(&latest) {
                            Ok(instance) => instances.push(instance),
                            Err(err) => broken.push(official::broken(dir, label, &err)),
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        root = %root.display(),
                        error = %petalfall_base::error_with_causes(&err),
                        "取不到版本清单，官方启动器里选最新版本的配置无法定下版本"
                    );
                    for profile in waiting {
                        let label = profile.label();
                        broken.push(official::broken(profile.game_dir().to_owned(), label, &err));
                    }
                }
            }
        }
        ForeignSource {
            launcher: ForeignLauncher::Official,
            root,
            instances,
            broken,
        }
    }

    async fn finish_scan(&self, scanned: Scanned) -> ForeignSource {
        match scanned {
            Scanned::Done(source) => source,
            Scanned::Official(scan) => self.finish_official(scan).await,
        }
    }

    /// 扫各家的默认位置（不存在的跳过）。各来源互不牵连：一个来源整体读不出（库打不开、cfg 读不懂）时，
    /// 该来源照样返回，`instances` 为空，`broken` 里一条记根目录与原因。各来源在阻塞线程上并发读；官方启动器里
    /// 选「最新」的配置读完后再取版本清单定版本。
    pub async fn scan_foreign_launchers(&self) -> Vec<ForeignSource> {
        // 找默认位置只看环境变量、几个文件在不在与官方启动器的配置文件是不是占位文件；它的线程异常结束是程序缺陷，
        // 没有可归到的来源，照原样抛出。
        let roots = match tokio::task::spawn_blocking(default_roots).await {
            Ok(roots) => roots,
            Err(join) => std::panic::resume_unwind(join.into_panic()),
        };
        let scans: Vec<_> = roots
            .into_iter()
            .map(|(launcher, root)| {
                let task_root = root.clone();
                let scan =
                    tokio::task::spawn_blocking(move || scan_default_root(launcher, &task_root));
                (launcher, root, scan)
            })
            .collect();
        let mut sources = Vec::with_capacity(scans.len());
        for (launcher, root, scan) in scans {
            let scanned = scan
                .await
                .map_err(CoreError::from)
                .and_then(|scanned| scanned);
            sources.push(match scanned {
                Ok(scanned) => sort_instances(self.finish_scan(scanned).await),
                Err(err) => {
                    tracing::warn!(
                        launcher = launcher.display_name(),
                        root = %root.display(),
                        error = %petalfall_base::error_with_causes(&err),
                        "读取其他启动器的实例失败"
                    );
                    broken_source(launcher, root, &err)
                }
            });
        }
        sources
    }

    /// 读用户选的文件夹，按下面的顺序认：含 `instance.cfg` → Prism 系单个实例；含 `minecraftinstance.json` →
    /// CurseForge 单个实例；含 `app.db` → Modrinth App 设置目录；含 `prismlauncher.cfg` / `polymc.cfg` → Prism，
    /// 含 `multimc.cfg` → MultiMC；含 `Instances` 子目录或子文件夹里有 `minecraftinstance.json` → CurseForge；
    /// 子文件夹里有 `instance.cfg` → Prism 系的实例目录；含 `launcher_profiles.json` 或微软商店版的同类文件 → 官方
    /// 启动器的 `.minecraft`，其中的 `launcher_profiles.json` 是 PCL、HMCL 这类启动器放的占位文件时报
    /// `ForeignInstanceUnsupported`（原因 [`ForeignUnsupportedReason::GameDirectory`]）；没有这两种文件、`versions/`
    /// 下却有版本 → 同样按那类启动器的游戏目录报。这样的游戏目录就是落樱当前的、或设置里已添加的游戏目录时，原因换成
    /// [`ForeignUnsupportedReason::CurrentGameDirectory`]、[`ForeignUnsupportedReason::AddedGameDirectory`]，不称作其他
    /// 启动器的。都不是报 `ForeignInstanceUnsupported`（原因「未识别出其他启动器的实例」）。路径须为绝对路径。
    pub async fn scan_foreign_folder(&self, path: &Path) -> Result<ForeignSource> {
        if !path.is_absolute() {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: path.to_owned(),
                reason: ForeignUnsupportedReason::NotAbsolute,
            });
        }
        let game_dir_reason = if same_path(path, self.game_dir()) {
            ForeignUnsupportedReason::CurrentGameDirectory
        } else if self.is_known_game_directory(path) {
            ForeignUnsupportedReason::AddedGameDirectory
        } else {
            ForeignUnsupportedReason::GameDirectory
        };
        let path = path.to_owned();
        let scanned =
            tokio::task::spawn_blocking(move || scan_folder(&path, game_dir_reason)).await??;
        Ok(sort_instances(self.finish_scan(scanned).await))
    }

    /// 按引用读一个实例（分派到各家的 read_instance，阻塞读放进 spawn_blocking）。官方启动器里选「最新」的配置按
    /// 此刻的版本清单定版本，清单取不到时报那个错误。
    pub async fn read_foreign_instance(
        &self,
        source: &ForeignInstanceRef,
    ) -> Result<ForeignInstance> {
        let source = source.clone();
        match tokio::task::spawn_blocking(move || read_instance(&source)).await?? {
            Read::Done(instance) => Ok(instance),
            Read::Official(profile) => match profile.into_pinned() {
                Ok(instance) => Ok(instance),
                Err(profile) => (*profile).pin(&self.latest_versions().await?),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use petalfall_launch::split_args;

    use super::*;

    fn ignored(key: &str, reason: IgnoredReason) -> IgnoredSetting {
        IgnoredSetting {
            key: key.to_owned(),
            reason,
        }
    }

    #[test]
    fn memory_rounds_to_nearest_step_with_ties_up_and_a_floor() {
        for (source, mapped) in [
            (800, 1024),
            (1280, 1536),
            (4000, 4096),
            (7008, 7168),
            (300, 1024),
            (2048, 2048),
        ] {
            let settings = ForeignLaunchSettings {
                max_memory_mb: Some(source),
                ..Default::default()
            };
            assert_eq!(map_settings(&settings).memory_mb, Some(mapped), "{source}");
        }
        assert_eq!(round_memory(u32::MAX), u32::MAX / 512 * 512);
    }

    #[test]
    fn zero_memory_is_not_migrated_and_says_why() {
        let mapped = map_settings(&ForeignLaunchSettings {
            max_memory_mb: Some(0),
            ..Default::default()
        });
        assert_eq!(mapped.memory_mb, None);
        assert_eq!(
            mapped.ignored,
            vec![ignored("memory_mb", IgnoredReason::ZeroMemory)]
        );
        assert_eq!(mapped.ignored[0].reason.to_string(), "最大内存为 0 MB");
    }

    #[test]
    fn java_must_be_an_existing_absolute_file() {
        let dir = tempfile::tempdir().unwrap();
        let java = dir.path().join("javaw.exe");
        fs::write(&java, b"").unwrap();
        let mapped = map_settings(&ForeignLaunchSettings {
            java: Some(java.clone()),
            ..Default::default()
        });
        assert_eq!(mapped.java, Some(java));
        assert!(mapped.ignored.is_empty());

        let missing = dir.path().join("jdk").join("bin").join("javaw.exe");
        let mapped = map_settings(&ForeignLaunchSettings {
            java: Some(missing.clone()),
            ..Default::default()
        });
        assert_eq!(mapped.java, None);
        assert_eq!(
            mapped.ignored,
            vec![ignored(
                "java",
                IgnoredReason::JavaNotFound {
                    path: missing.clone()
                }
            )]
        );
        assert_eq!(
            mapped.ignored[0].reason.to_string(),
            format!("未找到 {}", missing.display())
        );

        // 目录不是可执行文件。
        let mapped = map_settings(&ForeignLaunchSettings {
            java: Some(dir.path().to_owned()),
            ..Default::default()
        });
        assert_eq!(mapped.java, None);

        let relative = PathBuf::from("java").join("bin").join("javaw.exe");
        let mapped = map_settings(&ForeignLaunchSettings {
            java: Some(relative.clone()),
            ..Default::default()
        });
        assert_eq!(mapped.java, None);
        assert_eq!(
            mapped.ignored,
            vec![ignored(
                "java",
                IgnoredReason::JavaNotAbsolute {
                    path: relative.clone()
                }
            )]
        );
        assert_eq!(
            mapped.ignored[0].reason.to_string(),
            format!("Java 路径不是绝对路径：{}", relative.display())
        );
    }

    #[test]
    fn jvm_args_and_description_are_trimmed_and_blank_ones_dropped_silently() {
        let mapped = map_settings(&ForeignLaunchSettings {
            jvm_args: Some("  -Xss4M -XX:+UseG1GC \n".to_owned()),
            description: Some("\n 樱花生存 \t".to_owned()),
            ..Default::default()
        });
        assert_eq!(mapped.jvm_args.as_deref(), Some("-Xss4M -XX:+UseG1GC"));
        assert_eq!(mapped.description.as_deref(), Some("樱花生存"));

        let mapped = map_settings(&ForeignLaunchSettings {
            jvm_args: Some(" \t ".to_owned()),
            description: Some(String::new()),
            ..Default::default()
        });
        assert_eq!(mapped.jvm_args, None);
        assert_eq!(mapped.description, None);
        assert!(mapped.ignored.is_empty());
    }

    #[test]
    fn window_size_is_migrated_only_within_range() {
        let mapped = map_settings(&ForeignLaunchSettings {
            resolution: Some((854, 480)),
            ..Default::default()
        });
        assert_eq!(
            mapped.resolution,
            Some(Resolution {
                width: 854,
                height: 480
            })
        );

        for (width, height) in [(100, 480), (854, 5000), (7681, 4320)] {
            let mapped = map_settings(&ForeignLaunchSettings {
                resolution: Some((width, height)),
                ..Default::default()
            });
            assert_eq!(mapped.resolution, None);
            assert_eq!(
                mapped.ignored,
                vec![ignored(
                    "resolution",
                    IgnoredReason::WindowOutOfRange { width, height }
                )]
            );
            assert_eq!(
                mapped.ignored[0].reason.to_string(),
                format!("窗口大小 {width} × {height} 超出落樱允许的范围")
            );
        }

        // 边界本身在范围内。
        let mapped = map_settings(&ForeignLaunchSettings {
            resolution: Some((7680, 240)),
            ..Default::default()
        });
        assert_eq!(
            mapped.resolution,
            Some(Resolution {
                width: 7680,
                height: 240
            })
        );
    }

    /// 来源写了窗口尺寸或全屏与否的，不管是不是默认值都写成实例自己的；都没写的仍跟随全局。新实例与迁移到已有
    /// 实例两条路一致。
    #[test]
    fn explicit_window_settings_become_the_instances_own_even_when_default() {
        let own = |fullscreen| VersionSettings {
            resolution: Resolution {
                width: 1280,
                height: 720,
            },
            fullscreen,
            window_follows_global: Some(false),
            ..Default::default()
        };
        for (resolution, fullscreen, expected) in [
            (Some((1280, 720)), None, own(false)),
            (None, Some(false), own(false)),
            (Some((1280, 720)), Some(false), own(false)),
            (None, Some(true), own(true)),
            (None, None, VersionSettings::default()),
        ] {
            let mapped = map_settings(&ForeignLaunchSettings {
                resolution,
                fullscreen,
                ..Default::default()
            });
            assert!(mapped.ignored.is_empty());
            for only_defaults in [false, true] {
                let mut settings = VersionSettings::default();
                assert!(apply_mapped(&mut settings, &mapped, only_defaults).is_empty());
                assert_eq!(settings, expected, "{resolution:?} {fullscreen:?}");
            }
        }
    }

    #[test]
    fn isolation_maps_both_ways() {
        for (source, mapped) in [
            (Some(true), Some(IsolationOverride::Enabled)),
            (Some(false), Some(IsolationOverride::Disabled)),
            (None, None),
        ] {
            let settings = ForeignLaunchSettings {
                isolation: source,
                ..Default::default()
            };
            assert_eq!(map_settings(&settings).isolation, mapped);
        }
    }

    #[test]
    fn source_ignored_settings_come_first_and_are_kept() {
        let mapped = map_settings(&ForeignLaunchSettings {
            max_memory_mb: Some(0),
            ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
            ..Default::default()
        });
        assert_eq!(
            mapped.ignored,
            vec![
                ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly),
                ignored("memory_mb", IgnoredReason::ZeroMemory),
            ]
        );
    }

    #[test]
    fn joined_jvm_args_split_back_unchanged() {
        let cases: Vec<Vec<String>> = vec![
            vec!["-Xss4M".into(), "-XX:+UseG1GC".into()],
            vec!["-Dpath=C:\\Program Files\\Java".into()],
            vec!["-Dmsg=say \"hi\"".into(), "".into(), "-Dx=1".into()],
            vec!["C:\\dir\\".into(), "\\\\server\\share".into()],
            vec!["-Dname=樱 花".into(), "\t".into()],
            vec![],
        ];
        for args in cases {
            assert_eq!(split_args(&join_jvm_args(&args)), args, "{args:?}");
        }
        assert_eq!(
            join_jvm_args(&["-Xss4M".into(), "a b".into(), "".into(), "C:\\x".into()]),
            r#"-Xss4M "a b" "" "C:\\x""#
        );
    }

    #[test]
    fn apply_overwrites_everything_when_not_limited_to_defaults() {
        let mut settings = VersionSettings {
            memory_mb: Some(2048),
            jvm_args: "-Xss1M".into(),
            fullscreen: true,
            ..Default::default()
        };
        let mapped = MappedSettings {
            memory_mb: Some(4096),
            java: Some(PathBuf::from(r"C:\jdk\bin\javaw.exe")),
            jvm_args: Some("-Xss4M".into()),
            resolution: Some(Resolution {
                width: 854,
                height: 480,
            }),
            fullscreen: Some(false),
            isolation: Some(IsolationOverride::Enabled),
            description: Some("樱花生存".into()),
            ignored: Vec::new(),
        };
        let kept = apply_mapped(&mut settings, &mapped, false);
        assert!(kept.is_empty());
        assert_eq!(
            settings,
            VersionSettings {
                memory_mb: Some(4096),
                java: JavaSelection::Path(PathBuf::from(r"C:\jdk\bin\javaw.exe")),
                jvm_args: "-Xss4M".into(),
                resolution: Resolution {
                    width: 854,
                    height: 480,
                },
                fullscreen: false,
                window_follows_global: Some(false),
                isolation: IsolationOverride::Enabled,
                description: Some("樱花生存".into()),
                ..Default::default()
            }
        );
    }

    /// 跟随全局的实例迁移窗口后改为单独设置，跟随时留着的另一项不带进来；单独设置成默认窗口的不改。
    #[test]
    fn apply_limited_to_defaults_respects_the_window_follow_flag() {
        let small = Resolution {
            width: 854,
            height: 480,
        };
        let resolution_only = MappedSettings {
            resolution: Some(small),
            ..Default::default()
        };
        let mut following = VersionSettings {
            resolution: Resolution {
                width: 1920,
                height: 1080,
            },
            fullscreen: true,
            window_follows_global: Some(true),
            ..Default::default()
        };
        assert!(apply_mapped(&mut following, &resolution_only, true).is_empty());
        assert_eq!(
            following,
            VersionSettings {
                resolution: small,
                fullscreen: false,
                window_follows_global: Some(false),
                ..Default::default()
            }
        );

        let own_default = VersionSettings {
            window_follows_global: Some(false),
            ..Default::default()
        };
        let mut settings = own_default.clone();
        let both = MappedSettings {
            resolution: Some(small),
            fullscreen: Some(true),
            ..Default::default()
        };
        assert_eq!(
            apply_mapped(&mut settings, &both, true),
            vec![SettingField::Resolution, SettingField::Fullscreen]
        );
        assert_eq!(settings, own_default);

        // 迁移里没有窗口的两项时标记不动。
        let memory_only = MappedSettings {
            memory_mb: Some(4096),
            ..Default::default()
        };
        let mut following = VersionSettings {
            window_follows_global: Some(true),
            ..Default::default()
        };
        apply_mapped(&mut following, &memory_only, true);
        assert_eq!(following.window_follows_global, Some(true));
    }

    #[test]
    fn apply_limited_to_defaults_keeps_customised_fields() {
        let mapped = MappedSettings {
            memory_mb: Some(4096),
            java: Some(PathBuf::from(r"C:\jdk\bin\javaw.exe")),
            jvm_args: Some("-Xss4M".into()),
            resolution: Some(Resolution {
                width: 854,
                height: 480,
            }),
            fullscreen: Some(true),
            isolation: Some(IsolationOverride::Disabled),
            description: Some("樱花生存".into()),
            ignored: Vec::new(),
        };

        // 全是默认值：全部写入。只有空白的 JVM 参数也算默认。
        let mut settings = VersionSettings {
            jvm_args: "  ".into(),
            ..Default::default()
        };
        assert!(apply_mapped(&mut settings, &mapped, true).is_empty());
        assert_eq!(settings.memory_mb, Some(4096));
        assert_eq!(settings.jvm_args, "-Xss4M");
        assert_eq!(settings.isolation, IsolationOverride::Disabled);

        // 全都自定义过：一项不动，全部报为保留。
        let customised = VersionSettings {
            memory_mb: Some(2048),
            java: JavaSelection::Path(PathBuf::from(r"D:\java\bin\java.exe")),
            jvm_args: "-Xss1M".into(),
            resolution: Resolution {
                width: 1920,
                height: 1080,
            },
            fullscreen: true,
            isolation: IsolationOverride::Enabled,
            description: Some("原有介绍".into()),
            ..Default::default()
        };
        let mut settings = customised.clone();
        let kept = apply_mapped(&mut settings, &mapped, true);
        assert_eq!(settings, customised);
        assert_eq!(
            kept,
            vec![
                SettingField::MemoryMb,
                SettingField::Java,
                SettingField::JvmArgs,
                SettingField::Resolution,
                SettingField::Fullscreen,
                SettingField::Isolation,
                SettingField::Description,
            ]
        );

        // 只自定义过内存：内存保留，其余写入；映射里没有的项不报保留。
        let mut settings = VersionSettings {
            memory_mb: Some(2048),
            ..Default::default()
        };
        let partial = MappedSettings {
            memory_mb: Some(4096),
            jvm_args: Some("-Xss4M".into()),
            ..Default::default()
        };
        assert_eq!(
            apply_mapped(&mut settings, &partial, true),
            vec![SettingField::MemoryMb]
        );
        assert_eq!(settings.memory_mb, Some(2048));
        assert_eq!(settings.jvm_args, "-Xss4M");
    }

    #[test]
    fn without_drops_listed_fields_and_keeps_ignored() {
        let mapped = MappedSettings {
            memory_mb: Some(4096),
            jvm_args: Some("-Xss4M".into()),
            fullscreen: Some(true),
            ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
            ..Default::default()
        };
        assert!(!mapped.is_empty());
        let rest = mapped.without(&[SettingField::MemoryMb, SettingField::Fullscreen]);
        assert_eq!(
            rest,
            MappedSettings {
                jvm_args: Some("-Xss4M".into()),
                ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
                ..Default::default()
            }
        );
        let none = rest.without(&[SettingField::JvmArgs]);
        assert!(none.is_empty());
        assert_eq!(none.ignored.len(), 1);
        assert!(MappedSettings::default().is_empty());
    }

    #[test]
    fn newer_settings_file_wins() {
        let earlier = SystemTime::UNIX_EPOCH;
        let later = earlier + std::time::Duration::from_secs(60);
        let pcl = ForeignLaunchSettings {
            max_memory_mb: Some(2048),
            ..Default::default()
        };
        let hmcl = ForeignLaunchSettings {
            max_memory_mb: Some(4096),
            ..Default::default()
        };
        assert_eq!(newer_settings(None, None), None);
        assert_eq!(
            newer_settings(Some((pcl.clone(), later)), Some((hmcl.clone(), earlier))),
            Some((SettingsSource::Pcl, pcl.clone()))
        );
        assert_eq!(
            newer_settings(Some((pcl.clone(), earlier)), Some((hmcl.clone(), later))),
            Some((SettingsSource::Hmcl, hmcl.clone()))
        );
        assert_eq!(
            newer_settings(None, Some((hmcl.clone(), earlier))),
            Some((SettingsSource::Hmcl, hmcl))
        );
    }

    /// 在 `dir` 下建文件（中间目录一并建）。
    fn touch(dir: &Path, relative: &str) {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }

    fn shape_of(build: impl FnOnce(&Path)) -> Option<FolderShape> {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("picked");
        fs::create_dir(&root).unwrap();
        build(&root);
        classify_folder(&root).unwrap()
    }

    #[test]
    fn classifies_each_kind_of_folder() {
        use FolderShape::*;
        assert_eq!(shape_of(|d| touch(d, "instance.cfg")), Some(PrismInstance));
        assert_eq!(
            shape_of(|d| touch(d, "minecraftinstance.json")),
            Some(CurseForgeInstance)
        );
        assert_eq!(shape_of(|d| touch(d, "app.db")), Some(ModrinthAppData));
        assert_eq!(
            shape_of(|d| touch(d, "prismlauncher.cfg")),
            Some(PrismData(ForeignLauncher::Prism))
        );
        assert_eq!(
            shape_of(|d| touch(d, "polymc.cfg")),
            Some(PrismData(ForeignLauncher::Prism))
        );
        assert_eq!(
            shape_of(|d| touch(d, "multimc.cfg")),
            Some(PrismData(ForeignLauncher::MultiMc))
        );
        assert_eq!(
            shape_of(|d| fs::create_dir(d.join("Instances")).unwrap()),
            Some(CurseForgeRoot)
        );
        assert_eq!(
            shape_of(|d| touch(d, "Create Together/minecraftinstance.json")),
            Some(CurseForgeRoot)
        );
        assert_eq!(
            shape_of(|d| touch(d, "1.21.1 Fabric/instance.cfg")),
            Some(PrismInstances(ForeignLauncher::Prism))
        );
        assert_eq!(
            shape_of(|d| {
                touch(d, "readme.txt");
                fs::create_dir(d.join("saves")).unwrap();
            }),
            None
        );
    }

    #[test]
    fn earlier_marks_win_over_later_ones() {
        use FolderShape::*;
        assert_eq!(
            shape_of(|d| {
                touch(d, "instance.cfg");
                touch(d, "minecraftinstance.json");
                touch(d, "app.db");
            }),
            Some(PrismInstance)
        );
        assert_eq!(
            shape_of(|d| {
                touch(d, "app.db");
                touch(d, "prismlauncher.cfg");
            }),
            Some(ModrinthAppData)
        );
        // Prism 改名前的旧设置文件留在数据目录里时仍是 Prism。
        assert_eq!(
            shape_of(|d| {
                touch(d, "multimc.cfg");
                touch(d, "prismlauncher.cfg");
            }),
            Some(PrismData(ForeignLauncher::Prism))
        );
        assert_eq!(
            shape_of(|d| {
                touch(d, "prismlauncher.cfg");
                fs::create_dir(d.join("Instances")).unwrap();
            }),
            Some(PrismData(ForeignLauncher::Prism))
        );
        assert_eq!(
            shape_of(|d| {
                touch(d, "a/instance.cfg");
                touch(d, "b/minecraftinstance.json");
            }),
            Some(CurseForgeRoot)
        );
    }

    /// PCL、HMCL 为 Forge 安装器放的 launcher_profiles.json（PCL 的游戏目录里跑过 Forge、NeoForge 安装器后还会多一个
    /// forge、NeoForge 配置）：按那个启动器的游戏目录报，不列成官方启动器的安装配置。官方启动器自己的配置照旧；后来又
    /// 装了官方启动器、它的配置与占位配置同在一份文件里时，也按官方启动器读。
    #[test]
    fn placeholder_profiles_mark_another_launchers_game_directory() {
        let pcl = r#"{
    "profiles":  {
        "PCL": {
            "icon": "Grass",
            "name": "PCL",
            "lastVersionId": "latest-release",
            "type": "latest-release",
            "lastUsed": "2026-12-14T10:00:00.0000Z"
        }
    },
    "selectedProfile": "PCL",
    "clientToken": "23323323323323323323323323323333"
}"#;
        let hmcl = r#"{"selectedProfile": "(Default)","profiles": {"(Default)": {"name": "(Default)"}},"clientToken": "88888888-8888-8888-8888-888888888888"}"#;
        let pcl_with_forge = serde_json::json!({ "profiles": {
            "PCL": { "name": "PCL", "type": "latest-release", "lastVersionId": "latest-release" },
            "forge": { "name": "forge", "type": "custom", "lastVersionId": "1.20.1-forge-47.2.0" }
        } })
        .to_string();
        let hmcl_with_neoforge = serde_json::json!({ "profiles": {
            "(Default)": { "name": "(Default)" },
            "NeoForge": { "name": "NeoForge", "type": "custom", "lastVersionId": "neoforge-21.1.77" }
        } })
        .to_string();
        let official = r#"{"profiles":{"6e1c2a0b":{"name":"","type":"latest-release","lastVersionId":"latest-release","icon":"Grass"}}}"#;
        let pcl_then_official = serde_json::json!({ "profiles": {
            "PCL": { "name": "PCL", "type": "latest-release", "lastVersionId": "latest-release" },
            "forge": { "name": "forge", "type": "custom", "lastVersionId": "1.20.1-forge-47.2.0" },
            "6e1c2a0b": { "name": "", "type": "latest-release", "lastVersionId": "latest-release" },
            "c0ffee00": { "name": "生存", "type": "custom", "lastVersionId": "1.20.1-forge-47.2.0", "javaArgs": "-Xmx6G" }
        } })
        .to_string();
        let hmcl_then_official = serde_json::json!({ "profiles": {
            "(Default)": { "name": "(Default)" },
            "6e1c2a0b": { "name": "", "type": "latest-release", "lastVersionId": "latest-release" }
        } })
        .to_string();
        let shape = |content: &str| {
            shape_of(|d| fs::write(d.join("launcher_profiles.json"), content).unwrap())
        };
        for content in [
            pcl,
            hmcl,
            pcl_with_forge.as_str(),
            hmcl_with_neoforge.as_str(),
            r#"{"selectedProfile": "PCL"}"#,
        ] {
            assert_eq!(
                shape(content),
                Some(FolderShape::GameDirectory),
                "{content}"
            );
        }
        for content in [
            official,
            pcl_then_official.as_str(),
            hmcl_then_official.as_str(),
        ] {
            assert_eq!(shape(content), Some(FolderShape::OfficialData), "{content}");
        }

        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("launcher_profiles.json"), pcl).unwrap();
        let err = scan_folder(temp.path(), ForeignUnsupportedReason::GameDirectory).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceUnsupported { dir, reason }
                if dir == temp.path() && *reason == ForeignUnsupportedReason::GameDirectory),
            "{err:?}"
        );
    }

    /// PCL 没装过 Forge、没用微软账户启动时，新版 HMCL 一直不写 launcher_profiles.json：`versions/` 下有版本就按游戏
    /// 目录报。只有空的 `versions/`、或里面的文件夹没有同名的版本 JSON 时仍认不出。
    #[test]
    fn versions_without_a_profiles_file_mark_a_game_directory() {
        assert_eq!(
            shape_of(|d| {
                touch(d, "versions/1.20.1-Forge/1.20.1-Forge.json");
                touch(d, "PCL/Setup.ini");
            }),
            Some(FolderShape::GameDirectory)
        );
        assert_eq!(
            shape_of(|d| {
                fs::create_dir(d.join("versions")).unwrap();
                touch(d, "versions/半成品/natives/lwjgl.dll");
                touch(d, "versions/readme.json");
            }),
            None
        );

        let temp = tempfile::tempdir().unwrap();
        touch(temp.path(), "versions/1.21.1/1.21.1.json");
        let err = scan_folder(temp.path(), ForeignUnsupportedReason::GameDirectory).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceUnsupported { dir, reason }
                if dir == temp.path() && *reason == ForeignUnsupportedReason::GameDirectory),
            "{err:?}"
        );
    }

    /// 认成游戏目录的文件夹是落樱自己的游戏目录时不称作其他启动器的：当前的说版本已在实例库里，设置里已添加的说切换过去
    /// 即可。没添加过的照旧按其他启动器的游戏目录报。
    #[tokio::test]
    async fn own_game_directories_are_not_called_another_launchers() {
        let temp = tempfile::tempdir().unwrap();
        let current = temp.path().join("Petalfall").join(".minecraft");
        let added = temp.path().join("HMCL").join(".minecraft");
        let other = temp.path().join("PCL2").join(".minecraft");
        for dir in [&current, &added, &other] {
            touch(dir, "versions/1.21.1/1.21.1.json");
        }
        let mut petalfall = Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            temp.path().join("data"),
            current.clone(),
        );
        petalfall.add_game_directory("HMCL", added.clone());

        let reason_for = |path: PathBuf| {
            let petalfall = &petalfall;
            async move {
                match petalfall.scan_foreign_folder(&path).await.unwrap_err() {
                    CoreError::ForeignInstanceUnsupported { dir, reason } if dir == path => reason,
                    err => panic!("{err:?}"),
                }
            }
        };
        assert_eq!(
            reason_for(current).await,
            ForeignUnsupportedReason::CurrentGameDirectory
        );
        assert_eq!(
            reason_for(added.clone()).await,
            ForeignUnsupportedReason::AddedGameDirectory
        );
        assert_eq!(
            reason_for(other).await,
            ForeignUnsupportedReason::GameDirectory
        );
        assert_eq!(
            CoreError::ForeignInstanceUnsupported {
                dir: added.clone(),
                reason: ForeignUnsupportedReason::AddedGameDirectory,
            }
            .to_string(),
            format!(
                "无法导入 {}：此文件夹已是落樱的游戏目录。请在「游戏目录」中切换到此文件夹，其中的版本将直接作为实例显示",
                added.display()
            )
        );
    }

    #[test]
    fn instances_folder_under_multimc_data_dir_is_multimc() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("MultiMC");
        touch(&data, "multimc.cfg");
        touch(&data, "instances/1.20.1 Forge/instance.cfg");
        assert_eq!(
            classify_folder(&data.join("instances")).unwrap(),
            Some(FolderShape::PrismInstances(ForeignLauncher::MultiMc))
        );
    }

    #[test]
    fn missing_folder_is_an_error_not_an_unknown_folder() {
        let temp = tempfile::tempdir().unwrap();
        let err = classify_folder(&temp.path().join("gone")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    /// 给「最新」配置定版本取的清单：取不到时只问一次、不按退避重试，也不留结论；取到之后再扫描与预览共用这一份，
    /// 不再联网。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn latest_versions_are_fetched_once_without_retrying_then_shared() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        crate::modpack::tests::mount_vanilla(&server).await;
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join(".minecraft");
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("launcher_profiles.json"),
            r#"{"profiles":{"release":{"name":"","type":"latest-release","lastVersionId":"latest-release"}}}"#,
        )
        .unwrap();
        let petalfall = crate::modpack::tests::petalfall(temp.path(), &server);
        let manifest_requests = || async {
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|request| request.url.path() == "/manifest.json")
                .count()
        };

        let offline = petalfall.scan_foreign_folder(&data).await.unwrap();
        assert!(offline.instances.is_empty(), "{:?}", offline.instances);
        assert_eq!(offline.broken.len(), 1);
        assert_eq!(manifest_requests().await, 1);

        let online = petalfall.scan_foreign_folder(&data).await.unwrap();
        let versions: Vec<&str> = online
            .instances
            .iter()
            .map(|instance| instance.minecraft.as_str())
            .collect();
        assert_eq!(versions, ["test"]);
        let read = petalfall
            .read_foreign_instance(&online.instances[0].source)
            .await
            .unwrap();
        assert_eq!(read.minecraft, "test");
        assert_eq!(manifest_requests().await, 2);
    }

    #[test]
    fn unrecognised_folder_is_unsupported() {
        let temp = tempfile::tempdir().unwrap();
        let err = scan_folder(temp.path(), ForeignUnsupportedReason::GameDirectory).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceUnsupported { dir, reason }
                if dir == temp.path() && *reason == ForeignUnsupportedReason::Unrecognized),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!(
                "无法导入 {}：未识别出其他启动器的实例",
                temp.path().display()
            )
        );
    }
}
