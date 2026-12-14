//! Prism Launcher 与 MultiMC：实例文件夹的 `instance.cfg` 与 `mmc-pack.json`，启动器数据目录的全局设置文件。
//!
//! cfg 有两种写法：带 `ConfigVersion` 的由 QSettings 按 INI 写（键在 `[General]` 段，值按 Qt 的规则转义、加引号）；
//! 没有 `ConfigVersion` 的是旧版逐行写的 `键=值`。两种都只读不写。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use petalfall_modpack::{PackLoader, PackLoaderKind};
use serde::Deserialize;

use crate::error::{CoreError, Result};
use crate::failure::FailureReason;
use crate::modpack::strip_minecraft_prefix;

use super::{
    ForeignBroken, ForeignInstance, ForeignInstanceRef, ForeignInvalidReason,
    ForeignLaunchSettings, ForeignLauncher, ForeignSource, ForeignUnsupportedReason, INSTANCE_CFG,
    IgnoredReason, IgnoredSetting, MULTIMC_CFG, PRISM_CFGS, UnsupportedComponent,
    data_dir_launcher, json_problem,
};

/// 组件清单文件。
const PACK_FILE: &str = "mmc-pack.json";
/// 实例对组件的自定义修改放在这里，一个组件一份 `<uid>.json`。
const PATCHES_DIR: &str = "patches";
/// 数据目录的全局设置里没写 `InstanceDir` 时实例所在的子文件夹。
const DEFAULT_INSTANCE_DIR: &str = "instances";
/// 便携版解压出来的文件夹名。
const MULTIMC_FOLDER: &str = "MultiMC";
/// 有这个键的 cfg 由 QSettings 写成。
const CONFIG_VERSION: &str = "ConfigVersion";
/// 当前唯一的实例类型；缺省或为空时启动器同样按它处理。
const ONE_SIX: &str = "OneSix";

const MINECRAFT_UID: &str = "net.minecraft";
/// 随原版或加载器自动带上的组件：安装原版与加载器时一并装好，不算不导入的组件。
const BUNDLED_UIDS: [&str; 4] = [
    "net.fabricmc.intermediary",
    "org.quiltmc.hashed",
    "org.lwjgl",
    "org.lwjgl3",
];
/// 启动前后执行的命令与包装命令（由 `OverrideCommands` 控制），以及不迁移的原因：启动前、退出后命令落樱有对应的
/// 设置项，但只由玩家本人填写；另外两个没有对应的设置项。
const COMMAND_KEYS: [(&str, IgnoredReason); 4] = [
    ("PreLoadCommand", IgnoredReason::NoCounterpart),
    ("PreLaunchCommand", IgnoredReason::EnterManually),
    ("WrapperCommand", IgnoredReason::NoCounterpart),
    ("PostExitCommand", IgnoredReason::EnterManually),
];

/// 默认位置：`%APPDATA%\PrismLauncher`（Prism），以及 MultiMC 的几处便携位置。只返回含 cfg 的。
pub(super) fn default_roots() -> Vec<(ForeignLauncher, PathBuf)> {
    existing_roots(default_candidates())
}

/// 可能是启动器数据目录的位置。便携版没有固定位置，只能按常见的解压位置找。
fn default_candidates() -> Vec<PathBuf> {
    let env_dir = |key: &str| {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let mut candidates = Vec::new();
    if let Some(appdata) = env_dir("APPDATA") {
        candidates.push(appdata.join("PrismLauncher"));
    }
    if let Some(profile) = env_dir("USERPROFILE") {
        candidates.push(profile.join(MULTIMC_FOLDER));
        candidates.push(profile.join("Desktop").join(MULTIMC_FOLDER));
        candidates.push(profile.join("Downloads").join(MULTIMC_FOLDER));
    }
    candidates.push(PathBuf::from(r"C:\").join(MULTIMC_FOLDER));
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = env_dir(key) {
            candidates.push(base.join(MULTIMC_FOLDER));
        }
    }
    candidates
}

/// 留下含全局设置文件的目录，是哪一家按设置文件认（与认用户选的文件夹同一口径）。同一目录只留一次，不分大小写。
fn existing_roots(candidates: Vec<PathBuf>) -> Vec<(ForeignLauncher, PathBuf)> {
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|dir| seen.insert(dir.to_string_lossy().to_lowercase()))
        .filter_map(|dir| data_dir_launcher(&dir).map(|launcher| (launcher, dir)))
        .collect()
}

/// `root` 是启动器数据目录（含 cfg，按其 InstanceDir 找实例目录），或直接是放实例的文件夹。
///
/// 只有含 `instance.cfg` 的子文件夹算实例；读不出的列进 `broken`，不牵连别的实例。
pub(super) fn scan_root(launcher: ForeignLauncher, root: &Path) -> Result<ForeignSource> {
    let instances_dir = match global_settings_file(root) {
        Some(cfg) => instances_dir(root, &read_cfg(&cfg)?),
        None => root.to_owned(),
    };
    let entries = std::fs::read_dir(&instances_dir).map_err(|err| io_error(&instances_dir, err))?;
    let mut dirs = Vec::new();
    for entry in entries {
        let dir = entry.map_err(|err| io_error(&instances_dir, err))?.path();
        if dir.join(INSTANCE_CFG).is_file() {
            dirs.push(dir);
        }
    }
    dirs.sort();

    let mut instances = Vec::new();
    let mut broken = Vec::new();
    for dir in dirs {
        match read_instance(Some(launcher), &dir) {
            Ok(instance) => instances.push(instance),
            Err(err) => {
                let reason = FailureReason::from(&err);
                tracing::warn!(
                    launcher = launcher.display_name(),
                    dir = %dir.display(),
                    error = %reason,
                    "读取其他启动器的实例失败"
                );
                broken.push(ForeignBroken {
                    dir,
                    reason,
                    profile: None,
                });
            }
        }
    }
    Ok(ForeignSource {
        launcher,
        root: root.to_owned(),
        instances,
        broken,
    })
}

/// 数据目录里的全局设置文件。先认现在的文件名，没有时依次退回改名前的旧名。
fn global_settings_file(root: &Path) -> Option<PathBuf> {
    PRISM_CFGS
        .iter()
        .chain([&MULTIMC_CFG])
        .map(|name| root.join(name))
        .find(|path| path.is_file())
}

/// 全局设置的 `InstanceDir`：相对路径相对数据目录，绝对路径原样使用（`join` 遇到绝对路径即取它）。
fn instances_dir(root: &Path, cfg: &Cfg) -> PathBuf {
    let configured = cfg
        .get("InstanceDir")
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .unwrap_or(DEFAULT_INSTANCE_DIR);
    root.join(configured)
}

/// 读一个实例文件夹。`launcher` 为 None 时按上两级目录里的 cfg 认（含 multimc.cfg 为 MultiMc，否则 Prism）。
pub(super) fn read_instance(
    launcher: Option<ForeignLauncher>,
    dir: &Path,
) -> Result<ForeignInstance> {
    let owner = owning_data_dir(dir);
    let launcher = launcher.unwrap_or_else(|| {
        owner
            .as_ref()
            .map_or(ForeignLauncher::Prism, |(launcher, _)| *launcher)
    });

    let cfg = read_cfg(&dir.join(INSTANCE_CFG))?;
    if cfg
        .get("InstanceType")
        .is_some_and(|kind| !kind.is_empty() && kind != ONE_SIX)
    {
        return Err(CoreError::ForeignInstanceUnsupported {
            dir: dir.to_owned(),
            reason: ForeignUnsupportedReason::InstanceType,
        });
    }
    let pack = read_pack(dir)?;
    let settings = launch_settings(&cfg, owner.as_ref().map(|(_, data_dir)| data_dir.as_path()));
    let name = cfg
        .get("name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| folder_name(dir), str::to_owned);

    Ok(ForeignInstance {
        source: ForeignInstanceRef::Folder {
            launcher,
            dir: dir.to_owned(),
        },
        name,
        game_dir: game_root(dir),
        skip_top_level: Vec::new(),
        minecraft: pack.minecraft,
        loader: pack.loader,
        settings,
        unsupported: pack.unsupported,
        profile: None,
    })
}

/// 导出成压缩包的实例里读到的内容（整合包导入用）。读法与实例文件夹相同，只是文件内容已从压缩包里取出来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExportedInstance {
    /// cfg 里的实例名；没写或为空时为 `None`。
    pub(crate) name: Option<String>,
    /// cfg 里的实例介绍。
    pub(crate) notes: Option<String>,
    pub(crate) minecraft: String,
    pub(crate) loader: Option<PackLoader>,
    pub(crate) unsupported: Vec<UnsupportedComponent>,
    /// 实例单独设置了 JVM 参数。
    pub(crate) jvm_args: bool,
    /// 实例单独设置了启动前后执行的命令或包装命令。
    pub(crate) commands: bool,
}

/// 读导出的实例：`cfg` 与 `pack` 是 instance.cfg 与 mmc-pack.json 的内容，`dir` 是它们在压缩包里的位置（报错用），
/// `patches` 是压缩包里实例的 `patches/`。
pub(crate) fn read_exported_instance(
    cfg: &[u8],
    pack: &[u8],
    dir: &Path,
    patches: &mut dyn Patches,
) -> Result<ExportedInstance> {
    let cfg = cfg_from_bytes(cfg);
    if cfg
        .get("InstanceType")
        .is_some_and(|kind| !kind.is_empty() && kind != ONE_SIX)
    {
        return Err(CoreError::ForeignInstanceUnsupported {
            dir: dir.to_owned(),
            reason: ForeignUnsupportedReason::InstanceType,
        });
    }
    let pack = parse_pack(pack, dir, patches)?;
    let settings = launch_settings(&cfg, None);
    let text = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    Ok(ExportedInstance {
        name: text(cfg.get("name")),
        notes: text(settings.description.as_deref()),
        minecraft: pack.minecraft,
        loader: pack.loader,
        unsupported: pack.unsupported,
        jvm_args: settings
            .jvm_args
            .as_deref()
            .is_some_and(|args| !args.trim().is_empty()),
        commands: settings
            .ignored
            .iter()
            .any(|ignored| COMMAND_KEYS.iter().any(|(key, _)| *key == ignored.key)),
    })
}

/// 实例所在启动器的数据目录与是哪一家：实例放在数据目录下的 `instances` 一类子文件夹时，上两级就是数据目录。
/// 实例目录设在别处时认不出，为 None。
fn owning_data_dir(dir: &Path) -> Option<(ForeignLauncher, PathBuf)> {
    let data_dir = dir.parent()?.parent()?;
    data_dir_launcher(data_dir).map(|launcher| (launcher, data_dir.to_owned()))
}

fn folder_name(dir: &Path) -> String {
    dir.file_name().map_or_else(
        || dir.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// 游戏文件夹：`.minecraft` 存在且 `minecraft` 不存在时用 `.minecraft`，否则用 `minecraft`。实例从未启动过时
/// 两个都还没有，仍指向 `minecraft`。
fn game_root(dir: &Path) -> PathBuf {
    let plain = dir.join("minecraft");
    let dotted = dir.join(".minecraft");
    if dotted.exists() && !plain.exists() {
        dotted
    } else {
        plain
    }
}

// ---- 启动设置 ----

/// 按实例的 `Override*` 开关取单独设置过的项。开关关着时这些键里留的是旧值，实例实际跟随全局设置，不迁移。
fn launch_settings(cfg: &Cfg, data_dir: Option<&Path>) -> ForeignLaunchSettings {
    let mut reader = SettingsReader {
        cfg,
        ignored: Vec::new(),
    };
    let mut settings = ForeignLaunchSettings::default();

    if reader.flag(&["OverrideMemory"]) {
        settings.max_memory_mb = reader.number(&["MaxMemAlloc", "MaxMemoryAlloc"]);
        if let Some((key, _)) = cfg.first(&["MinMemAlloc", "MinMemoryAlloc"]) {
            reader.ignore(key, IgnoredReason::MaxMemoryOnly);
        }
    }

    // AutomaticJava 开着时启动器自己挑选 Java，与落樱的自动选择相同，不迁移指定的路径。
    if reader.flag(&["OverrideJavaLocation"]) && !reader.flag(&["AutomaticJava"]) {
        settings.java = cfg
            .get("JavaPath")
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(|path| resolve_java(path, data_dir));
    }

    if reader.flag(&["OverrideJavaArgs"]) {
        settings.jvm_args = cfg.get("JvmArgs").map(str::to_owned);
    }

    if reader.flag(&["OverrideWindow"]) {
        if let Some((key, true)) = reader.bool_value(&["LaunchMaximized", "MCWindowMaximize"]) {
            reader.ignore(key, IgnoredReason::MaximizedWindow);
        }
        let width = reader.number(&["MinecraftWinWidth", "MCWindowWidth"]);
        let height = reader.number(&["MinecraftWinHeight", "MCWindowHeight"]);
        if let (Some(width), Some(height)) = (width, height) {
            settings.resolution = Some((width, height));
        }
    }

    if reader.flag(&["OverrideCommands", "OverrideLaunchCmd"]) {
        for (key, reason) in COMMAND_KEYS {
            if cfg
                .get(key)
                .is_some_and(|command| !command.trim().is_empty())
            {
                reader.ignore(key, reason);
            }
        }
    }

    // Env 是 JSON 对象写成的字符串，`{}` 为没有设置变量。
    if reader.flag(&["OverrideEnv"])
        && cfg
            .get("Env")
            .is_some_and(|env| !matches!(env.trim(), "" | "{}"))
    {
        reader.ignore("Env", IgnoredReason::EnterManually);
    }

    settings.description = cfg.get("notes").map(str::to_owned);
    settings.ignored = reader.ignored;
    settings
}

/// 便携版里的相对路径相对启动器数据目录（启动器以数据目录为工作目录）。认不出数据目录时原样保留，
/// 映射时按「不是绝对路径」不迁移。
fn resolve_java(path: &str, data_dir: Option<&Path>) -> PathBuf {
    let path = PathBuf::from(path);
    match data_dir {
        Some(data_dir) if path.is_relative() => data_dir.join(path),
        _ => path,
    }
}

/// 读设置值并记下读到却不迁移的项。单个值无效只让这一项不迁移，不让整个实例导入不了。
struct SettingsReader<'a> {
    cfg: &'a Cfg,
    ignored: Vec<IgnoredSetting>,
}

impl SettingsReader<'_> {
    fn ignore(&mut self, key: &str, reason: IgnoredReason) {
        self.ignored.push(IgnoredSetting {
            key: key.to_owned(),
            reason,
        });
    }

    /// 先主名后别名，返回读到的键名与取值；取值不是 true、false 时记为无效。
    fn bool_value(&mut self, keys: &[&'static str]) -> Option<(&'static str, bool)> {
        let (key, value) = self.cfg.first(keys)?;
        let parsed = parse_bool(value);
        if parsed.is_none() {
            self.ignore(key, IgnoredReason::InvalidValue);
        }
        parsed.map(|value| (key, value))
    }

    /// 开关：没写为关（各开关的默认值都是关）。
    fn flag(&mut self, keys: &[&'static str]) -> bool {
        self.bool_value(keys).is_some_and(|(_, value)| value)
    }

    /// 非负整数；空值为没写。
    fn number(&mut self, keys: &[&'static str]) -> Option<u32> {
        let (key, value) = self.cfg.first(keys)?;
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let parsed = value.parse().ok();
        if parsed.is_none() {
            self.ignore(key, IgnoredReason::InvalidValue);
        }
        parsed
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

// ---- mmc-pack.json ----

/// 先只认格式版本：别的格式版本里组件可能是另一种形状，不能先按组件去读、报成取值无效。
#[derive(Deserialize)]
struct PackFormat {
    #[serde(rename = "formatVersion", default)]
    format_version: serde_json::Value,
}

/// 认过格式版本再按组件的形状从原文读一遍：从原文读，取值不对时才报得出行列。
#[derive(Deserialize)]
struct RawPack {
    #[serde(default)]
    components: Vec<RawComponent>,
}

#[derive(Deserialize)]
struct RawComponent {
    uid: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(rename = "cachedVersion", default)]
    cached_version: Option<String>,
    #[serde(rename = "cachedName", default)]
    cached_name: Option<String>,
    #[serde(default)]
    disabled: bool,
}

impl RawComponent {
    /// 给人看的名字：启动器缓存的组件名，没有时用 uid。
    fn display_name(&self) -> String {
        self.cached_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.uid)
            .to_owned()
    }

    /// 组件版本。依赖组件可能只记着解析出的 `cachedVersion`。
    fn version(&self) -> Option<&str> {
        [&self.version, &self.cached_version]
            .into_iter()
            .flatten()
            .map(|version| version.trim())
            .find(|version| !version.is_empty())
    }
}

/// 组件清单读出的结果。
struct Pack {
    minecraft: String,
    loader: Option<PackLoader>,
    unsupported: Vec<UnsupportedComponent>,
}

fn loader_kind(uid: &str) -> Option<PackLoaderKind> {
    match uid {
        "net.fabricmc.fabric-loader" => Some(PackLoaderKind::Fabric),
        "org.quiltmc.quilt-loader" => Some(PackLoaderKind::Quilt),
        "net.minecraftforge" => Some(PackLoaderKind::Forge),
        "net.neoforged" => Some(PackLoaderKind::NeoForge),
        _ => None,
    }
}

/// 借用 Forge、Fabric 组件的加载器，按补丁加进来的库的组名认：Cleanroom 的实例模板把自己写成对 Forge 组件的补丁，
/// Legacy Fabric、Ornithe（安装器生成的实例，配 Fabric 或 Quilt）与 Babric 的把中间映射的补丁换成自己的库。落樱装
/// 不了它们，按 Forge、Fabric、Quilt 导入出来的实例启动不了。
const BORROWING_LOADERS: [(&str, &str); 4] = [
    ("com.cleanroommc", "Cleanroom"),
    ("net.legacyfabric", "Legacy Fabric"),
    ("net.ornithemc", "Ornithe"),
    ("babric", "Babric"),
];

/// 不借 Fabric 中间映射组件、自带一个替身组件的加载器，按组件 uid 认：2022 年 3 月到 2025 年 1 月的 Babric 实例模板
/// 把中间映射写成独立组件 `babric.intermediary`（库 `babric:intermediary:b1.7.3`，后来是 `intermediary-upstream`），
/// 这类实例按 Fabric 导入出来同样启动不了。
const REPLACING_COMPONENTS: [(&str, &str); 1] = [("babric.intermediary", "Babric")];

/// 补丁里只读库名：`libraries` 整个换掉组件的库，`+libraries` 往后追加。
#[derive(Deserialize)]
struct RawPatch {
    #[serde(default)]
    libraries: Vec<RawLibrary>,
    #[serde(rename = "+libraries", default)]
    added_libraries: Vec<RawLibrary>,
}

#[derive(Deserialize)]
struct RawLibrary {
    name: String,
}

/// 实例对组件的自定义修改（`patches/<uid>.json`）：实例文件夹看盘，导出的压缩包看条目。
pub(crate) trait Patches {
    /// 有没有对这个组件的自定义修改。
    fn has(&self, uid: &str) -> bool;
    /// 读对这个组件的自定义修改，只对 [`Patches::has`] 为真的组件调用。
    fn read(&mut self, uid: &str) -> Result<Vec<u8>>;
}

/// 实例文件夹里的 `patches/`。
struct PatchDir(PathBuf);

impl PatchDir {
    fn file(&self, uid: &str) -> PathBuf {
        self.0.join(format!("{uid}.json"))
    }
}

impl Patches for PatchDir {
    fn has(&self, uid: &str) -> bool {
        self.file(uid).is_file()
    }

    fn read(&mut self, uid: &str) -> Result<Vec<u8>> {
        let path = self.file(uid);
        std::fs::read(&path).map_err(|err| io_error(&path, err))
    }
}

fn read_pack(dir: &Path) -> Result<Pack> {
    let path = dir.join(PACK_FILE);
    let bytes = std::fs::read(&path).map_err(|err| io_error(&path, err))?;
    parse_pack(&bytes, dir, &mut PatchDir(dir.join(PATCHES_DIR)))
}

/// 读 `dir` 下 mmc-pack.json 的内容 `bytes`，`patches` 是实例对组件的自定义修改。
fn parse_pack(bytes: &[u8], dir: &Path, patches: &mut dyn Patches) -> Result<Pack> {
    let path = dir.join(PACK_FILE);
    let format: PackFormat = serde_json::from_slice(bytes)
        .map_err(|err| invalid(&path, ForeignInvalidReason::Json(json_problem(&err))))?;
    if format.format_version.as_u64() != Some(1) {
        return Err(invalid(&path, ForeignInvalidReason::PackFormat));
    }
    let raw: RawPack = serde_json::from_slice(bytes)
        .map_err(|err| invalid(&path, ForeignInvalidReason::Json(json_problem(&err))))?;
    resolve_pack(&raw.components, dir, &path, patches)
}

/// 停用的组件不看；随原版与加载器带上的组件不报；其余组件与对已认组件的自定义修改（`patches/<uid>.json`）
/// 列为不导入。加载器与随附组件的补丁换成了借用它们的加载器（[`BORROWING_LOADERS`]），或有替身组件
/// （[`REPLACING_COMPONENTS`]）时报不支持。
fn resolve_pack(
    components: &[RawComponent],
    dir: &Path,
    path: &Path,
    patches: &mut dyn Patches,
) -> Result<Pack> {
    let mut minecraft = None;
    let mut loaders = Vec::new();
    let mut unsupported = Vec::new();
    let mut patched = Vec::new();
    for component in components.iter().filter(|component| !component.disabled) {
        let uid = component.uid.as_str();
        if uid == MINECRAFT_UID {
            minecraft = Some(component);
        } else if let Some(kind) = loader_kind(uid) {
            loaders.push((kind, component));
        } else if let Some((_, name)) = REPLACING_COMPONENTS
            .iter()
            .find(|(replacing, _)| *replacing == uid)
        {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: dir.to_owned(),
                reason: ForeignUnsupportedReason::PrismLoader {
                    name: (*name).to_owned(),
                },
            });
        } else if !BUNDLED_UIDS.contains(&uid) {
            unsupported.push(UnsupportedComponent::Component {
                name: component.display_name(),
            });
            continue;
        }
        if patches.has(uid) {
            unsupported.push(UnsupportedComponent::Customized {
                name: component.display_name(),
            });
            if uid != MINECRAFT_UID {
                patched.push(uid);
            }
        }
    }
    for uid in patched {
        let bytes = patches.read(uid)?;
        let file = dir.join(PATCHES_DIR).join(format!("{uid}.json"));
        if let Some(name) = borrowing_loader(&bytes, &file)? {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: dir.to_owned(),
                reason: ForeignUnsupportedReason::PrismLoader {
                    name: name.to_owned(),
                },
            });
        }
    }

    let minecraft = minecraft
        .ok_or_else(|| invalid(path, ForeignInvalidReason::NoMinecraft))?
        .version()
        .ok_or_else(|| no_component_version(path, MINECRAFT_UID))?
        .to_owned();
    check_version_segment(path, MINECRAFT_UID, &minecraft)?;
    let loader = match loaders.as_slice() {
        [] => None,
        [(kind, component)] => {
            let version = component
                .version()
                .ok_or_else(|| no_component_version(path, &component.uid))?;
            let version = strip_minecraft_prefix(version, &minecraft);
            check_version_segment(path, &component.uid, version)?;
            Some(PackLoader {
                kind: *kind,
                version: version.to_owned(),
            })
        }
        several => {
            let names: Vec<String> = several
                .iter()
                .map(|(_, component)| component.display_name())
                .collect();
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: dir.to_owned(),
                reason: ForeignUnsupportedReason::SeveralLoaders { names },
            });
        }
    };
    Ok(Pack {
        minecraft,
        loader,
        unsupported,
    })
}

/// 补丁 `bytes` 加进来的库属于哪个借用组件的加载器，`file` 是补丁文件（报错用）。
fn borrowing_loader(bytes: &[u8], file: &Path) -> Result<Option<&'static str>> {
    let patch: RawPatch = serde_json::from_slice(bytes)
        .map_err(|err| invalid(file, ForeignInvalidReason::Json(json_problem(&err))))?;
    Ok(patch
        .libraries
        .iter()
        .chain(&patch.added_libraries)
        .find_map(|library| {
            let group = library.name.split(':').next()?;
            BORROWING_LOADERS
                .iter()
                .find(|(loader_group, _)| *loader_group == group)
                .map(|(_, name)| *name)
        }))
}

/// 游戏与加载器的版本号会拼成 `versions/<版本号>` 去读盘、装原版，也会拼进安装器的下载地址，必须是单个安全的路径段。
fn check_version_segment(path: &Path, uid: &str, version: &str) -> Result<()> {
    petalfall_version::check_path_segment(version).map_err(|problem| {
        invalid(
            path,
            ForeignInvalidReason::UnsafeComponentVersion {
                uid: uid.to_owned(),
                version: version.to_owned(),
                problem,
            },
        )
    })
}

fn no_component_version(path: &Path, uid: &str) -> CoreError {
    invalid(
        path,
        ForeignInvalidReason::NoComponentVersion {
            uid: uid.to_owned(),
        },
    )
}

// ---- cfg ----

/// 解析后的 cfg。`[General]` 段与不在任何段里的键不带前缀，其他段的键为 `段名/键`。
struct Cfg {
    values: HashMap<String, String>,
}

impl Cfg {
    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// 先主名后别名，返回读到的键名与取值。
    fn first(&self, keys: &[&'static str]) -> Option<(&'static str, &str)> {
        keys.iter()
            .find_map(|&key| self.get(key).map(|value| (key, value)))
    }
}

fn read_cfg(path: &Path) -> Result<Cfg> {
    let bytes = std::fs::read(path).map_err(|err| io_error(path, err))?;
    Ok(cfg_from_bytes(&bytes))
}

/// 按 UTF-8 读（去掉 BOM）。无效的字节换成替换字符：Qt 读这两种格式时也是这样处理的。
fn cfg_from_bytes(bytes: &[u8]) -> Cfg {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Cfg {
        values: parse_cfg(text),
    }
}

/// 先按 QSettings 读；读不到 `ConfigVersion` 的是旧格式，整份重读。`1.1` 版的值多包了一层引号，
/// 启动器读的时候同样去掉。
fn parse_cfg(text: &str) -> HashMap<String, String> {
    let mut values = parse_qsettings(text);
    match values.get(CONFIG_VERSION).map(String::as_str) {
        None => parse_old_format(text),
        Some("1.1") => {
            for value in values.values_mut() {
                let unquoted = unquote(value);
                if unquoted.len() != value.len() {
                    *value = unquoted.to_owned();
                }
            }
            values
        }
        Some(_) => values,
    }
}

/// 值含 `;`、`=`、`,` 且两端是双引号时去掉这对引号。
fn unquote(value: &str) -> &str {
    if value.contains([';', '=', ','])
        && let Some(inner) = value
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
    {
        return inner;
    }
    value
}

// ---- 旧格式 ----

fn parse_old_format(text: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for raw in text.split('\n') {
        let line = strip_old_comment(raw).trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = unescape_old(value.trim());
        values.insert(key.to_owned(), unquote(&value).to_owned());
    }
    values
}

/// 没被反斜杠转义的 `#` 起到行尾是注释：写入时值里的 `#` 都写成 `\#`。
fn strip_old_comment(line: &str) -> &str {
    let mut previous = None;
    for (index, c) in line.char_indices() {
        if c == '#' && previous != Some('\\') {
            return &line[..index];
        }
        previous = Some(c);
    }
    line
}

/// `\n`、`\t` 换成换行与制表符，其余 `\x` 取 `x`（含 `\#`、`\\`）。
fn unescape_old(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

// ---- QSettings 的 INI ----

fn parse_qsettings(text: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    let mut prefix = String::new();
    for line in qsettings_lines(text) {
        let line = line.trim_start();
        if line.trim_end().is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let name = header
                .split_once(']')
                .map_or(header, |(name, _)| name)
                .trim();
            prefix = if name.eq_ignore_ascii_case("general") {
                String::new()
            } else {
                format!("{name}/")
            };
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let key = format!("{prefix}{key}");
        match qsettings_variant(unescape_qsettings(raw)) {
            Some(value) => values.insert(key, value),
            None => values.remove(&key),
        };
    }
    values
}

/// 切出逻辑行：引号里的换行不断行；反斜杠连同后一个字符原样留给取值时反转义（行尾的反斜杠即续行）；
/// 引号外的 `;` 起到行尾是注释。
fn qsettings_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                    // \r\n 与 \n\r 算一个换行。
                    if let Some(pair) =
                        chars.next_if(|&after| matches!((next, after), ('\r', '\n') | ('\n', '\r')))
                    {
                        current.push(pair);
                    }
                }
            }
            '"' => {
                in_quotes = !in_quotes;
                current.push(c);
            }
            '\n' | '\r' if !in_quotes => lines.push(std::mem::take(&mut current)),
            ';' if !in_quotes => {
                while chars.next_if(|&c| c != '\n' && c != '\r').is_some() {}
                lines.push(std::mem::take(&mut current));
            }
            c => current.push(c),
        }
    }
    lines.push(current);
    lines
}

/// 按 Qt 的规则还原一个值：双引号成对去掉、引号里原样；反斜杠转义（`\a\b\f\n\r\t\v\"\?\'\\`、`\x` 加十六进制、
/// 反斜杠加八进制，都按 UTF-16 码元，Qt 5 写非 ASCII 字符就是这样）；不认识的转义连同反斜杠一起丢掉；
/// 引号外的首尾空白不算值。不加引号的逗号在 Qt 里表示列表，Qt 写含逗号的字符串时总会加引号，这里按原样保留。
fn unescape_qsettings(raw: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(raw.len());
    // 引号里与转义出来的字符不参与去尾部空白。
    let mut protected = 0;
    let mut in_quotes = false;
    let mut chars = raw.trim_start_matches([' ', '\t']).chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                protected = units.len();
            }
            '\\' => {
                if let Some(escaped) = chars.next() {
                    match escaped {
                        'a' => units.push(0x07),
                        'b' => units.push(0x08),
                        'f' => units.push(0x0c),
                        'n' => units.push(u16::from(b'\n')),
                        'r' => units.push(u16::from(b'\r')),
                        't' => units.push(u16::from(b'\t')),
                        'v' => units.push(0x0b),
                        '"' | '?' | '\'' | '\\' => push_char(&mut units, escaped),
                        'x' => {
                            let mut value: u32 = 0;
                            let mut any = false;
                            while let Some(digit) = chars.peek().and_then(|c| c.to_digit(16)) {
                                chars.next();
                                value = value.wrapping_mul(16).wrapping_add(digit);
                                any = true;
                            }
                            if any {
                                units.push(value as u16);
                            }
                        }
                        '0'..='7' => {
                            let mut value = u32::from(escaped) - u32::from('0');
                            while let Some(digit) = chars.peek().and_then(|c| c.to_digit(8)) {
                                chars.next();
                                value = value.wrapping_mul(8).wrapping_add(digit);
                            }
                            units.push(value as u16);
                        }
                        '\n' | '\r' => {
                            chars.next_if(|&after| {
                                matches!((escaped, after), ('\r', '\n') | ('\n', '\r'))
                            });
                        }
                        _ => {}
                    }
                }
                protected = units.len();
            }
            c => {
                push_char(&mut units, c);
                if in_quotes {
                    protected = units.len();
                }
            }
        }
    }
    while units.len() > protected && matches!(units.last(), Some(&0x20 | &0x09)) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

fn push_char(units: &mut Vec<u16>, c: char) {
    let mut buf = [0; 2];
    units.extend_from_slice(c.encode_utf16(&mut buf));
}

/// Qt 对以 `@` 开头的值另有含义：`@@` 是转义的 `@`，`@Invalid()` 为没有值，`@ByteArray(…)`、`@String(…)` 取括号里的内容。
fn qsettings_variant(value: String) -> Option<String> {
    let Some(rest) = value.strip_prefix('@') else {
        return Some(value);
    };
    if rest.starts_with('@') {
        return Some(rest.to_owned());
    }
    if value == "@Invalid()" {
        return None;
    }
    for wrapper in ["ByteArray(", "String("] {
        if let Some(inner) = rest
            .strip_prefix(wrapper)
            .and_then(|inner| inner.strip_suffix(')'))
        {
            return Some(inner.to_owned());
        }
    }
    Some(value)
}

// ---- 错误 ----

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

fn invalid(path: &Path, reason: ForeignInvalidReason) -> CoreError {
    CoreError::ForeignInstanceInvalid {
        path: path.to_owned(),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    fn write(dir: &Path, relative: &str, content: &str) {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn pack(components: serde_json::Value) -> String {
        serde_json::to_string_pretty(&json!({ "components": components, "formatVersion": 1 }))
            .unwrap()
    }

    /// 启动器实际写出的 Fabric 实例的组件组合。
    fn fabric_pack() -> String {
        pack(json!([
            {
                "cachedName": "Minecraft",
                "cachedRequires": [{ "suggests": "3.3.3", "uid": "org.lwjgl3" }],
                "cachedVersion": "1.21.1",
                "important": true,
                "uid": "net.minecraft",
                "version": "1.21.1"
            },
            {
                "cachedName": "LWJGL 3",
                "cachedVersion": "3.3.3",
                "cachedVolatile": true,
                "dependencyOnly": true,
                "uid": "org.lwjgl3",
                "version": "3.3.3"
            },
            {
                "cachedName": "Intermediary Mappings",
                "cachedVersion": "1.21.1",
                "cachedVolatile": true,
                "dependencyOnly": true,
                "uid": "net.fabricmc.intermediary",
                "version": "1.21.1"
            },
            {
                "cachedName": "Fabric Loader",
                "cachedVersion": "0.16.9",
                "uid": "net.fabricmc.fabric-loader",
                "version": "0.16.9"
            }
        ]))
    }

    fn vanilla_pack(minecraft: &str) -> String {
        pack(json!([
            { "cachedName": "Minecraft", "uid": "net.minecraft", "version": minecraft }
        ]))
    }

    /// 在 `parent` 下建一个实例文件夹。
    fn make_instance(parent: &Path, folder: &str, cfg: &str, pack: &str) -> PathBuf {
        let dir = parent.join(folder);
        write(&dir, INSTANCE_CFG, cfg);
        write(&dir, PACK_FILE, pack);
        dir
    }

    fn ignored(key: &str, reason: IgnoredReason) -> IgnoredSetting {
        IgnoredSetting {
            key: key.to_owned(),
            reason,
        }
    }

    fn fabric(version: &str) -> Option<PackLoader> {
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: version.to_owned(),
        })
    }

    /// 按启动器（Qt 6）实际写出的 instance.cfg 的键形，加上中文名、中文 notes 与 Java 路径。
    #[test]
    fn reads_an_instance_written_by_qt6() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "[General]\n\
            InstanceType=OneSix\n\
            OverrideJavaArgs=false\n\
            name=樱花 生存\n\
            iconKey=flame\n\
            ConfigVersion=1.2\n\
            JoinServerOnLaunch=false\n\
            OverrideCommands=false\n\
            OverrideConsole=false\n\
            OverrideEnv=false\n\
            OverrideGameTime=false\n\
            notes=第一行\\n第二行\n\
            OverrideJavaLocation=true\n\
            OverrideMemory=true\n\
            MaxMemAlloc=6144\n\
            MinMemAlloc=512\n\
            PermGen=128\n\
            OverrideWindow=false\n\
            MinecraftWinWidth=1920\n\
            MinecraftWinHeight=1080\n\
            ManagedPack=false\n\
            lastLaunchTime=1764413791971\n\
            AutomaticJava=false\n\
            JavaPath=C:/Users/樱/.jdks/jdk-21/bin/javaw.exe\n\
            JavaSignature=6d91d9b747c9343ef43f5673dc206a24131326a2\n\
            totalTimePlayed=5764\n\
            \n\
            [UI]\n\
            mods_Page\\Columns=@ByteArray(\\0\\0\\0\\xff\\0\\0\\0\\0\\0\\x1\\0\\v\\x80\\a\\0\\x4L\\0\\0\\x3\\xe8)\n";
        let dir = make_instance(temp.path(), "1.21.1 Fabric", cfg, &fabric_pack());

        let instance = read_instance(Some(ForeignLauncher::Prism), &dir).unwrap();
        assert_eq!(
            instance,
            ForeignInstance {
                source: ForeignInstanceRef::Folder {
                    launcher: ForeignLauncher::Prism,
                    dir: dir.clone(),
                },
                name: "樱花 生存".to_owned(),
                game_dir: dir.join("minecraft"),
                skip_top_level: Vec::new(),
                minecraft: "1.21.1".to_owned(),
                loader: fabric("0.16.9"),
                settings: ForeignLaunchSettings {
                    max_memory_mb: Some(6144),
                    java: Some(PathBuf::from("C:/Users/樱/.jdks/jdk-21/bin/javaw.exe")),
                    description: Some("第一行\n第二行".to_owned()),
                    ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
                    ..Default::default()
                },
                unsupported: Vec::new(),
                profile: None,
            }
        );
    }

    #[test]
    fn qt5_hex_escapes_decode_to_non_ascii_text() {
        // Qt 5 把非 ASCII 字符写成 UTF-16 码元的 \x 转义；紧跟的十六进制数字字符也转义，免得被并进前一个码元。
        // U+20000 在 BMP 之外，写成一对代理码元。
        let values = parse_cfg(
            "[General]\n\
             ConfigVersion=1.2\n\
             name=\\x6a31\\x82b1\\x31\n\
             notes=\\xd840\\xdc00 \\x5907\\x6ce8\n\
             JavaPath=C:/\\x7528\\x6237/jdk/bin/javaw.exe\n",
        );
        assert_eq!(values["name"], "樱花1");
        assert_eq!(values["notes"], "\u{20000} 备注");
        assert_eq!(values["JavaPath"], "C:/用户/jdk/bin/javaw.exe");
    }

    #[test]
    fn qsettings_quotes_escapes_and_comments() {
        let values = parse_cfg(
            "; 开头的注释\n\
             [General]\n\
             ConfigVersion=1.2\n\
             JvmArgs=\"-Dlist=a,b;c -Dkv=x=y\"\n\
             padded=\"  两端有空格  \"\n\
             trailing=值   \n\
             quote=say \\\"hi\\\"\n\
             path=C:\\\\Games\\\\MC\n\
             commented=保留 ; 被注释掉\n\
             argfile=@@C:/args.txt\n\
             bytes=@ByteArray(abc)\n\
             gone=1\n\
             gone=@Invalid()\n\
             multiline=\"第一行\n第二行\"\n\
             continued=前半\\\n后半\n\
             unknown=a\\qb\n\
             octal=\\101\n\
             dup=旧\n\
             dup=新\n\
             [Other]\n\
             name=不是顶层的键\n",
        );
        assert_eq!(values["JvmArgs"], "-Dlist=a,b;c -Dkv=x=y");
        assert_eq!(values["padded"], "  两端有空格  ");
        assert_eq!(values["trailing"], "值");
        assert_eq!(values["quote"], "say \"hi\"");
        assert_eq!(values["path"], r"C:\Games\MC");
        assert_eq!(values["commented"], "保留");
        assert_eq!(values["argfile"], "@C:/args.txt");
        assert_eq!(values["bytes"], "abc");
        assert!(!values.contains_key("gone"));
        assert_eq!(values["multiline"], "第一行\n第二行");
        assert_eq!(values["continued"], "前半后半");
        assert_eq!(values["unknown"], "ab");
        assert_eq!(values["octal"], "A");
        assert_eq!(values["dup"], "新");
        assert!(!values.contains_key("name"));
        assert_eq!(values["Other/name"], "不是顶层的键");
    }

    #[test]
    fn config_version_1_1_values_lose_their_extra_quotes() {
        let text = "[General]\n\
                    ConfigVersion=1.1\n\
                    JvmArgs=\"\\\"-Da=1,2\\\"\"\n\
                    notes=\"\\\"no special\\\"\"\n";
        let values = parse_cfg(text);
        assert_eq!(values["JvmArgs"], "-Da=1,2");
        // 不含 ; = , 的不去引号。
        assert_eq!(values["notes"], "\"no special\"");

        let values = parse_cfg(&text.replace("1.1", "1.2"));
        assert_eq!(values["JvmArgs"], "\"-Da=1,2\"");
    }

    /// 按旧版逐行写出的 instance.cfg 的键形：没有 ConfigVersion、没有段、有 # 注释。
    #[test]
    fn reads_the_old_line_format() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "InstanceType=OneSix\n\
            MaxMemAlloc=8192\n\
            MinMemAlloc=8192\n\
            JvmArgs=-XX:+UseG1GC -XX:MaxGCPauseMillis=200\n\
            OverrideCommands=true\n\
            OverrideConsole=false\n\
            OverrideJavaArgs=false\n\
            OverrideJavaLocation=false\n\
            OverrideMemory=true\n\
            OverrideWindow=false\n\
            PermGen=128\n\
            PostExitCommand=\n\
            # 整行注释\n\
            PreLaunchCommand=$INST_DIR\\\\src\\\\prelaunch.bat -r Odin\n\
            WrapperCommand=\n\
            iconKey=default\n\
            name=Odin \\#2 # 行尾注释\n\
            notes=第一行\\n\\t缩进 C:\\\\temp\n";
        let dir = make_instance(temp.path(), "Odin", cfg, &vanilla_pack("1.12.2"));

        let instance = read_instance(Some(ForeignLauncher::MultiMc), &dir).unwrap();
        assert_eq!(instance.name, "Odin #2");
        assert_eq!(instance.minecraft, "1.12.2");
        assert_eq!(instance.loader, None);
        assert_eq!(
            instance.settings,
            ForeignLaunchSettings {
                max_memory_mb: Some(8192),
                // OverrideJavaArgs 关着：JvmArgs 里的旧值不迁移。
                jvm_args: None,
                description: Some("第一行\n\t缩进 C:\\temp".to_owned()),
                ignored: vec![
                    ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly),
                    ignored("PreLaunchCommand", IgnoredReason::EnterManually),
                ],
                ..Default::default()
            }
        );
    }

    #[test]
    fn old_format_unquotes_values_with_separators() {
        let values = parse_cfg(
            "JvmArgs=\"-Dlist=a,b\"\n\
             notes=\"plain\"\n\
             JavaPath = C:/jdk/bin/javaw.exe \r\n",
        );
        assert_eq!(values["JvmArgs"], "-Dlist=a,b");
        assert_eq!(values["notes"], "\"plain\"");
        assert_eq!(values["JavaPath"], "C:/jdk/bin/javaw.exe");
    }

    #[test]
    fn closed_override_gates_migrate_nothing_but_notes() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "[General]\n\
            ConfigVersion=1.2\n\
            OverrideMemory=false\n\
            MaxMemAlloc=4096\n\
            MinMemAlloc=1024\n\
            OverrideJavaLocation=false\n\
            JavaPath=C:/jdk/bin/javaw.exe\n\
            OverrideJavaArgs=false\n\
            JvmArgs=-Xss4M\n\
            OverrideWindow=false\n\
            LaunchMaximized=true\n\
            MinecraftWinWidth=1920\n\
            MinecraftWinHeight=1080\n\
            OverrideCommands=false\n\
            PreLaunchCommand=echo hi\n\
            OverrideEnv=false\n\
            Env={\"A\":\"1\"}\n\
            notes=只有介绍\n";
        let dir = make_instance(temp.path(), "gated", cfg, &fabric_pack());
        let settings = read_instance(None, &dir).unwrap().settings;
        assert_eq!(
            settings,
            ForeignLaunchSettings {
                description: Some("只有介绍".to_owned()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn open_override_gates_migrate_their_settings() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "[General]\n\
            ConfigVersion=1.2\n\
            OverrideJavaArgs=true\n\
            JvmArgs=\"-Xss4M \\\"-Dname=a b\\\"\"\n\
            OverrideWindow=true\n\
            LaunchMaximized=true\n\
            MinecraftWinWidth=1600\n\
            MinecraftWinHeight=900\n\
            OverrideCommands=true\n\
            PreLaunchCommand=\n\
            WrapperCommand=prime-run\n\
            PostExitCommand=echo bye\n\
            OverrideEnv=true\n\
            Env={\\\"A\\\":\\\"1\\\"}\n";
        let dir = make_instance(temp.path(), "open", cfg, &fabric_pack());
        let settings = read_instance(None, &dir).unwrap().settings;
        assert_eq!(
            settings,
            ForeignLaunchSettings {
                jvm_args: Some("-Xss4M \"-Dname=a b\"".to_owned()),
                resolution: Some((1600, 900)),
                ignored: vec![
                    ignored("LaunchMaximized", IgnoredReason::MaximizedWindow),
                    ignored("WrapperCommand", IgnoredReason::NoCounterpart),
                    ignored("PostExitCommand", IgnoredReason::EnterManually),
                    ignored("Env", IgnoredReason::EnterManually),
                ],
                ..Default::default()
            }
        );
    }

    #[test]
    fn legacy_key_aliases_are_read_when_the_main_names_are_missing() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "OverrideMemory=true\n\
            MaxMemoryAlloc=3000\n\
            MinMemoryAlloc=512\n\
            OverrideWindow=true\n\
            MCWindowMaximize=true\n\
            MCWindowWidth=854\n\
            MCWindowHeight=480\n\
            OverrideLaunchCmd=true\n\
            PreLaunchCommand=run.bat\n";
        let dir = make_instance(temp.path(), "aliases", cfg, &fabric_pack());
        let settings = read_instance(None, &dir).unwrap().settings;
        assert_eq!(
            settings,
            ForeignLaunchSettings {
                max_memory_mb: Some(3000),
                resolution: Some((854, 480)),
                ignored: vec![
                    ignored("MinMemoryAlloc", IgnoredReason::MaxMemoryOnly),
                    ignored("MCWindowMaximize", IgnoredReason::MaximizedWindow),
                    ignored("PreLaunchCommand", IgnoredReason::EnterManually),
                ],
                ..Default::default()
            }
        );
    }

    #[test]
    fn invalid_values_only_drop_their_own_setting() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "[General]\n\
            ConfigVersion=1.2\n\
            OverrideMemory=yes\n\
            MaxMemAlloc=4096\n\
            OverrideWindow=true\n\
            MinecraftWinWidth=wide\n\
            MinecraftWinHeight=900\n\
            OverrideJavaArgs=TRUE\n\
            JvmArgs=-Xss4M\n";
        let dir = make_instance(temp.path(), "invalid", cfg, &fabric_pack());
        let settings = read_instance(None, &dir).unwrap().settings;
        assert_eq!(
            settings,
            ForeignLaunchSettings {
                jvm_args: Some("-Xss4M".to_owned()),
                ignored: vec![
                    ignored("OverrideMemory", IgnoredReason::InvalidValue),
                    ignored("MinecraftWinWidth", IgnoredReason::InvalidValue),
                ],
                ..Default::default()
            }
        );
    }

    #[test]
    fn automatic_java_wins_over_the_java_path() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = "[General]\n\
            ConfigVersion=1.2\n\
            OverrideJavaLocation=true\n\
            AutomaticJava=true\n\
            JavaPath=C:/jdk/bin/javaw.exe\n";
        let dir = make_instance(temp.path(), "auto", cfg, &fabric_pack());
        assert_eq!(read_instance(None, &dir).unwrap().settings.java, None);
    }

    #[test]
    fn relative_java_path_resolves_against_the_data_dir() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("PrismLauncher");
        write(&data, "prismlauncher.cfg", "[General]\nConfigVersion=1.2\n");
        let cfg = "[General]\n\
            ConfigVersion=1.2\n\
            OverrideJavaLocation=true\n\
            JavaPath=java/jdk-21/bin/javaw.exe\n";
        let dir = make_instance(&data.join("instances"), "rel", cfg, &fabric_pack());
        assert_eq!(
            read_instance(None, &dir).unwrap().settings.java,
            Some(data.join("java/jdk-21/bin/javaw.exe"))
        );

        // 实例不在数据目录下：认不出数据目录，原样保留，映射时按「不是绝对路径」不迁移。
        let elsewhere = make_instance(&temp.path().join("custom"), "rel", cfg, &fabric_pack());
        assert_eq!(
            read_instance(None, &elsewhere).unwrap().settings.java,
            Some(PathBuf::from("java/jdk-21/bin/javaw.exe"))
        );
    }

    fn pack_of(dir: &Path, components: serde_json::Value) -> Result<Pack> {
        write(dir, PACK_FILE, &pack(components));
        read_pack(dir)
    }

    #[test]
    fn loaders_map_to_their_kinds_without_minecraft_prefix() {
        let temp = tempfile::tempdir().unwrap();
        for (uid, version, kind, expected) in [
            (
                "net.minecraftforge",
                "47.2.0",
                PackLoaderKind::Forge,
                "47.2.0",
            ),
            (
                "net.minecraftforge",
                "1.20.1-47.2.0",
                PackLoaderKind::Forge,
                "47.2.0",
            ),
            (
                "net.neoforged",
                "47.1.106",
                PackLoaderKind::NeoForge,
                "47.1.106",
            ),
            (
                "org.quiltmc.quilt-loader",
                "0.26.0",
                PackLoaderKind::Quilt,
                "0.26.0",
            ),
        ] {
            let pack = pack_of(
                temp.path(),
                json!([
                    { "uid": "org.lwjgl3", "version": "3.3.1", "dependencyOnly": true },
                    { "uid": "net.minecraft", "version": "1.20.1" },
                    { "uid": "net.fabricmc.intermediary", "version": "1.20.1", "dependencyOnly": true },
                    { "uid": "org.quiltmc.hashed", "version": "1.20.1", "dependencyOnly": true },
                    { "uid": uid, "version": version }
                ]),
            )
            .unwrap();
            assert_eq!(pack.minecraft, "1.20.1");
            assert_eq!(
                pack.loader,
                Some(PackLoader {
                    kind,
                    version: expected.to_owned()
                }),
                "{uid} {version}"
            );
            assert!(pack.unsupported.is_empty(), "{:?}", pack.unsupported);
        }
    }

    #[test]
    fn vanilla_and_disabled_loaders() {
        let temp = tempfile::tempdir().unwrap();
        let pack = pack_of(
            temp.path(),
            json!([
                { "uid": "org.lwjgl", "version": "2.9.4", "dependencyOnly": true },
                { "uid": "net.minecraft", "version": "1.12.2" },
                { "uid": "net.minecraftforge", "version": "14.23.5.2860", "disabled": true }
            ]),
        )
        .unwrap();
        assert_eq!(pack.minecraft, "1.12.2");
        assert_eq!(pack.loader, None);
        assert!(pack.unsupported.is_empty());
    }

    #[test]
    fn versions_fall_back_to_the_cached_version() {
        let temp = tempfile::tempdir().unwrap();
        let pack = pack_of(
            temp.path(),
            json!([
                { "uid": "net.minecraft", "cachedVersion": "1.21.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": " ", "cachedVersion": "0.16.9" }
            ]),
        )
        .unwrap();
        assert_eq!(pack.minecraft, "1.21.1");
        assert_eq!(pack.loader, fabric("0.16.9"));
    }

    #[test]
    fn other_components_and_patches_are_listed_as_not_imported() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        write(dir, "patches/net.minecraft.json", "{}");
        write(dir, "patches/org.multimc.jarmod.1234.json", "{}");
        // 组件清单里没有的补丁启动器不用，不列出。
        write(dir, "patches/orphan.json", "{}");
        // 停用组件的补丁不列出。
        write(dir, "patches/com.mumfrey.liteloader.json", "{}");
        let pack = pack_of(
            dir,
            json!([
                { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "1.12.2" },
                { "cachedName": "OptiFine HD U G5", "uid": "org.multimc.jarmod.1234" },
                { "uid": "custom.agent", "version": "1" },
                { "cachedName": "LiteLoader", "uid": "com.mumfrey.liteloader", "version": "1.12.2", "disabled": true },
                { "cachedName": "  ", "uid": "blank.name" }
            ]),
        )
        .unwrap();
        assert_eq!(
            pack.unsupported
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec![
                "Minecraft 的自定义修改".to_owned(),
                "OptiFine HD U G5".to_owned(),
                "custom.agent".to_owned(),
                "blank.name".to_owned(),
            ]
        );
    }

    #[test]
    fn two_loaders_are_unsupported() {
        let temp = tempfile::tempdir().unwrap();
        let err = pack_of(
            temp.path(),
            json!([
                { "uid": "net.minecraft", "version": "1.20.1" },
                { "cachedName": "Fabric Loader", "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" },
                { "cachedName": "Forge", "uid": "net.minecraftforge", "version": "47.2.0" }
            ]),
        )
        .err()
        .unwrap();
        assert!(
            matches!(&err, CoreError::ForeignInstanceUnsupported { dir, reason }
                if dir == temp.path() && reason.to_string() == "实例同时使用了多个加载器：Fabric Loader、Forge"),
            "{err:?}"
        );
    }

    /// 按各家实例模板的样子：Cleanroom 是对 Forge 组件的补丁，Legacy Fabric、Ornithe、Babric 把中间映射的补丁换成
    /// 自己的库（Ornithe 配 Quilt 时同样借 Fabric 的中间映射组件），2025 年 1 月以前的 Babric 模板另用独立的中间映射
    /// 组件。补丁只换了 Forge 自己的库时照常按 Forge 读，只列出自定义修改。
    #[test]
    fn loaders_borrowing_forge_or_fabric_components_are_unsupported() {
        let cases = [
            (
                json!([
                    { "cachedName": "LWJGL 3", "uid": "org.lwjgl3", "version": "3.3.1", "dependencyOnly": true },
                    { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "1.12.2" },
                    { "cachedName": "Cleanroom", "uid": "net.minecraftforge", "version": "0.2.4-alpha" }
                ]),
                "net.minecraftforge",
                json!({
                    "formatVersion": 1, "name": "Cleanroom", "uid": "net.minecraftforge", "version": "0.2.4-alpha",
                    "mainClass": "com.cleanroommc.bouncepad.Bouncepad",
                    "libraries": [
                        { "name": "org.ow2.asm:asm:9.6" },
                        { "name": "com.cleanroommc:cleanroom:0.2.4-alpha-universal", "MMC-hint": "local" }
                    ]
                }),
                "Cleanroom",
            ),
            (
                json!([
                    { "cachedName": "LWJGL 2", "uid": "org.lwjgl", "version": "2.9.4-nightly-20150209", "dependencyOnly": true },
                    { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "1.8.9" },
                    { "cachedName": "Intermediary Mappings", "uid": "net.fabricmc.intermediary", "version": "1.8.9", "dependencyOnly": true },
                    { "cachedName": "Fabric Loader", "uid": "net.fabricmc.fabric-loader", "version": "0.16.7" }
                ]),
                "net.fabricmc.intermediary",
                json!({
                    "formatVersion": 1, "name": "Intermediary Mappings", "uid": "net.fabricmc.intermediary", "version": "1.8.9",
                    "+libraries": [
                        { "name": "net.legacyfabric:intermediary:1.8.9", "url": "https://maven.legacyfabric.net/" }
                    ]
                }),
                "Legacy Fabric",
            ),
            (
                json!([
                    { "cachedName": "LWJGL 2", "uid": "org.lwjgl", "version": "2.9.4-nightly-20150209", "dependencyOnly": true },
                    { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "1.12.2" },
                    { "cachedName": "Intermediary Mappings", "uid": "net.fabricmc.intermediary", "version": "1.12.2", "dependencyOnly": true },
                    { "cachedName": "Quilt Loader", "uid": "org.quiltmc.quilt-loader", "version": "0.29.2" }
                ]),
                "net.fabricmc.intermediary",
                json!({
                    "formatVersion": 1, "name": "Intermediary Mappings", "uid": "net.fabricmc.intermediary", "version": "1.12.2",
                    "libraries": [
                        { "name": "net.ornithemc:calamus-intermediary-gen2:1.12.2", "url": "https://maven.ornithemc.net/releases" }
                    ]
                }),
                "Ornithe",
            ),
            (
                json!([
                    { "cachedName": "LWJGL 2", "uid": "org.lwjgl", "version": "2.9.4+legacyfabric.17", "dependencyOnly": true },
                    { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "b1.7.3" },
                    { "cachedName": "Babric", "uid": "babric", "cachedVersion": "b1.7.3" },
                    { "cachedName": "Intermediary Mappings", "uid": "net.fabricmc.intermediary", "version": "b1.7.3", "dependencyOnly": true },
                    { "cachedName": "Fabric Loader", "uid": "net.fabricmc.fabric-loader", "version": "0.19.5" }
                ]),
                "net.fabricmc.intermediary",
                json!({
                    "formatVersion": 1, "name": "Intermediary Mappings", "uid": "net.fabricmc.intermediary", "version": "b1.7.3",
                    "libraries": [
                        { "name": "babric:intermediary-upstream:b1.7.3", "url": "https://maven.glass-launcher.net/babric" }
                    ]
                }),
                "Babric",
            ),
            (
                json!([
                    { "cachedName": "LWJGL 2", "uid": "org.lwjgl", "version": "2.9.4-babric.1", "dependencyOnly": true },
                    { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "b1.7.3" },
                    { "cachedName": "Babric", "uid": "babric", "cachedVersion": "b1.7.3" },
                    { "cachedName": "Intermediary Mappings", "uid": "babric.intermediary", "version": "b1.7.3", "dependencyOnly": true },
                    { "cachedName": "Fabric Loader", "uid": "net.fabricmc.fabric-loader", "version": "0.15.6-babric.2" }
                ]),
                "babric.intermediary",
                json!({
                    "formatVersion": 1, "name": "Intermediary Mappings", "uid": "babric.intermediary", "version": "b1.7.3",
                    "libraries": [
                        { "name": "babric:intermediary:b1.7.3", "url": "https://maven.glass-launcher.net/babric" }
                    ]
                }),
                "Babric",
            ),
        ];
        for (components, uid, patch, loader) in cases {
            let temp = tempfile::tempdir().unwrap();
            write(
                temp.path(),
                &format!("patches/{uid}.json"),
                &patch.to_string(),
            );
            let err = pack_of(temp.path(), components).err().unwrap();
            assert!(
                matches!(&err, CoreError::ForeignInstanceUnsupported { dir, reason }
                    if dir == temp.path()
                        && *reason == ForeignUnsupportedReason::PrismLoader { name: loader.to_owned() }),
                "{err:?}"
            );
        }

        let temp = tempfile::tempdir().unwrap();
        write(
            temp.path(),
            "patches/net.minecraftforge.json",
            &json!({ "formatVersion": 1, "uid": "net.minecraftforge", "libraries": [{ "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }] })
                .to_string(),
        );
        let pack = pack_of(
            temp.path(),
            json!([
                { "uid": "net.minecraft", "version": "1.12.2" },
                { "cachedName": "Forge", "uid": "net.minecraftforge", "version": "14.23.5.2860" }
            ]),
        )
        .unwrap();
        assert_eq!(
            pack.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "14.23.5.2860".to_owned()
            })
        );
        assert_eq!(
            pack.unsupported,
            vec![UnsupportedComponent::Customized {
                name: "Forge".into()
            }]
        );
    }

    fn assert_invalid(err: CoreError, path: &Path, expected: &str) {
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { path: p, reason }
                if p == path && reason.to_string().contains(expected)),
            "{err:?}"
        );
    }

    #[test]
    fn malformed_packs_are_invalid() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(PACK_FILE);
        let minecraft = json!([{ "uid": "net.minecraft", "version": "1.20.1" }]);

        for format in [json!(2), json!("1"), json!(null)] {
            write(
                temp.path(),
                PACK_FILE,
                &serde_json::to_string(
                    &json!({ "components": minecraft, "formatVersion": format }),
                )
                .unwrap(),
            );
            assert_invalid(
                read_pack(temp.path()).err().unwrap(),
                &path,
                "只支持格式版本 1",
            );
        }
        write(
            temp.path(),
            PACK_FILE,
            &serde_json::to_string(&json!({ "components": minecraft })).unwrap(),
        );
        assert_invalid(
            read_pack(temp.path()).err().unwrap(),
            &path,
            "只支持格式版本 1",
        );

        let err = pack_of(
            temp.path(),
            json!([{ "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }]),
        )
        .err()
        .unwrap();
        assert_invalid(err, &path, "缺少 Minecraft 组件");

        let err = pack_of(temp.path(), json!([{ "uid": "net.minecraft" }]))
            .err()
            .unwrap();
        assert_invalid(err, &path, "缺少 net.minecraft 的版本号");

        let err = pack_of(temp.path(), json!([{ "version": "1.20.1" }]))
            .err()
            .unwrap();
        assert_invalid(err, &path, "的取值无效");

        write(temp.path(), PACK_FILE, "{ \"components\": [");
        assert_invalid(
            read_pack(temp.path()).err().unwrap(),
            &path,
            "JSON 格式无效（第 1 行第 17 列）",
        );
    }

    /// 读不懂时原因只给位置：类型不对的取值不能照抄进原因，它会显示在界面上、写进日志。
    #[test]
    fn malformed_packs_do_not_quote_values() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(PACK_FILE);
        let secret = "C:\\Users\\someone\\secret";

        let err = pack_of(
            temp.path(),
            json!([{ "uid": "net.minecraft", "version": "1.20.1", "disabled": secret }]),
        )
        .err()
        .unwrap();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { path: p, reason }
                if *p == path && reason.to_string().starts_with("第 ")
                    && reason.to_string().ends_with("的取值无效")
                    && !reason.to_string().contains("secret")),
            "{err:?}"
        );

        write(
            temp.path(),
            PACK_FILE,
            &serde_json::to_string(&json!(secret)).unwrap(),
        );
        let err = read_pack(temp.path()).err().unwrap();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { reason, .. }
                if reason.to_string().ends_with("的取值无效")
                    && !reason.to_string().contains("secret")),
            "{err:?}"
        );
    }

    /// 版本号会拼进 `versions/<版本号>` 与安装器地址：带分隔符或为 `..` 的读不出，去掉 MC 前缀后再查加载器版本。
    #[test]
    fn versions_that_are_not_a_single_path_segment_are_invalid() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(PACK_FILE);

        for minecraft in ["..", "1.20.1/../..", "1.20.1\\x", "C:"] {
            let err = pack_of(
                temp.path(),
                json!([{ "uid": "net.minecraft", "version": minecraft }]),
            )
            .err()
            .unwrap();
            assert_invalid(
                err,
                &path,
                &format!("net.minecraft 的版本号「{minecraft}」无效"),
            );
        }

        for (forge, stripped) in [("1.20.1-..", ".."), ("47.2.0/../x", "47.2.0/../x")] {
            let err = pack_of(
                temp.path(),
                json!([
                    { "uid": "net.minecraft", "version": "1.20.1" },
                    { "uid": "net.minecraftforge", "version": forge }
                ]),
            )
            .err()
            .unwrap();
            assert_invalid(
                err,
                &path,
                &format!("net.minecraftforge 的版本号「{stripped}」无效"),
            );
        }
    }

    #[test]
    fn missing_pack_file_is_an_io_error_with_its_path() {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), INSTANCE_CFG, "InstanceType=OneSix\n");
        let err = read_instance(None, temp.path()).unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, source })
                if *path == temp.path().join(PACK_FILE)
                    && source.kind() == std::io::ErrorKind::NotFound),
            "{err:?}"
        );
    }

    #[test]
    fn only_one_six_instances_are_supported() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = make_instance(
            temp.path(),
            "legacy",
            "InstanceType=Legacy\n",
            &vanilla_pack("1.5.2"),
        );
        assert!(matches!(
            read_instance(None, &legacy).unwrap_err(),
            CoreError::ForeignInstanceUnsupported { dir, reason }
                if dir == legacy && reason == ForeignUnsupportedReason::InstanceType
        ));

        // 有的旧版本没写实例类型，启动器同样按 OneSix 读。
        let untyped = make_instance(temp.path(), "untyped", "name=x\n", &vanilla_pack("1.20.1"));
        assert_eq!(read_instance(None, &untyped).unwrap().minecraft, "1.20.1");
    }

    #[test]
    fn name_falls_back_to_the_folder_name() {
        let temp = tempfile::tempdir().unwrap();
        for cfg in ["InstanceType=OneSix\n", "name=  \n"] {
            let dir = make_instance(temp.path(), "文件夹名", cfg, &fabric_pack());
            assert_eq!(read_instance(None, &dir).unwrap().name, "文件夹名");
        }
    }

    #[test]
    fn game_folder_follows_the_launcher_rule() {
        let temp = tempfile::tempdir().unwrap();
        let only_dot = make_instance(temp.path(), "dot", "", &fabric_pack());
        fs::create_dir(only_dot.join(".minecraft")).unwrap();
        assert_eq!(
            read_instance(None, &only_dot).unwrap().game_dir,
            only_dot.join(".minecraft")
        );

        let both = make_instance(temp.path(), "both", "", &fabric_pack());
        fs::create_dir(both.join(".minecraft")).unwrap();
        fs::create_dir(both.join("minecraft")).unwrap();
        assert_eq!(
            read_instance(None, &both).unwrap().game_dir,
            both.join("minecraft")
        );

        let never_launched = make_instance(temp.path(), "new", "", &fabric_pack());
        assert_eq!(
            read_instance(None, &never_launched).unwrap().game_dir,
            never_launched.join("minecraft")
        );
    }

    #[test]
    fn launcher_is_inferred_from_the_data_dir_two_levels_up() {
        let temp = tempfile::tempdir().unwrap();
        let multimc = temp.path().join("MultiMC");
        write(&multimc, MULTIMC_CFG, "InstanceDir=instances\n");
        let dir = make_instance(&multimc.join("instances"), "a", "", &fabric_pack());
        let launcher_of = |dir: &Path| match read_instance(None, dir).unwrap().source {
            ForeignInstanceRef::Folder { launcher, .. } => launcher,
            other => panic!("{other:?}"),
        };
        assert_eq!(launcher_of(&dir), ForeignLauncher::MultiMc);

        // 显式给出的以给出的为准。
        assert!(matches!(
            read_instance(Some(ForeignLauncher::Prism), &dir)
                .unwrap()
                .source,
            ForeignInstanceRef::Folder {
                launcher: ForeignLauncher::Prism,
                ..
            }
        ));

        let prism = temp.path().join("PrismLauncher");
        write(&prism, "prismlauncher.cfg", "");
        let dir = make_instance(&prism.join("instances"), "b", "", &fabric_pack());
        assert_eq!(launcher_of(&dir), ForeignLauncher::Prism);

        let loose = make_instance(&temp.path().join("loose"), "c", "", &fabric_pack());
        assert_eq!(launcher_of(&loose), ForeignLauncher::Prism);
    }

    fn names(source: &ForeignSource) -> Vec<&str> {
        source
            .instances
            .iter()
            .map(|instance| instance.name.as_str())
            .collect()
    }

    #[test]
    fn data_dir_scan_follows_a_relative_instance_dir() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("PrismLauncher");
        write(
            &data,
            "prismlauncher.cfg",
            "[General]\nConfigVersion=1.2\nInstanceDir=my instances\n",
        );
        make_instance(&data.join("my instances"), "b", "name=B\n", &fabric_pack());
        make_instance(&data.join("my instances"), "a", "name=A\n", &fabric_pack());
        // 默认位置的 instances 不看。
        make_instance(&data.join("instances"), "c", "name=C\n", &fabric_pack());
        // 没有 instance.cfg 的文件夹不是实例。
        fs::create_dir_all(data.join("my instances/.LAUNCHER_TEMP")).unwrap();
        write(&data.join("my instances"), "instgroups.json", "{}");
        // 读不出的实例单列原因。
        let broken = make_instance(
            &data.join("my instances"),
            "broken",
            "name=坏的\n",
            "not json",
        );

        let source = scan_root(ForeignLauncher::Prism, &data).unwrap();
        assert_eq!(source.launcher, ForeignLauncher::Prism);
        assert_eq!(source.root, data);
        assert_eq!(names(&source), ["A", "B"]);
        assert_eq!(source.broken.len(), 1);
        assert_eq!(source.broken[0].dir, broken);
        assert!(
            source.broken[0]
                .reason
                .to_string()
                .starts_with(&format!("无法解析 {}：", broken.join(PACK_FILE).display())),
            "{}",
            source.broken[0].reason
        );
    }

    #[test]
    fn data_dir_scan_follows_an_absolute_instance_dir_and_defaults_to_instances() {
        let temp = tempfile::tempdir().unwrap();
        let elsewhere = temp.path().join("D drive").join("Instances");
        make_instance(&elsewhere, "far", "name=Far\n", &fabric_pack());
        let data = temp.path().join("MultiMC");
        write(
            &data,
            MULTIMC_CFG,
            &format!(
                "InstanceDir={}\n",
                elsewhere.display().to_string().replace('\\', "\\\\")
            ),
        );
        let source = scan_root(ForeignLauncher::MultiMc, &data).unwrap();
        assert_eq!(names(&source), ["Far"]);
        assert!(matches!(
            &source.instances[0].source,
            ForeignInstanceRef::Folder {
                launcher: ForeignLauncher::MultiMc,
                ..
            }
        ));

        let plain = temp.path().join("PolyMC");
        write(&plain, "polymc.cfg", "[General]\nConfigVersion=1.2\n");
        make_instance(&plain.join("instances"), "x", "name=X\n", &fabric_pack());
        assert_eq!(
            names(&scan_root(ForeignLauncher::Prism, &plain).unwrap()),
            ["X"]
        );
    }

    #[test]
    fn instances_folder_can_be_scanned_directly() {
        let temp = tempfile::tempdir().unwrap();
        make_instance(temp.path(), "one", "name=One\n", &fabric_pack());
        let source = scan_root(ForeignLauncher::Prism, temp.path()).unwrap();
        assert_eq!(names(&source), ["One"]);
        assert!(source.broken.is_empty());
    }

    #[test]
    fn missing_instance_dir_fails_the_whole_source() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("PrismLauncher");
        write(&data, "prismlauncher.cfg", "[General]\nConfigVersion=1.2\n");
        let err = scan_root(ForeignLauncher::Prism, &data).unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. })
                if *path == data.join(DEFAULT_INSTANCE_DIR)),
            "{err:?}"
        );
    }

    #[test]
    fn default_roots_keep_only_folders_with_a_launcher_cfg() {
        let temp = tempfile::tempdir().unwrap();
        let prism = temp.path().join("PrismLauncher");
        write(&prism, "prismlauncher.cfg", "");
        let multimc = temp.path().join("MultiMC");
        write(&multimc, MULTIMC_CFG, "");
        let empty = temp.path().join("Desktop").join("MultiMC");
        fs::create_dir_all(&empty).unwrap();
        let missing = temp.path().join("Downloads").join("MultiMC");
        let upper = PathBuf::from(multimc.to_string_lossy().to_uppercase());

        assert_eq!(
            existing_roots(vec![prism.clone(), multimc.clone(), empty, missing, upper]),
            vec![
                (ForeignLauncher::Prism, prism),
                (ForeignLauncher::MultiMc, multimc),
            ]
        );
    }

    #[test]
    fn picked_data_folder_is_scanned_through_the_dispatcher() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("PrismLauncher");
        write(&data, "prismlauncher.cfg", "[General]\nConfigVersion=1.2\n");
        let dir = make_instance(&data.join("instances"), "a", "name=A\n", &fabric_pack());

        let source = super::super::scan_folder(&data, ForeignUnsupportedReason::GameDirectory)
            .unwrap()
            .done();
        assert_eq!(source.launcher, ForeignLauncher::Prism);
        assert_eq!(names(&source), ["A"]);

        // 直接选实例文件夹：按上两级的 cfg 认出启动器。
        let single = super::super::scan_folder(&dir, ForeignUnsupportedReason::GameDirectory)
            .unwrap()
            .done();
        assert_eq!(single.root, dir);
        assert_eq!(names(&single), ["A"]);
    }
}
