//! 官方启动器（Minecraft Launcher）的安装配置：`.minecraft` 下的 `launcher_profiles.json`（微软商店版写的是同一处的
//! `launcher_profiles_microsoft_store.json`）列着各个配置，每个配置指定版本、可选的游戏文件夹、Java、JVM 参数与窗口
//! 大小。版本 JSON 在 `.minecraft/versions/<id>/<id>.json`，游戏版本与加载器从它认。选「最新版本」「最新快照」的配置
//! 没有固定的版本，读完由异步一侧按版本清单定下（[`Profile::pin`]）。只读。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use petalfall_instance::{VERSIONS_DIR, official_minecraft_dir};
use petalfall_modpack::{PackLoader, PackLoaderKind};
use petalfall_version::{
    LatestVersions, LoaderInfo, LoaderKind, VersionJson, check_path_segment, detect_loaders,
    identify_mc_version,
};
use serde::Deserialize;

use crate::error::{CoreError, Result};
use crate::failure::FailureReason;
use crate::pack_landing::fold_case;

use super::{
    ForeignBroken, ForeignInstance, ForeignInstanceRef, ForeignInvalidReason,
    ForeignLaunchSettings, ForeignUnsupportedReason, IgnoredReason, IgnoredSetting,
    LauncherProfile, ProfileKind, ProfileLabel, ProfilesFile, UnsupportedComponent,
    java_executable, json_problem,
};

/// `type` 与 `lastVersionId` 里表示「最新」的两个取值。
const LATEST_RELEASE: &str = "latest-release";
const LATEST_SNAPSHOT: &str = "latest-snapshot";

/// 官方启动器自己的目录：版本、库文件、资源文件、Java 运行时、原生库（新版启动器解在 `bin` 下）与内嵌网页的缓存。
/// 落樱自己下载这些或用不到，不是游戏数据，不复制；配置共用 `.minecraft` 时，游戏文件夹就是它们所在的地方。
const LAUNCHER_DIRS: [&str; 7] = [
    VERSIONS_DIR,
    "libraries",
    "assets",
    "runtime",
    "bin",
    "webcache",
    "webcache2",
];

/// 继承链最多追几层。加载器叠在加载器上（OptiFine 装在 Forge 上）也只有两三层，追不完就是成了环。
const MAX_INHERIT_DEPTH: usize = 8;

/// 文件里用到的键。根上另有 `settings`、`version`，旧版还有账户信息，一概不读。
#[derive(Debug, Deserialize)]
struct ProfilesJson {
    profiles: Option<BTreeMap<String, ProfileJson>>,
}

/// 一个安装配置里用到的键。另有 `created`、`icon`、`logConfig` 等，不读。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileJson {
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    last_version_id: Option<String>,
    game_dir: Option<String>,
    /// 启动器界面上叫「Java 可执行文件」，存的多是 `javaw.exe` 的完整路径。
    java_dir: Option<String>,
    java_args: Option<String>,
    resolution: Option<ResolutionJson>,
    last_used: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResolutionJson {
    width: Option<u32>,
    height: Option<u32>,
}

/// `dir` 下有没有官方启动器列安装配置的文件（任一种）。阻塞。
pub(super) fn holds_profiles(dir: &Path) -> bool {
    [ProfilesFile::Standard, ProfilesFile::MicrosoftStore]
        .iter()
        .any(|file| dir.join(file.file_name()).is_file())
}

/// `dir` 下的 `launcher_profiles.json` 是不是别的启动器为 Forge 安装器放的：一个配置也没有，或带着 PCL、HMCL 写的
/// 占位配置（[`is_placeholder`]），此外只有在这样的文件夹里跑过的 Forge、NeoForge 安装器加的配置
/// （[`is_installer_profile`]）。还有别的配置时是装过官方启动器、与那个启动器共用了 `.minecraft`，按官方启动器读。
/// 微软商店版的文件只有官方启动器写，有它就不算；文件读不出、读不懂时也不算，留给读配置的一步报错。阻塞。
pub(super) fn holds_placeholder_profiles(dir: &Path) -> bool {
    if dir.join(ProfilesFile::MicrosoftStore.file_name()).is_file() {
        return false;
    }
    let Ok(profiles) = read_profiles(dir, ProfilesFile::Standard) else {
        return false;
    };
    profiles.is_empty()
        || (profiles
            .iter()
            .any(|(id, profile)| is_placeholder(id, profile))
            && profiles.iter().all(|(id, profile)| {
                is_placeholder(id, profile) || is_installer_profile(id, profile)
            }))
}

/// PCL 的占位配置键与名字都是「PCL」，选最新正式版；HMCL 的键与名字都是「(Default)」，只有名字。
fn is_placeholder(id: &str, profile: &ProfileJson) -> bool {
    let named =
        |placeholder: &str| id == placeholder && profile.name.as_deref() == Some(placeholder);
    (named("PCL") && profile.kind.as_deref() == Some(LATEST_RELEASE))
        || (named("(Default)") && profile.kind.is_none() && profile.last_version_id.is_none())
}

/// Forge 安装器加的配置：键与名字都取安装器里写的配置名，Forge 是「forge」，NeoForge（沿用 Forge 安装器）是
/// 「NeoForge」。
fn is_installer_profile(id: &str, profile: &ProfileJson) -> bool {
    ["forge", "NeoForge"]
        .iter()
        .any(|name| id == *name && profile.name.as_deref() == Some(*name))
}

/// 默认位置：`%APPDATA%\.minecraft`，有配置文件、且不是别的启动器放的占位文件才算。阻塞。
pub(super) fn default_roots() -> Vec<PathBuf> {
    default_roots_in(official_minecraft_dir())
}

/// 环境变量为空串时拼出来的是相对路径，会按落樱自己的工作目录去找，所以只认绝对路径。
fn default_roots_in(dir: Option<PathBuf>) -> Vec<PathBuf> {
    dir.filter(|dir| dir.is_absolute() && holds_profiles(dir) && !holds_placeholder_profiles(dir))
        .into_iter()
        .collect()
}

/// 读哪一份配置文件。两份都在时读修改时间较新的一份：装过一种启动器又换了另一种时，旧的那份不再更新；一样新时读
/// 普通版的。都不在时报普通版那份读不到。阻塞。
fn pick_file(data_dir: &Path) -> Result<ProfilesFile> {
    let modified = |file: ProfilesFile| -> Result<Option<SystemTime>> {
        let path = data_dir.join(file.file_name());
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta
                .modified()
                .map(Some)
                .map_err(|source| io_error(&path, source)),
            Ok(_) => Ok(None),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(io_error(&path, source)),
        }
    };
    match (
        modified(ProfilesFile::Standard)?,
        modified(ProfilesFile::MicrosoftStore)?,
    ) {
        (Some(standard), Some(store)) if store > standard => Ok(ProfilesFile::MicrosoftStore),
        (Some(_), _) => Ok(ProfilesFile::Standard),
        (None, Some(_)) => Ok(ProfilesFile::MicrosoftStore),
        (None, None) => {
            let path = data_dir.join(ProfilesFile::Standard.file_name());
            Err(io_error(&path, io::ErrorKind::NotFound.into()))
        }
    }
}

/// 读配置文件里的全部配置，按键排序。没有 `profiles` 的文件（别的启动器为 Forge 安装器放的空壳）就是一个配置也没有。
fn read_profiles(data_dir: &Path, file: ProfilesFile) -> Result<BTreeMap<String, ProfileJson>> {
    let path = data_dir.join(file.file_name());
    let bytes = fs::read(&path).map_err(|source| io_error(&path, source))?;
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let parsed: ProfilesJson = serde_json::from_slice(text)
        .map_err(|err| invalid(&path, ForeignInvalidReason::Json(json_problem(&err))))?;
    Ok(parsed.profiles.unwrap_or_default())
}

/// 一个来源读完的样子：读得出的配置（选「最新」的还没定版本）与读不出的配置。
#[derive(Debug)]
pub(super) struct Scan {
    pub(super) root: PathBuf,
    pub(super) profiles: Vec<Profile>,
    pub(super) broken: Vec<ForeignBroken>,
}

/// 读 `.minecraft` 里的全部配置。配置文件本身读不出时报错，单个配置读不出时列进 `broken`。阻塞。
pub(super) fn scan_root(data_dir: &Path) -> Result<Scan> {
    let file = pick_file(data_dir)?;
    let mut profiles = Vec::new();
    let mut broken = Vec::new();
    let all = read_profiles(data_dir, file)?;
    let folders = game_dirs(data_dir, &all);
    for (id, json) in all {
        let parsed = parse_profile(data_dir, file, &folders, id, json);
        match parsed.profile {
            Ok(profile) => profiles.push(profile),
            Err(err) => {
                let reason = FailureReason::from(&err);
                tracing::warn!(
                    profile = %parsed.label.id,
                    error = %reason,
                    "无法读取官方启动器的安装配置"
                );
                broken.push(ForeignBroken {
                    dir: parsed.game_dir,
                    reason,
                    profile: Some(parsed.label),
                });
            }
        }
    }
    Ok(Scan {
        root: data_dir.to_owned(),
        profiles,
        broken,
    })
}

/// 按键读一个配置。配置文件里已没有它时报不支持。阻塞。
pub(super) fn read_profile(data_dir: &Path, file: ProfilesFile, id: &str) -> Result<Profile> {
    let mut profiles = read_profiles(data_dir, file)?;
    let folders = game_dirs(data_dir, &profiles);
    let json = profiles
        .remove(id)
        .ok_or_else(|| CoreError::ForeignInstanceUnsupported {
            dir: data_dir.to_owned(),
            reason: ForeignUnsupportedReason::ProfileNotFound,
        })?;
    parse_profile(data_dir, file, &folders, id.to_owned(), json).profile
}

/// 读不出的配置记进 `broken` 的那一条。
pub(super) fn broken(dir: PathBuf, label: ProfileLabel, err: &CoreError) -> ForeignBroken {
    ForeignBroken {
        dir,
        reason: FailureReason::from(err),
        profile: Some(label),
    }
}

/// 读出来的一个配置。选「最新」的还没有具体版本，交出去之前要按版本清单定下。
#[derive(Debug)]
pub(super) struct Profile {
    meta: Meta,
    version: Version,
}

/// 配置里与版本无关的部分。
#[derive(Debug)]
struct Meta {
    data_dir: PathBuf,
    file: ProfilesFile,
    /// 配置在文件里的键。
    id: String,
    name: String,
    last_used: Option<String>,
    game_dir: PathBuf,
    skip_top_level: Vec<String>,
    settings: ForeignLaunchSettings,
}

#[derive(Debug)]
enum Version {
    /// 「最新版本」或「最新快照」。
    Latest { snapshot: bool },
    /// 指定的版本已认出游戏版本与加载器。
    Pinned(Pinned),
}

#[derive(Debug)]
struct Pinned {
    minecraft: String,
    loader: Option<PackLoader>,
    unsupported: Vec<UnsupportedComponent>,
}

impl Profile {
    pub(super) fn label(&self) -> ProfileLabel {
        ProfileLabel {
            id: self.meta.id.clone(),
            name: self.meta.name.clone(),
            kind: self.version.kind(),
        }
    }

    pub(super) fn game_dir(&self) -> &Path {
        &self.meta.game_dir
    }

    /// 指定了版本的直接交出；选「最新」的原样交回，等版本清单。
    pub(super) fn into_pinned(self) -> std::result::Result<ForeignInstance, Box<Profile>> {
        let Profile { meta, version } = self;
        match version {
            Version::Pinned(pinned) => Ok(meta.into_instance(ProfileKind::Custom, pinned)),
            latest @ Version::Latest { .. } => Err(Box::new(Profile {
                meta,
                version: latest,
            })),
        }
    }

    /// 按版本清单此刻的最新正式版或最新快照定下版本（原版，没有加载器）。清单可能来自镜像，版本号要拼进路径，不是
    /// 单个安全路径段的报无效。
    pub(super) fn pin(self, latest: &LatestVersions) -> Result<ForeignInstance> {
        let kind = self.version.kind();
        let Profile { meta, version } = self;
        let snapshot = match version {
            Version::Pinned(pinned) => return Ok(meta.into_instance(kind, pinned)),
            Version::Latest { snapshot } => snapshot,
        };
        let minecraft = if snapshot {
            &latest.snapshot
        } else {
            &latest.release
        };
        check_segment(minecraft, &meta.data_dir.join(meta.file.file_name()))?;
        let pinned = Pinned {
            minecraft: minecraft.clone(),
            loader: None,
            unsupported: Vec::new(),
        };
        Ok(meta.into_instance(kind, pinned))
    }
}

impl Meta {
    fn into_instance(self, kind: ProfileKind, pinned: Pinned) -> ForeignInstance {
        ForeignInstance {
            source: ForeignInstanceRef::Official {
                data_dir: self.data_dir,
                file: self.file,
                profile: self.id,
            },
            name: self.name,
            game_dir: self.game_dir,
            skip_top_level: self.skip_top_level,
            minecraft: pinned.minecraft,
            loader: pinned.loader,
            settings: self.settings,
            unsupported: pinned.unsupported,
            profile: Some(LauncherProfile {
                kind,
                last_used: self.last_used,
            }),
        }
    }
}

impl Version {
    fn kind(&self) -> ProfileKind {
        match self {
            Self::Latest { snapshot: false } => ProfileKind::LatestRelease,
            Self::Latest { snapshot: true } => ProfileKind::LatestSnapshot,
            Self::Pinned(_) => ProfileKind::Custom,
        }
    }
}

/// 解析一个配置的结果。名字、类型与游戏文件夹在读版本 JSON 之前就定了，读不出时用它们指认这个配置。
struct Parsed {
    label: ProfileLabel,
    game_dir: PathBuf,
    profile: Result<Profile>,
}

/// `folders` 是文件里全部配置的游戏文件夹（[`game_dirs`]）。
fn parse_profile(
    data_dir: &Path,
    file: ProfilesFile,
    folders: &[PathBuf],
    id: String,
    json: ProfileJson,
) -> Parsed {
    let ProfileJson {
        name,
        kind,
        last_version_id,
        game_dir,
        java_dir,
        java_args,
        resolution,
        last_used,
    } = json;
    // 没写名字与名字为空是一回事：官方启动器默认的两个配置名字为空，界面上按类型称呼。
    let name = name.as_deref().map_or("", str::trim).to_owned();
    let version_id = last_version_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    // 类型为「最新」的配置不看 lastVersionId；自定义的配置也可以在版本下拉框里选「最新」，存在 lastVersionId 里。
    let latest = match (kind.as_deref(), version_id) {
        (Some(LATEST_RELEASE), _) => Some(false),
        (Some(LATEST_SNAPSHOT), _) => Some(true),
        (_, Some(LATEST_RELEASE)) => Some(false),
        (_, Some(LATEST_SNAPSHOT)) => Some(true),
        _ => None,
    };
    let game_dir = game_dir_of(data_dir, game_dir.as_deref());
    let label = ProfileLabel {
        id: id.clone(),
        name: name.clone(),
        kind: match latest {
            Some(false) => ProfileKind::LatestRelease,
            Some(true) => ProfileKind::LatestSnapshot,
            None => ProfileKind::Custom,
        },
    };
    let version = match latest {
        Some(snapshot) => Ok(Version::Latest { snapshot }),
        None => pinned_version(data_dir, file, version_id).map(Version::Pinned),
    };
    let profile = version.and_then(|version| {
        let meta = Meta {
            data_dir: data_dir.to_owned(),
            file,
            id,
            name,
            last_used,
            skip_top_level: launcher_items(&game_dir, folders)?,
            game_dir: game_dir.clone(),
            settings: launch_settings(java_dir, java_args, resolution),
        };
        Ok(Profile { meta, version })
    });
    Parsed {
        label,
        game_dir,
        profile,
    }
}

/// 认出指定版本的游戏版本与加载器：顺着 `inheritsFrom` 往上读版本 JSON，各层探测到的加载器合起来；到了没有父版本
/// 的一层，没有加载器的就是原版，版本号即目录名，有加载器的（旧版 Forge 写出的完整 JSON）按内容认。还没下载的版本
/// （官方启动器启动时才下载）读不到 JSON，那一层的 id 就是原版版本号。
fn pinned_version(data_dir: &Path, file: ProfilesFile, version_id: Option<&str>) -> Result<Pinned> {
    let profiles_path = data_dir.join(file.file_name());
    let versions = data_dir.join(VERSIONS_DIR);
    let Some(id) = version_id else {
        return Err(CoreError::ForeignInstanceUnsupported {
            dir: data_dir.to_owned(),
            reason: ForeignUnsupportedReason::NoGameVersion,
        });
    };
    check_segment(id, &profiles_path)?;

    let mut loaders: Vec<LoaderInfo> = Vec::new();
    let mut current = id.to_owned();
    let minecraft = 'chain: {
        for _ in 0..MAX_INHERIT_DEPTH {
            let path = versions.join(&current).join(format!("{current}.json"));
            let Some(json) = read_version_json(&path)? else {
                break 'chain Some(current);
            };
            let found = detect_loaders(&json);
            let parent = json
                .inherits_from
                .as_deref()
                .map(str::trim)
                .filter(|parent| !parent.is_empty());
            match parent {
                Some(parent) => {
                    check_segment(parent, &path)?;
                    loaders.extend(found);
                    current = parent.to_owned();
                }
                None if found.is_empty() => break 'chain Some(current),
                None => {
                    loaders.extend(found);
                    let identified = identify_mc_version(&json).value;
                    if let Some(minecraft) = &identified {
                        check_segment(minecraft, &path)?;
                    }
                    break 'chain identified;
                }
            }
        }
        None
    };
    let minecraft = minecraft.ok_or_else(|| CoreError::ForeignInstanceUnsupported {
        dir: versions.join(id),
        reason: ForeignUnsupportedReason::NoGameVersion,
    })?;
    let json_path = versions.join(id).join(format!("{id}.json"));
    let (loader, unsupported) = pick_loader(&loaders, &versions.join(id), &json_path)?;
    Ok(Pinned {
        minecraft,
        loader,
        unsupported,
    })
}

/// 读一份版本 JSON；不存在为 None。读不懂报无效，只说行列。
fn read_version_json(path: &Path) -> Result<Option<VersionJson>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    serde_json::from_slice(text)
        .map(Some)
        .map_err(|err| invalid(path, ForeignInvalidReason::Json(json_problem(&err))))
}

/// 探测到的加载器换成要装的那一个。OptiFine、LiteLoader 装不了，列为不导入的组件；1.20.1 的 NeoForge 探测时也会
/// 命中 Forge，只算 NeoForge；剩下两种以上报不支持；读不出版本号的报无效。
fn pick_loader(
    loaders: &[LoaderInfo],
    version_dir: &Path,
    json_path: &Path,
) -> Result<(Option<PackLoader>, Vec<UnsupportedComponent>)> {
    let neoforge = loaders.iter().any(|l| l.kind == LoaderKind::NeoForge);
    let mut unsupported = Vec::new();
    let mut picked: Vec<(LoaderKind, PackLoaderKind, Option<String>)> = Vec::new();
    for found in loaders {
        let kind = match found.kind {
            LoaderKind::Fabric => PackLoaderKind::Fabric,
            LoaderKind::Quilt => PackLoaderKind::Quilt,
            LoaderKind::Forge if neoforge => continue,
            LoaderKind::Forge => PackLoaderKind::Forge,
            LoaderKind::NeoForge => PackLoaderKind::NeoForge,
            LoaderKind::OptiFine | LoaderKind::LiteLoader => {
                let component = UnsupportedComponent::Component {
                    name: found.kind.as_str().to_owned(),
                };
                if !unsupported.contains(&component) {
                    unsupported.push(component);
                }
                continue;
            }
        };
        // 子版本在前：同一种加载器在继承链上出现两次时取离配置最近的那一份。
        if !picked.iter().any(|(_, picked, _)| *picked == kind) {
            picked.push((found.kind, kind, found.version.clone()));
        }
    }
    let loader = match picked.as_slice() {
        [] => None,
        [(_, kind, Some(version))] => {
            check_path_segment(version).map_err(|problem| {
                invalid(
                    json_path,
                    ForeignInvalidReason::UnsafeInstanceLoaderVersion {
                        version: version.clone(),
                        problem,
                    },
                )
            })?;
            Some(PackLoader {
                kind: *kind,
                version: version.clone(),
            })
        }
        [(_, _, None)] => {
            return Err(invalid(
                json_path,
                ForeignInvalidReason::NoInstanceLoaderVersion,
            ));
        }
        several => {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: version_dir.to_owned(),
                reason: ForeignUnsupportedReason::SeveralLoaders {
                    names: several
                        .iter()
                        .map(|(kind, _, _)| kind.as_str().to_owned())
                        .collect(),
                },
            });
        }
    };
    Ok((loader, unsupported))
}

/// 配置的游戏文件夹：`gameDir` 去空白后为空或缺省时是 `.minecraft` 本身。界面上选文件夹写的是绝对路径；万一是相对
/// 路径，按 `.minecraft` 解析（绝对路径 join 后原样不变）。
fn game_dir_of(data_dir: &Path, game_dir: Option<&str>) -> PathBuf {
    match game_dir.map(str::trim).filter(|dir| !dir.is_empty()) {
        Some(dir) => data_dir.join(dir),
        None => data_dir.to_owned(),
    }
}

/// 文件里全部配置的游戏文件夹。
fn game_dirs(data_dir: &Path, profiles: &BTreeMap<String, ProfileJson>) -> Vec<PathBuf> {
    profiles
        .values()
        .map(|json| game_dir_of(data_dir, json.game_dir.as_deref()))
        .collect()
}

/// `inner` 在 `outer` 里面、又不是同一个文件夹时，它在 `outer` 下的第一级名字。路径按成分比，不分大小写。
fn nested_top(outer: &Path, inner: &Path) -> Option<String> {
    let mut rest = inner.components();
    for part in outer.components() {
        let next = rest.next()?;
        if fold_case(&part.as_os_str().to_string_lossy())
            != fold_case(&next.as_os_str().to_string_lossy())
        {
            return None;
        }
    }
    rest.next()
        .map(|top| top.as_os_str().to_string_lossy().into_owned())
}

/// 游戏文件夹里不归这个配置的顶层项：[`LAUNCHER_DIRS`] 一律算上；`folders`（全部配置的游戏文件夹）里有套在这个游戏
/// 文件夹里面的，它所在的那一项归那个配置，否则随共用 `.minecraft` 的配置复制时会把别的配置的存档与 Mod 一并带上；
/// 另加盘上以 `launcher_` 或 `launcher.` 开头、名为 `launcher` 的项（启动器的设置、日志、账户与凭据，旧版启动器本体）
/// 与 `treatment_tags.json`（启动器的试验开关）。游戏文件夹还不在时没有最后一部分。阻塞。
fn launcher_items(game_dir: &Path, folders: &[PathBuf]) -> Result<Vec<String>> {
    let mut items: Vec<String> = LAUNCHER_DIRS.iter().map(|dir| (*dir).to_owned()).collect();
    for folder in folders {
        if let Some(top) = nested_top(game_dir, folder)
            && !items.contains(&top)
        {
            items.push(top);
        }
    }
    let read = match fs::read_dir(game_dir) {
        Ok(read) => read,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(items),
        Err(source) => return Err(io_error(game_dir, source)),
    };
    for entry in read {
        let name = entry
            .map_err(|source| io_error(game_dir, source))?
            .file_name()
            .to_string_lossy()
            .into_owned();
        let lower = name.to_lowercase();
        if lower == "launcher"
            || lower.starts_with("launcher_")
            || lower.starts_with("launcher.")
            || lower == "treatment_tags.json"
        {
            items.push(name);
        }
    }
    Ok(items)
}

fn launch_settings(
    java_dir: Option<String>,
    java_args: Option<String>,
    resolution: Option<ResolutionJson>,
) -> ForeignLaunchSettings {
    let mut settings = ForeignLaunchSettings {
        // 原样迁移：里面的 -Xmx 照样生效（自定义参数排在落樱的内存参数之后），与在官方启动器里启动时一致。
        jvm_args: java_args.filter(|args| !args.trim().is_empty()),
        ..ForeignLaunchSettings::default()
    };
    if let Some(raw) = java_dir
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
    {
        match java_executable(Path::new(raw)) {
            Ok(java) => settings.java = Some(java),
            Err(reason) => settings.ignored.push(IgnoredSetting {
                key: "javaDir".to_owned(),
                reason,
            }),
        }
    }
    match resolution {
        Some(ResolutionJson {
            width: Some(width),
            height: Some(height),
        }) => settings.resolution = Some((width, height)),
        Some(_) => settings.ignored.push(IgnoredSetting {
            key: "resolution".to_owned(),
            reason: IgnoredReason::InvalidValue,
        }),
        None => {}
    }
    settings
}

/// 版本号会拼成 `versions/<版本号>` 去读盘、装原版，必须是单个安全的路径段。`path` 是写着它的那份文件。
fn check_segment(version: &str, path: &Path) -> Result<()> {
    check_path_segment(version).map_err(|problem| {
        invalid(
            path,
            ForeignInvalidReason::UnsafeGameVersion {
                version: version.to_owned(),
                problem,
            },
        )
    })
}

fn invalid(path: &Path, reason: ForeignInvalidReason) -> CoreError {
    CoreError::ForeignInstanceInvalid {
        path: path.to_owned(),
        reason,
    }
}

fn io_error(path: &Path, source: io::Error) -> CoreError {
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

    /// 按官方启动器与 Fabric、Forge 安装器写出的键形：默认的「最新版本」「最新快照」两个配置名字为空；安装器加的配置以
    /// 名字作键、图标是 data URL；手建的配置带游戏文件夹、Java、JVM 参数与窗口大小。根上的 `settings`、`version` 照抄。
    fn real_profiles(survival_dir: &Path, java: &Path) -> Value {
        json!({
            "profiles": {
                "2a5b3c8e9f0d4e6a8b1c2d3e4f5a6b7c": {
                    "created": "1970-01-02T00:00:00.000Z",
                    "icon": "Grass",
                    "lastUsed": "2026-12-10T12:00:00.000Z",
                    "lastVersionId": "latest-release",
                    "name": "",
                    "type": "latest-release"
                },
                "7f6e5d4c3b2a19087f6e5d4c3b2a1908": {
                    "created": "1970-01-02T00:00:00.002Z",
                    "icon": "Crafting_Table",
                    "lastUsed": "1970-01-02T00:00:00.002Z",
                    "lastVersionId": "latest-snapshot",
                    "name": "",
                    "type": "latest-snapshot"
                },
                "fabric-loader-1.20.1": {
                    "created": "2026-11-01T08:00:00.000Z",
                    "icon": "data:image/png;base64,iVBORw0KGgo=",
                    "lastUsed": "2026-11-20T08:00:00.000Z",
                    "lastVersionId": "fabric-loader-0.16.9-1.20.1",
                    "name": "fabric-loader-1.20.1",
                    "type": "custom"
                },
                "forge": {
                    "created": "2026-10-01T08:00:00.000Z",
                    "icon": "data:image/png;base64,iVBORw0KGgo=",
                    "lastUsed": "2026-10-02T08:00:00.000Z",
                    "lastVersionId": "1.20.1-forge-47.3.0",
                    "name": "forge",
                    "type": "custom"
                },
                "c0ffee00c0ffee00c0ffee00c0ffee00": {
                    "created": "2026-09-01T08:00:00.000Z",
                    "gameDir": survival_dir.to_str().unwrap(),
                    "icon": "Furnace",
                    "javaArgs": "-Xmx4G -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC",
                    "javaDir": java.to_str().unwrap(),
                    "lastUsed": "2026-12-01T08:00:00.000Z",
                    "lastVersionId": "1.21.4",
                    "name": " 生存 ",
                    "resolution": { "height": 480, "width": 854 },
                    "type": "custom"
                }
            },
            "settings": {
                "crashAssistance": true,
                "enableAdvanced": false,
                "enableAnalytics": true,
                "enableHistorical": false,
                "enableReleases": true,
                "enableSnapshots": true,
                "keepLauncherOpen": false,
                "profileSorting": "ByLastPlayed",
                "showGameLog": false,
                "showMenu": false,
                "soundOn": false
            },
            "version": 3
        })
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn write_version(data_dir: &Path, id: &str, json: Value) {
        write(
            &data_dir
                .join("versions")
                .join(id)
                .join(format!("{id}.json")),
            json.to_string().as_bytes(),
        );
    }

    /// Fabric 安装器写出的版本 JSON：继承原版，库里带加载器坐标。
    fn fabric_version(data_dir: &Path) {
        write_version(
            data_dir,
            "fabric-loader-0.16.9-1.20.1",
            json!({
                "id": "fabric-loader-0.16.9-1.20.1",
                "inheritsFrom": "1.20.1",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "type": "release",
                "libraries": [
                    { "name": "net.fabricmc:intermediary:1.20.1", "url": "https://maven.fabricmc.net/" },
                    { "name": "net.fabricmc:fabric-loader:0.16.9", "url": "https://maven.fabricmc.net/" }
                ]
            }),
        );
    }

    /// Forge 安装器写出的版本 JSON：继承原版，库里带 `net.minecraftforge:forge:<游戏版本>-<Forge 版本>`。
    fn forge_version(data_dir: &Path) {
        write_version(
            data_dir,
            "1.20.1-forge-47.3.0",
            json!({
                "id": "1.20.1-forge-47.3.0",
                "inheritsFrom": "1.20.1",
                "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
                "type": "release",
                "libraries": [
                    { "name": "net.minecraftforge:forge:1.20.1-47.3.0:universal" },
                    { "name": "net.minecraftforge:fmlloader:1.20.1-47.3.0" }
                ]
            }),
        );
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        data: PathBuf,
        survival: PathBuf,
        java: PathBuf,
    }

    /// 一个 `.minecraft`：配置文件、两个加载器版本（原版没下载过），根上有存档、启动器自己的文件与目录。
    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join(".minecraft");
        let survival = temp.path().join("生存");
        let java = temp.path().join("jdk-21").join("bin").join("javaw.exe");
        write(&java, b"");
        write(
            &data.join("launcher_profiles.json"),
            real_profiles(&survival, &java).to_string().as_bytes(),
        );
        fabric_version(&data);
        forge_version(&data);
        write(
            &data.join("saves").join("新世界").join("level.dat"),
            b"level",
        );
        write(&data.join("launcher_accounts.json"), b"{}");
        write(&data.join("launcher_msa_credentials.bin"), b"secret");
        write(&data.join("Launcher_Log.txt"), b"log");
        write(&data.join("treatment_tags.json"), b"[]");
        write(&data.join("libraries").join("a.jar"), b"jar");
        Fixture {
            _temp: temp,
            data,
            survival,
            java,
        }
    }

    fn by_id<'a>(scan: &'a Scan, id: &str) -> &'a Profile {
        scan.profiles
            .iter()
            .find(|profile| profile.meta.id == id)
            .unwrap_or_else(|| panic!("没有配置 {id}"))
    }

    fn latest() -> LatestVersions {
        LatestVersions {
            release: "1.21.4".to_owned(),
            snapshot: "24w45a".to_owned(),
        }
    }

    fn pinned(scan: Scan, id: &str) -> ForeignInstance {
        let profile = scan
            .profiles
            .into_iter()
            .find(|profile| profile.meta.id == id)
            .unwrap();
        profile.pin(&latest()).unwrap()
    }

    #[test]
    fn reads_every_profile_of_the_real_file_shape() {
        let fx = fixture();
        let scan = scan_root(&fx.data).unwrap();
        assert!(scan.broken.is_empty(), "{:?}", scan.broken);
        assert_eq!(scan.root, fx.data);
        assert_eq!(scan.profiles.len(), 5);

        let release = by_id(&scan, "2a5b3c8e9f0d4e6a8b1c2d3e4f5a6b7c");
        assert_eq!(release.label().name, "");
        assert_eq!(release.label().kind, ProfileKind::LatestRelease);
        assert_eq!(
            by_id(&scan, "7f6e5d4c3b2a19087f6e5d4c3b2a1908")
                .label()
                .kind,
            ProfileKind::LatestSnapshot
        );

        let instance = pinned(scan_root(&fx.data).unwrap(), "fabric-loader-1.20.1");
        assert_eq!(instance.name, "fabric-loader-1.20.1");
        assert_eq!(instance.minecraft, "1.20.1");
        assert_eq!(
            instance.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.16.9".to_owned(),
            })
        );
        // 没设游戏文件夹：用 `.minecraft` 本身，启动器自己的目录与文件都不复制。
        assert_eq!(instance.game_dir, fx.data);
        let mut skipped = instance.skip_top_level.clone();
        skipped.sort();
        assert_eq!(
            skipped,
            [
                "Launcher_Log.txt",
                "assets",
                "bin",
                "launcher_accounts.json",
                "launcher_msa_credentials.bin",
                "launcher_profiles.json",
                "libraries",
                "runtime",
                "treatment_tags.json",
                "versions",
                "webcache",
                "webcache2",
            ]
        );
        assert_eq!(
            instance.profile,
            Some(LauncherProfile {
                kind: ProfileKind::Custom,
                last_used: Some("2026-11-20T08:00:00.000Z".to_owned()),
            })
        );
        assert_eq!(
            instance.source,
            ForeignInstanceRef::Official {
                data_dir: fx.data.clone(),
                file: ProfilesFile::Standard,
                profile: "fabric-loader-1.20.1".to_owned(),
            }
        );

        let forge = pinned(scan_root(&fx.data).unwrap(), "forge");
        assert_eq!(forge.minecraft, "1.20.1");
        assert_eq!(
            forge.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.3.0".to_owned(),
            })
        );
    }

    #[test]
    fn custom_profile_carries_its_folder_and_launch_settings() {
        let fx = fixture();
        let instance = pinned(
            scan_root(&fx.data).unwrap(),
            "c0ffee00c0ffee00c0ffee00c0ffee00",
        );
        assert_eq!(instance.name, "生存");
        // 1.21.4 还没下载过：没有版本 JSON，按原版的这个版本号算。
        assert_eq!(instance.minecraft, "1.21.4");
        assert_eq!(instance.loader, None);
        assert_eq!(instance.game_dir, fx.survival);
        assert_eq!(
            instance.settings,
            ForeignLaunchSettings {
                java: Some(fx.java.clone()),
                jvm_args: Some("-Xmx4G -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC".to_owned()),
                resolution: Some((854, 480)),
                ..ForeignLaunchSettings::default()
            }
        );
    }

    #[test]
    fn latest_profiles_take_the_current_versions_from_the_manifest() {
        let fx = fixture();
        let release = pinned(
            scan_root(&fx.data).unwrap(),
            "2a5b3c8e9f0d4e6a8b1c2d3e4f5a6b7c",
        );
        assert_eq!(release.minecraft, "1.21.4");
        assert_eq!(release.loader, None);
        assert_eq!(release.game_dir, fx.data);
        assert_eq!(release.profile.unwrap().kind, ProfileKind::LatestRelease);
        let snapshot = pinned(
            scan_root(&fx.data).unwrap(),
            "7f6e5d4c3b2a19087f6e5d4c3b2a1908",
        );
        assert_eq!(snapshot.minecraft, "24w45a");

        // 指定了版本的不等清单，按「最新」选的要等。
        let scan = scan_root(&fx.data).unwrap();
        let (ready, waiting): (Vec<_>, Vec<_>) = scan
            .profiles
            .into_iter()
            .map(Profile::into_pinned)
            .partition(std::result::Result::is_ok);
        assert_eq!(ready.len(), 3);
        assert_eq!(waiting.len(), 2);

        // 自定义的配置在版本下拉框里选「最新快照」时，存在 lastVersionId 里。
        let unsafe_latest = LatestVersions {
            release: "..".to_owned(),
            snapshot: "24w45a".to_owned(),
        };
        let err = read_profile(
            &fx.data,
            ProfilesFile::Standard,
            "2a5b3c8e9f0d4e6a8b1c2d3e4f5a6b7c",
        )
        .unwrap()
        .pin(&unsafe_latest)
        .unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { path, reason: ForeignInvalidReason::UnsafeGameVersion { version, .. } }
                if *path == fx.data.join("launcher_profiles.json") && version == ".."),
            "{err:?}"
        );
    }

    #[test]
    fn custom_profile_set_to_latest_follows_the_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join(".minecraft");
        write(
            &data.join("launcher_profiles.json"),
            json!({ "profiles": { "a": { "name": "快照尝鲜", "type": "custom", "lastVersionId": "latest-snapshot" } } })
                .to_string()
                .as_bytes(),
        );
        let instance = read_profile(&data, ProfilesFile::Standard, "a")
            .unwrap()
            .pin(&latest())
            .unwrap();
        assert_eq!(instance.name, "快照尝鲜");
        assert_eq!(instance.minecraft, "24w45a");
        assert_eq!(instance.profile.unwrap().kind, ProfileKind::LatestSnapshot);
    }

    #[test]
    fn the_newer_of_the_two_files_is_read() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().to_owned();
        let one = |name: &str| json!({ "profiles": { name: { "name": name, "type": "custom", "lastVersionId": "1.20.1" } } });
        write(
            &data.join("launcher_profiles.json"),
            one("普通版").to_string().as_bytes(),
        );
        write(
            &data.join("launcher_profiles_microsoft_store.json"),
            one("商店版").to_string().as_bytes(),
        );
        let past = SystemTime::now() - std::time::Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(data.join("launcher_profiles.json"))
            .unwrap()
            .set_modified(past)
            .unwrap();
        let scan = scan_root(&data).unwrap();
        let instance = scan
            .profiles
            .into_iter()
            .next()
            .unwrap()
            .into_pinned()
            .unwrap();
        assert_eq!(instance.name, "商店版");
        assert!(matches!(
            instance.source,
            ForeignInstanceRef::Official {
                file: ProfilesFile::MicrosoftStore,
                ..
            }
        ));

        // 只有商店版的一份时读它；一份都没有时报普通版的那份读不到。
        fs::remove_file(data.join("launcher_profiles.json")).unwrap();
        assert_eq!(pick_file(&data).unwrap(), ProfilesFile::MicrosoftStore);
        fs::remove_file(data.join("launcher_profiles_microsoft_store.json")).unwrap();
        let err = pick_file(&data).unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, source })
                if *path == data.join("launcher_profiles.json") && source.kind() == io::ErrorKind::NotFound),
            "{err:?}"
        );
    }

    #[test]
    fn unreadable_profiles_are_listed_with_their_label() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join(".minecraft");
        write(
            &data.join("launcher_profiles.json"),
            json!({
                "profiles": {
                    "broken-json": { "name": "坏的", "type": "custom", "lastVersionId": "bad" },
                    "no-version": { "name": "", "type": "custom" },
                    "two-loaders": { "name": "两个加载器", "type": "custom", "lastVersionId": "mixed" },
                    "optifine": { "name": "OptiFine", "type": "custom", "lastVersionId": "1.20.1-OptiFine_HD_U_I6" },
                    "unsafe": { "name": "越界", "type": "custom", "lastVersionId": "..\\x" }
                }
            })
            .to_string()
            .as_bytes(),
        );
        write(&data.join("versions/bad/bad.json"), b"{\n oops");
        write_version(
            &data,
            "mixed",
            json!({
                "id": "mixed",
                "inheritsFrom": "1.20.1",
                "libraries": [
                    { "name": "net.fabricmc:fabric-loader:0.16.9" },
                    { "name": "org.quiltmc:quilt-loader:0.26.0" }
                ]
            }),
        );
        write_version(
            &data,
            "1.20.1-OptiFine_HD_U_I6",
            json!({
                "id": "1.20.1-OptiFine_HD_U_I6",
                "inheritsFrom": "1.20.1",
                "libraries": [{ "name": "optifine:OptiFine:1.20.1_HD_U_I6" }]
            }),
        );

        let scan = scan_root(&data).unwrap();
        let names: Vec<_> = scan.profiles.iter().map(|p| p.meta.id.as_str()).collect();
        assert_eq!(names, ["optifine"]);
        let optifine = scan
            .profiles
            .into_iter()
            .next()
            .unwrap()
            .into_pinned()
            .unwrap();
        assert_eq!(optifine.minecraft, "1.20.1");
        assert_eq!(optifine.loader, None);
        assert_eq!(
            optifine.unsupported,
            [UnsupportedComponent::Component {
                name: "OptiFine".to_owned()
            }]
        );

        let reasons: Vec<(String, ProfileKind, String)> = scan
            .broken
            .iter()
            .map(|broken| {
                assert_eq!(broken.dir, data);
                let label = broken.profile.clone().unwrap();
                (label.id, label.kind, broken.reason.to_string())
            })
            .collect();
        let bad = data.join("versions").join("bad").join("bad.json");
        assert_eq!(
            reasons,
            [
                (
                    "broken-json".to_owned(),
                    ProfileKind::Custom,
                    format!(
                        "无法解析 {}：JSON 格式无效（第 2 行第 2 列）",
                        bad.display()
                    )
                ),
                (
                    "no-version".to_owned(),
                    ProfileKind::Custom,
                    format!("无法导入 {}：缺少游戏版本", data.display())
                ),
                (
                    "two-loaders".to_owned(),
                    ProfileKind::Custom,
                    format!(
                        "无法导入 {}：实例同时使用了多个加载器：Fabric、Quilt",
                        data.join("versions").join("mixed").display()
                    )
                ),
                (
                    "unsafe".to_owned(),
                    ProfileKind::Custom,
                    format!(
                        "无法解析 {}：游戏版本号「..\\x」无效：含反斜杠",
                        data.join("launcher_profiles.json").display()
                    )
                ),
            ]
        );
    }

    #[test]
    fn folders_of_other_profiles_inside_the_game_folder_are_left_to_them() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join(".minecraft");
        let modded = data.join("installations").join("modded");
        // 配置里写的大小写与盘上不同，照样认得是套在 `.minecraft` 里面。
        let written = data.join("Installations").join("modded");
        write(
            &data.join("launcher_profiles.json"),
            json!({ "profiles": {
                "default": { "name": "", "type": "latest-release" },
                "modded": { "name": "整合", "type": "custom", "lastVersionId": "1.20.1", "gameDir": written.to_str().unwrap() }
            } })
            .to_string()
            .as_bytes(),
        );
        write(
            &modded.join("saves").join("空岛").join("level.dat"),
            b"level",
        );
        let skipped = |id: &str| {
            let mut skipped = read_profile(&data, ProfilesFile::Standard, id)
                .unwrap()
                .pin(&latest())
                .unwrap()
                .skip_top_level;
            skipped.sort();
            skipped
        };
        assert_eq!(
            skipped("default"),
            [
                "Installations",
                "assets",
                "bin",
                "launcher_profiles.json",
                "libraries",
                "runtime",
                "versions",
                "webcache",
                "webcache2",
            ]
        );
        // 套在里面的那个配置只跳过启动器自己的目录。
        let mut own = LAUNCHER_DIRS.to_vec();
        own.sort_unstable();
        assert_eq!(skipped("modded"), own);
    }

    #[test]
    fn a_profile_gone_from_the_file_is_unsupported() {
        let fx = fixture();
        let err = read_profile(&fx.data, ProfilesFile::Standard, "gone").unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceUnsupported { dir, reason }
                if *dir == fx.data && *reason == ForeignUnsupportedReason::ProfileNotFound),
            "{err:?}"
        );
    }

    #[test]
    fn unreadable_file_says_where_without_quoting_values() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("launcher_profiles.json");
        write(
            &path,
            b"{\"profiles\": {\"a\": {\"resolution\": \"C:\\\\secret\"}}}",
        );
        let err = scan_root(temp.path()).unwrap_err();
        assert!(
            matches!(&err, CoreError::ForeignInstanceInvalid { path: at, reason: ForeignInvalidReason::Json(problem) }
                if *at == path && problem.fault == crate::foreign::JsonFault::Value),
            "{err:?}"
        );
        assert!(!err.to_string().contains("secret"), "{err}");

        // 没有 `profiles` 的文件（别的启动器放的空壳）一个配置也没有，带 BOM 照读。
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend(br#"{"selectedProfile": "PCL"}"#);
        write(&path, &bytes);
        let scan = scan_root(temp.path()).unwrap();
        assert!(scan.profiles.is_empty() && scan.broken.is_empty());
    }

    #[test]
    fn incomplete_resolution_and_odd_java_are_listed_as_not_migrated() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join(".minecraft");
        let jdk = temp.path().join("jdk-17");
        fs::create_dir_all(jdk.join("bin")).unwrap();
        fs::write(jdk.join("bin").join("javaw.exe"), b"").unwrap();
        let other = temp.path().join("launcher.exe");
        fs::write(&other, b"").unwrap();
        let profile = |java: &Path, resolution: Value| json!({ "name": "x", "type": "custom", "lastVersionId": "1.20.1", "javaDir": java.to_str().unwrap(), "resolution": resolution });
        write(
            &data.join("launcher_profiles.json"),
            json!({ "profiles": { "dir": profile(&jdk, json!({ "width": 854, "height": 480 })), "odd": profile(&other, json!({ "width": 854 })) } })
                .to_string()
                .as_bytes(),
        );
        let settings_of = |id: &str| {
            read_profile(&data, ProfilesFile::Standard, id)
                .unwrap()
                .into_pinned()
                .unwrap()
                .settings
        };
        // 选的是 JDK 目录：找 bin 下的 javaw.exe。
        assert_eq!(
            settings_of("dir").java,
            Some(jdk.join("bin").join("javaw.exe"))
        );
        let odd = settings_of("odd");
        assert_eq!(odd.java, None);
        assert_eq!(odd.resolution, None);
        assert_eq!(
            odd.ignored,
            [
                IgnoredSetting {
                    key: "javaDir".to_owned(),
                    reason: IgnoredReason::NotJava { path: other },
                },
                IgnoredSetting {
                    key: "resolution".to_owned(),
                    reason: IgnoredReason::InvalidValue,
                },
            ]
        );
    }

    #[test]
    fn default_root_needs_a_profiles_file() {
        let temp = tempfile::tempdir().unwrap();
        assert!(default_roots_in(Some(temp.path().to_owned())).is_empty());
        write(
            &temp.path().join("launcher_profiles_microsoft_store.json"),
            b"{}",
        );
        assert_eq!(
            default_roots_in(Some(temp.path().to_owned())),
            [temp.path().to_owned()]
        );
        assert!(default_roots_in(None).is_empty());
        assert!(default_roots_in(Some(PathBuf::from(".minecraft"))).is_empty());

        // PCL、HMCL 用这个位置当游戏目录时放的占位文件不算。
        let other = tempfile::tempdir().unwrap();
        let profiles = other.path().join("launcher_profiles.json");
        write(
            &profiles,
            br#"{"selectedProfile": "(Default)","profiles": {"(Default)": {"name": "(Default)"}}}"#,
        );
        assert!(default_roots_in(Some(other.path().to_owned())).is_empty());

        // 之后又装了官方启动器：它的配置与占位配置同在一份文件里，按官方启动器读。
        write(
            &profiles,
            json!({ "profiles": {
                "(Default)": { "name": "(Default)" },
                "c0ffee00": { "name": "生存", "type": "custom", "lastVersionId": "1.20.1", "javaArgs": "-Xmx6G" }
            } })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(
            default_roots_in(Some(other.path().to_owned())),
            [other.path().to_owned()]
        );
    }
}
