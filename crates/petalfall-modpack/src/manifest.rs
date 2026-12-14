//! 整合包清单归一到 [`PackManifest`]。
//!
//! - Modrinth `modrinth.index.json`：`formatVersion` 1、`game` 为 `minecraft`，`files` 每项给出
//!   落点路径、sha1/sha512、可选的端侧要求 `env`、下载地址与大小，`dependencies` 给出 MC 与加载器版本；
//!   覆盖文件在 `overrides/`，客户端专用的 `client-overrides/` 叠在其上。
//! - CurseForge `manifest.json`：`manifestType` 为 `minecraftModpack`，`minecraft.modLoaders` 的 id 形如
//!   `forge-47.2.0`，`files` 只给工程与文件 id，覆盖文件目录名由 `overrides` 字段给出。
//! - MCBBS `mcbbs.packmeta`（HMCL 导出，也有写在带 `addons` 的 `manifest.json` 里的）：`addons` 给出游戏与
//!   加载器版本，`files` 里 `type` 为 `curse` 的是 CurseForge 文件，覆盖文件在 `overrides/`。
//! - HMCL 旧格式 `modpack.json`：`gameVersion` 给游戏版本，加载器要从 `minecraft/pack.json`（一份版本 JSON）
//!   的库里认，覆盖文件在 `minecraft/`。
//!
//! 后两种的字段依据 HMCL 的读包代码（`McbbsModpackManifest`、`HMCLModpackProvider`）与 PCL 的安装代码。
//! 包里写着、落樱不采用的内容（JVM 参数、游戏参数、服务器自动更新地址、装不了的组件）记进 [`LeftOut`]，由预览
//! 逐项说明，不让整个包导不进来。
//!
//! 清单里任何一处越出约定都整体拒收并带上原因，不猜、不跳过半个清单去装一个不完整的实例。

use std::collections::{BTreeMap, HashSet};

use petalfall_version::LoaderKind;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::path::SafeRelativePath;

pub(crate) const MODRINTH_DOCUMENT: &str = "modrinth.index.json";
pub(crate) const CURSEFORGE_DOCUMENT: &str = "manifest.json";
pub(crate) const MCBBS_DOCUMENT: &str = "mcbbs.packmeta";
pub(crate) const HMCL_DOCUMENT: &str = "modpack.json";
/// HMCL 旧格式里实例的版本 JSON，相对清单所在目录。
pub(crate) const HMCL_VERSION_DOCUMENT: &str = "minecraft/pack.json";

/// Modrinth 格式约定的下载主机：Modrinth 上架的整合包只会出现这四个。清单来自本地文件时地址是任意的，
/// 不设白名单就等于让一个文件指挥启动器去请求任意主机（含内网地址）。
pub(crate) const MODRINTH_PLATFORM_HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];

/// CurseForge 的文件分发主机。其他启动器导出 .mrpack 时会把 CurseForge 上的 Mod 写成它们，读包时认，
/// 导出时不写：这类地址不在格式约定的白名单里，别的启动器与 Modrinth 都可能拒收。
const CURSEFORGE_CDN_HOSTS: &[&str] = &["edge.forgecdn.net", "mediafilez.forgecdn.net"];

/// 读包时认的下载主机：格式约定的四个，加上 CurseForge 的分发主机。
const READ_ALLOWED_HOSTS: &[&[&str]] = &[MODRINTH_PLATFORM_HOSTS, CURSEFORGE_CDN_HOSTS];

/// 四种能写进 Modrinth 清单的加载器。
const PACK_LOADER_KINDS: [PackLoaderKind; 4] = [
    PackLoaderKind::Fabric,
    PackLoaderKind::Quilt,
    PackLoaderKind::Forge,
    PackLoaderKind::NeoForge,
];

/// 整合包格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackFormat {
    /// Modrinth `.mrpack`。
    Modrinth,
    /// CurseForge 导出的 `.zip`。
    #[serde(rename = "curseforge")]
    CurseForge,
}

/// 整合包文件本身是哪种启动器的格式，只记平台两种格式以外的。这几种导入时借平台格式的形状读：MCBBS 要下载的是
/// CurseForge 文件，记成 [`PackFormat::CurseForge`]；HMCL 与 MultiMC 的包没有要下载的文件，记成
/// [`PackFormat::Modrinth`]。`PackFormat` 说的只是这层形状，包实际是什么格式看这里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceFormat {
    /// MCBBS 格式：`mcbbs.packmeta`，或带 `addons` 的 `manifest.json`。
    Mcbbs,
    /// HMCL 旧格式：`modpack.json`。
    Hmcl,
    /// MultiMC、Prism Launcher 导出的实例。
    #[serde(rename = "multimc")]
    MultiMc,
}

/// 整合包要求的加载器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackLoaderKind {
    /// Fabric。
    Fabric,
    /// Quilt。
    Quilt,
    /// Forge。
    Forge,
    /// NeoForge。
    #[serde(rename = "neoforge")]
    NeoForge,
}

/// 加载器与版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackLoader {
    /// 加载器。
    pub kind: PackLoaderKind,
    /// 加载器版本（Forge / NeoForge 为不含 MC 前缀的版本号）。
    pub version: String,
}

/// Modrinth 清单里要下载的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModrinthFile {
    /// 相对实例目录的落点。
    pub path: SafeRelativePath,
    /// 下载地址（按顺序尝试）。
    pub urls: Vec<String>,
    /// 小写 sha1。
    pub sha1: String,
    /// 小写 sha512；清单没写或不是 128 位十六进制时为 `None`。只有 sha1 是必需的：现有的包与导入都只靠它，
    /// sha512 写坏了不拒收。
    pub sha512: Option<String>,
    /// 字节数。
    pub size: u64,
    /// 客户端可选（`env.client` 为 `optional`）。默认照装，调用方可以用
    /// [`RemoteFiles::exclude_optional`] 去掉不要的。
    pub optional: bool,
}

/// CurseForge 清单里要下载的一个文件：只有 id，下载地址要向 CurseForge 接口换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurseForgeFileRef {
    /// 工程 id。
    pub project_id: u32,
    /// 文件 id。
    pub file_id: u32,
}

/// 要下载的远程文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteFiles {
    /// Modrinth：地址、哈希、大小都在清单里。
    Modrinth(Vec<ModrinthFile>),
    /// CurseForge：只有 id。
    CurseForge(Vec<CurseForgeFileRef>),
}

impl RemoteFiles {
    /// 远程文件个数。
    pub fn len(&self) -> usize {
        match self {
            RemoteFiles::Modrinth(files) => files.len(),
            RemoteFiles::CurseForge(files) => files.len(),
        }
    }

    /// 是否没有远程文件。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 去掉调用方选择跳过的 Modrinth 可选文件，返回去掉的个数。路径按落点比较（Windows 下不区分
    /// 大小写），同一个文件写了两遍只算一次。
    ///
    /// 某个路径不是本包里 `optional` 为真的 Modrinth 文件，或包是 CurseForge 格式而 `paths` 非空，报
    /// [`Error::NotOptional`]。先全部核对再动清单，出错时清单原样不变。
    pub fn exclude_optional(&mut self, paths: &[String]) -> Result<usize> {
        let files = match self {
            RemoteFiles::Modrinth(files) => files,
            // CurseForge 清单没有可选文件：作者停用的项（required 为 false）解析时已经去掉了。
            RemoteFiles::CurseForge(_) => {
                return match paths.first() {
                    Some(path) => Err(Error::NotOptional { path: path.clone() }),
                    None => Ok(0),
                };
            }
        };
        let optional: HashSet<String> = files
            .iter()
            .filter(|f| f.optional)
            .map(|f| f.path.comparison_key())
            .collect();
        let mut skipped = HashSet::with_capacity(paths.len());
        for path in paths {
            // 过不了路径校验的不可能是包里的文件，与「不在可选清单里」同一个结论。
            let key = SafeRelativePath::new(path.as_str())
                .ok()
                .map(|p| p.comparison_key())
                .filter(|key| optional.contains(key))
                .ok_or_else(|| Error::NotOptional { path: path.clone() })?;
            skipped.insert(key);
        }
        let before = files.len();
        files.retain(|f| !skipped.contains(&f.path.comparison_key()));
        Ok(before - files.len())
    }
}

/// 归一后的整合包清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackManifest {
    /// 格式。
    pub format: PackFormat,
    /// 包本身的格式不是平台的两种时记下它，见 [`SourceFormat`]。
    pub source_format: Option<SourceFormat>,
    /// 整合包名。
    pub name: String,
    /// 整合包版本；CurseForge 清单可以不写。
    pub version: Option<String>,
    /// 简介（仅 Modrinth 有）。
    pub summary: Option<String>,
    /// 作者（仅 CurseForge 有）。
    pub author: Option<String>,
    /// MC 版本。
    pub minecraft: String,
    /// 加载器；原版整合包为 `None`。
    pub loader: Option<PackLoader>,
    /// 要下载的远程文件。
    pub remote: RemoteFiles,
    /// 覆盖文件所在的目录前缀（含结尾 `/`），按叠加顺序：后面的覆盖前面的。
    pub override_layers: Vec<String>,
    /// 作者写的推荐内存（MiB）：CurseForge 的 `minecraft.recommendedRam`、MCBBS 的 `launchInfo.minMemory`；没写或写 0
    /// 为 `None`。
    pub recommended_ram_mb: Option<u32>,
}

/// 包里写着、导入时不采用的一项。实例的启动参数归玩家自己定，包里写的参数与命令不照搬；服务器自动更新要信任
/// 包里给的地址，落樱另有带签名的服务器整合包；落樱装不了的组件照常导入其余部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LeftOut {
    /// 附加的 JVM 参数。
    JvmArgs,
    /// 附加的游戏参数。
    GameArgs,
    /// 启动前后执行的命令、包装命令。
    Commands,
    /// 服务器自动更新地址（MCBBS 的 `fileApi`）。
    UpdateServer,
    /// 落樱装不了的组件，如 OptiFine、LiteLoader。`name` 为组件名。
    Component { name: String },
    /// 认识的组件，但包里对它的自定义修改（MultiMC 的 `patches/<uid>.json`）不导入。
    Customized { name: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIndex {
    format_version: u32,
    game: String,
    version_id: String,
    name: String,
    #[serde(default)]
    summary: Option<String>,
    files: Vec<RawIndexFile>,
    dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIndexFile {
    path: String,
    hashes: RawHashes,
    #[serde(default)]
    env: Option<RawEnv>,
    downloads: Vec<String>,
    file_size: u64,
}

#[derive(Deserialize)]
struct RawHashes {
    sha1: String,
    /// 先收成任意 JSON 值：这一项以前不读，写成别的类型的包一直照装，现在也不能因为它拒收。
    #[serde(default)]
    sha512: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawEnv {
    client: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurseForge {
    minecraft: RawCurseForgeMinecraft,
    manifest_type: String,
    manifest_version: u32,
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    author: Option<String>,
    files: Vec<RawCurseForgeFile>,
    #[serde(default)]
    overrides: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurseForgeMinecraft {
    version: String,
    #[serde(default)]
    mod_loaders: Vec<RawCurseForgeLoader>,
    /// 先收成任意 JSON 值：这一项没有官方规范，写成别的类型也不该让整个包导不进来。
    #[serde(default)]
    recommended_ram: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawCurseForgeLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
struct RawCurseForgeFile {
    #[serde(rename = "projectID")]
    project_id: u32,
    #[serde(rename = "fileID")]
    file_id: u32,
    #[serde(default = "default_required")]
    required: bool,
}

fn default_required() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMcbbs {
    manifest_type: String,
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    file_api: Option<String>,
    addons: Vec<RawAddon>,
    #[serde(default)]
    files: Vec<RawMcbbsFile>,
    #[serde(default)]
    launch_info: Option<RawLaunchInfo>,
}

#[derive(Deserialize)]
struct RawAddon {
    id: String,
    version: String,
}

/// `addon` 是覆盖层里文件的清单（路径与哈希，供服务器自动更新比对），文件本身已在 `overrides/` 里。
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RawMcbbsFile {
    Curse {
        #[serde(rename = "projectID")]
        project_id: u32,
        #[serde(rename = "fileID")]
        file_id: u32,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLaunchInfo {
    #[serde(default)]
    min_memory: Option<serde_json::Value>,
    #[serde(default)]
    java_argument: Option<Vec<String>>,
    #[serde(default)]
    launch_argument: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHmcl {
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    game_version: Option<String>,
}

/// 有一项不是空白。
fn any_text(values: Option<&[String]>) -> bool {
    values.is_some_and(|values| values.iter().any(|v| !v.trim().is_empty()))
}

fn non_blank(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

impl PackManifest {
    /// 解析 Modrinth `modrinth.index.json`。
    pub fn parse_modrinth(bytes: &[u8]) -> Result<Self> {
        let raw: RawIndex = serde_json::from_slice(bytes)
            .map_err(|err| Error::invalid(MODRINTH_DOCUMENT, err.to_string()))?;
        if raw.format_version != 1 {
            return Err(Error::invalid(
                MODRINTH_DOCUMENT,
                format!("formatVersion 为 {}，只支持 1", raw.format_version),
            ));
        }
        if raw.game != "minecraft" {
            return Err(Error::invalid(
                MODRINTH_DOCUMENT,
                format!("game 为 {}，只支持 minecraft", raw.game),
            ));
        }
        let name = required_text(MODRINTH_DOCUMENT, "name", &raw.name)?;
        let version = required_text(MODRINTH_DOCUMENT, "versionId", &raw.version_id)?;
        let minecraft = raw
            .dependencies
            .get("minecraft")
            .map(|v| game_version(MODRINTH_DOCUMENT, "dependencies.minecraft", v))
            .transpose()?
            .ok_or_else(|| Error::invalid(MODRINTH_DOCUMENT, "dependencies 里没有 minecraft"))?;
        let loader = modrinth_loader(&raw.dependencies)?;

        let mut seen = HashSet::new();
        let mut files = Vec::with_capacity(raw.files.len());
        for file in raw.files {
            let optional = match file.env.as_ref().map(|e| e.client.as_str()) {
                None | Some("required") => false,
                Some("optional") => true,
                // 只给服务端用的文件不进客户端实例。
                Some("unsupported") => continue,
                Some(other) => {
                    return Err(Error::invalid(
                        MODRINTH_DOCUMENT,
                        format!("{} 的 env.client 取值 {other} 无法识别", file.path),
                    ));
                }
            };
            let path =
                SafeRelativePath::new(file.path.clone()).map_err(|source| Error::UnsafePath {
                    path: file.path.clone(),
                    source,
                })?;
            if !seen.insert(path.comparison_key()) {
                return Err(Error::DuplicatePath { path: file.path });
            }
            if file.downloads.is_empty() {
                return Err(Error::invalid(
                    MODRINTH_DOCUMENT,
                    format!("{} 没有下载地址", file.path),
                ));
            }
            for url in &file.downloads {
                check_download_url(url, READ_ALLOWED_HOSTS).map_err(|reason| {
                    Error::invalid(
                        MODRINTH_DOCUMENT,
                        format!("{} 的下载地址 {url} {reason}", file.path),
                    )
                })?;
            }
            let sha1 = file.hashes.sha1.to_ascii_lowercase();
            if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::invalid(
                    MODRINTH_DOCUMENT,
                    format!("{} 的 sha1 不是 40 位十六进制", file.path),
                ));
            }
            let sha512 = file
                .hashes
                .sha512
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .map(str::to_ascii_lowercase)
                .filter(|hex| hex.len() == 128 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
            files.push(ModrinthFile {
                path,
                urls: file.downloads,
                sha1,
                sha512,
                size: file.file_size,
                optional,
            });
        }

        Ok(PackManifest {
            format: PackFormat::Modrinth,
            source_format: None,
            name,
            version: Some(version),
            summary: raw.summary.filter(|s| !s.trim().is_empty()),
            author: None,
            minecraft,
            loader,
            remote: RemoteFiles::Modrinth(files),
            override_layers: vec!["overrides/".to_owned(), "client-overrides/".to_owned()],
            recommended_ram_mb: None,
        })
    }

    /// 解析 CurseForge `manifest.json`。
    pub fn parse_curseforge(bytes: &[u8]) -> Result<Self> {
        let raw: RawCurseForge = serde_json::from_slice(bytes)
            .map_err(|err| Error::invalid(CURSEFORGE_DOCUMENT, err.to_string()))?;
        if raw.manifest_type != "minecraftModpack" {
            return Err(Error::invalid(
                CURSEFORGE_DOCUMENT,
                format!(
                    "manifestType 为 {}，只支持 minecraftModpack",
                    raw.manifest_type
                ),
            ));
        }
        if raw.manifest_version != 1 {
            return Err(Error::invalid(
                CURSEFORGE_DOCUMENT,
                format!("manifestVersion 为 {}，只支持 1", raw.manifest_version),
            ));
        }
        let name = required_text(CURSEFORGE_DOCUMENT, "name", &raw.name)?;
        let minecraft = game_version(
            CURSEFORGE_DOCUMENT,
            "minecraft.version",
            &raw.minecraft.version,
        )?;
        let loader = raw
            .minecraft
            .mod_loaders
            .iter()
            .find(|l| l.primary)
            .or_else(|| raw.minecraft.mod_loaders.first())
            .map(|l| curseforge_loader(&l.id))
            .transpose()?;

        // 非必需的文件在 CurseForge 里是作者停用的项，不装；同一文件写了两遍只装一次。
        let mut seen = HashSet::new();
        let files = raw
            .files
            .iter()
            .filter(|f| f.required)
            .filter(|f| seen.insert(f.file_id))
            .map(|f| CurseForgeFileRef {
                project_id: f.project_id,
                file_id: f.file_id,
            })
            .collect();

        let overrides = raw.overrides.unwrap_or_else(|| "overrides".to_owned());
        let dir = SafeRelativePath::new(overrides.clone()).map_err(|source| Error::UnsafePath {
            path: overrides.clone(),
            source,
        })?;

        Ok(PackManifest {
            format: PackFormat::CurseForge,
            source_format: None,
            name,
            version: raw.version.filter(|v| !v.trim().is_empty()),
            summary: None,
            author: raw.author.filter(|a| !a.trim().is_empty()),
            minecraft,
            loader,
            remote: RemoteFiles::CurseForge(files),
            override_layers: vec![format!("{}/", dir.as_str())],
            recommended_ram_mb: recommended_ram(
                "minecraft.recommendedRam",
                raw.minecraft.recommended_ram.as_ref(),
            ),
        })
    }

    /// 解析 MCBBS 清单。`document` 是它所在的文件：`mcbbs.packmeta`，或带 `addons` 的 `manifest.json`。
    ///
    /// `addons` 里 `game` 是游戏版本；Forge、NeoForge、Fabric、Quilt 是加载器；Cleanroom、Legacy Fabric 也是加载器，
    /// 落樱装不了，没有它包里的 Mod 加载不起来，整体拒收；其余（OptiFine、LiteLoader、Fabric API 一类）记进
    /// [`LeftOut::Component`]，其中 Fabric API 一类的 jar 已在覆盖层 `mods/` 里时由读包的一层去掉。`files` 里只有
    /// CurseForge 文件要下载，按工程与文件 id 交给上层换地址。
    pub fn parse_mcbbs(bytes: &[u8], document: &'static str) -> Result<(Self, Vec<LeftOut>)> {
        let raw: RawMcbbs = serde_json::from_slice(bytes)
            .map_err(|err| Error::invalid(document, err.to_string()))?;
        if raw.manifest_type != "minecraftModpack" {
            return Err(Error::invalid(
                document,
                format!(
                    "manifestType 为 {}，只支持 minecraftModpack",
                    raw.manifest_type
                ),
            ));
        }
        let name = required_text(document, "name", &raw.name)?;
        let mut minecraft = None;
        let mut loaders = Vec::new();
        let mut left_out = Vec::new();
        for addon in &raw.addons {
            let field = format!("addons[{}]", addon.id);
            let kind = match addon.id.as_str() {
                "game" => {
                    minecraft = Some(game_version(document, &field, &addon.version)?);
                    continue;
                }
                "forge" => PackLoaderKind::Forge,
                "neoforge" => PackLoaderKind::NeoForge,
                "fabric" => PackLoaderKind::Fabric,
                "quilt" => PackLoaderKind::Quilt,
                "cleanroom" | "legacyfabric" => {
                    return Err(Error::invalid(
                        document,
                        format!("加载器 {} 不支持", addon.id),
                    ));
                }
                other => {
                    left_out.push(LeftOut::Component {
                        name: component_name(other),
                    });
                    continue;
                }
            };
            loaders.push(PackLoader {
                kind,
                version: loader_version(document, &field, &addon.version)?,
            });
        }
        let minecraft = minecraft.ok_or_else(|| Error::invalid(document, "addons 里没有 game"))?;
        let loader = single_loader(document, "addons", loaders)?;

        let mut seen = HashSet::new();
        let files = raw
            .files
            .iter()
            .filter_map(|file| match file {
                RawMcbbsFile::Curse {
                    project_id,
                    file_id,
                } => Some(CurseForgeFileRef {
                    project_id: *project_id,
                    file_id: *file_id,
                }),
                RawMcbbsFile::Other => None,
            })
            .filter(|file| seen.insert(file.file_id))
            .collect();

        let launch = raw.launch_info.as_ref();
        if any_text(launch.and_then(|l| l.java_argument.as_deref())) {
            left_out.push(LeftOut::JvmArgs);
        }
        if any_text(launch.and_then(|l| l.launch_argument.as_deref())) {
            left_out.push(LeftOut::GameArgs);
        }
        if raw
            .file_api
            .as_deref()
            .is_some_and(|api| !api.trim().is_empty())
        {
            left_out.push(LeftOut::UpdateServer);
        }

        Ok((
            PackManifest {
                format: PackFormat::CurseForge,
                source_format: Some(SourceFormat::Mcbbs),
                name,
                version: non_blank(raw.version),
                summary: non_blank(raw.description),
                author: non_blank(raw.author),
                minecraft,
                loader,
                remote: RemoteFiles::CurseForge(files),
                override_layers: vec!["overrides/".to_owned()],
                recommended_ram_mb: recommended_ram(
                    "launchInfo.minMemory",
                    launch.and_then(|l| l.min_memory.as_ref()),
                ),
            },
            left_out,
        ))
    }

    /// 解析 HMCL 旧格式：`modpack.json` 与（有的话）`minecraft/pack.json`。
    ///
    /// 游戏版本取 `gameVersion`。加载器从版本 JSON 的库里认（与识别实例加载器同一套规则），OptiFine、LiteLoader
    /// 记进 [`LeftOut::Component`]。包里只有覆盖文件，没有要下载的文件；版本 JSON 本身不落进实例。
    pub fn parse_hmcl(modpack: &[u8], version_json: Option<&[u8]>) -> Result<(Self, Vec<LeftOut>)> {
        let raw: RawHmcl = serde_json::from_slice(modpack)
            .map_err(|err| Error::invalid(HMCL_DOCUMENT, err.to_string()))?;
        let name = required_text(HMCL_DOCUMENT, "name", &raw.name)?;
        let minecraft = game_version(
            HMCL_DOCUMENT,
            "gameVersion",
            raw.game_version.as_deref().unwrap_or_default(),
        )?;
        let mut loaders = Vec::new();
        let mut left_out = Vec::new();
        if let Some(bytes) = version_json {
            let text = std::str::from_utf8(bytes)
                .map_err(|err| Error::invalid(HMCL_VERSION_DOCUMENT, err.to_string()))?;
            let version = petalfall_version::VersionJson::from_json_str(text)
                .map_err(|err| Error::invalid(HMCL_VERSION_DOCUMENT, err.to_string()))?;
            for found in petalfall_version::detect_loaders(&version) {
                let kind = match found.kind {
                    LoaderKind::Forge => PackLoaderKind::Forge,
                    LoaderKind::NeoForge => PackLoaderKind::NeoForge,
                    LoaderKind::Fabric => PackLoaderKind::Fabric,
                    LoaderKind::Quilt => PackLoaderKind::Quilt,
                    LoaderKind::OptiFine | LoaderKind::LiteLoader => {
                        left_out.push(LeftOut::Component {
                            name: found.kind.as_str().to_owned(),
                        });
                        continue;
                    }
                };
                let version = found.version.ok_or_else(|| {
                    Error::invalid(
                        HMCL_VERSION_DOCUMENT,
                        format!("libraries 里有 {}，但没有它的版本号", found.kind.as_str()),
                    )
                })?;
                loaders.push(PackLoader {
                    kind,
                    version: loader_version(HMCL_VERSION_DOCUMENT, "libraries", &version)?,
                });
            }
        }
        let loader = single_loader(HMCL_VERSION_DOCUMENT, "libraries", loaders)?;
        Ok((
            PackManifest {
                format: PackFormat::Modrinth,
                source_format: Some(SourceFormat::Hmcl),
                name,
                version: non_blank(raw.version),
                summary: non_blank(raw.description),
                author: non_blank(raw.author),
                minecraft,
                loader,
                remote: RemoteFiles::Modrinth(Vec::new()),
                override_layers: vec!["minecraft/".to_owned()],
                recommended_ram_mb: None,
            },
            left_out,
        ))
    }
}

/// 加载器至多一个：同时要求两个加载器的包装不出来。
fn single_loader(
    document: &'static str,
    field: &str,
    mut loaders: Vec<PackLoader>,
) -> Result<Option<PackLoader>> {
    match loaders.len() {
        0 | 1 => Ok(loaders.pop()),
        _ => Err(Error::invalid(
            document,
            format!("{field} 里同时要求了多个加载器"),
        )),
    }
}

/// MCBBS 里按 Mod 装进 `mods/` 的组件：HMCL 装包时把它们下成 `<id>-<版本>.jar`，平台上的 jar 另有自己的名字。
/// 导出的包常把这个 jar 一并带在覆盖层里，带着时这个组件不缺，不必列成装不了的组件。
struct ModComponent {
    id: &'static str,
    name: &'static str,
    /// jar 文件名的开头（小写），后面紧跟 `-` 与版本号。
    jars: &'static [&'static str],
}

const MOD_COMPONENTS: [ModComponent; 2] = [
    ModComponent {
        id: "fabric-api",
        name: "Fabric API",
        jars: &["fabric-api"],
    },
    // HMCL 装的是 Modrinth 上 QFAPI 与 QSL 合在一起的那个工程，它的 jar 有过这几种名字。
    ModComponent {
        id: "quilt-api",
        name: "Quilted Fabric API",
        jars: &["quilt-api", "quilted-fabric-api", "qfapi", "qsl"],
    },
];

/// MCBBS 组件 id 的显示名：常见的几个给正式名称，其余原样。
fn component_name(id: &str) -> String {
    if let Some(component) = MOD_COMPONENTS.iter().find(|c| c.id == id) {
        return component.name.to_owned();
    }
    match id {
        "optifine" => "OptiFine".to_owned(),
        "liteloader" => "LiteLoader".to_owned(),
        other => other.to_owned(),
    }
}

/// `item` 是按 Mod 装的组件，且 `mod_jars`（`mods/` 下的 jar 文件名，小写）里已经有它的 jar。
pub(crate) fn component_bundled(item: &LeftOut, mod_jars: &[String]) -> bool {
    let LeftOut::Component { name } = item else {
        return false;
    };
    MOD_COMPONENTS
        .iter()
        .filter(|component| component.name == name)
        .flat_map(|component| component.jars)
        .any(|prefix| {
            mod_jars.iter().any(|jar| {
                jar.strip_prefix(prefix)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
            })
        })
}

/// 清单里写的推荐内存：正整数（MiB）才算推荐值，0 是导出时没填。它只影响自动内存的估算，与装出来的实例无关，所以
/// 写坏了只记日志、按没写处理，不像清单的其它部分那样整体拒收。CurseForge 没有公开 `recommendedRam` 的规范，键名与
/// 单位依据 Prism Launcher 的读法与真实整合包；MCBBS 的 `minMemory` 由 HMCL 按 MiB 写出。
fn recommended_ram(field: &str, value: Option<&serde_json::Value>) -> Option<u32> {
    let value = value?;
    match value.as_u64().map(u32::try_from) {
        Some(Ok(0)) => None,
        Some(Ok(mb)) => Some(mb),
        _ => {
            tracing::warn!(field, value = %value, "整合包清单里的推荐内存不是 MiB 整数，忽略");
            None
        }
    }
}

fn required_text(document: &'static str, field: &str, value: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(Error::invalid(document, format!("{field} 为空")));
    }
    Ok(trimmed.to_owned())
}

/// 游戏版本号会原样拼成版本目录与版本 JSON 的路径（`versions/<版本号>/<版本号>.json`），导入的准备阶段就按
/// 它去读盘，必须是单个安全的路径段：绝对路径拼上去会把前面的游戏目录整个换掉，写成网络路径的读一下就连
/// 到别人的机器上了。
pub(crate) fn game_version(document: &'static str, field: &str, value: &str) -> Result<String> {
    let version = required_text(document, field, value)?;
    petalfall_version::check_path_segment(&version).map_err(|problem| {
        Error::invalid(
            document,
            format!("{field} 的游戏版本号「{version}」不可用：{problem}"),
        )
    })?;
    Ok(version)
}

/// 加载器版本号会原样拼进安装器的下载地址、缓存文件名与版本 id，必须是单个安全的路径段。
pub(crate) fn loader_version(document: &'static str, field: &str, value: &str) -> Result<String> {
    let version = required_text(document, field, value)?;
    petalfall_version::check_path_segment(&version).map_err(|problem| {
        Error::invalid(
            document,
            format!("{field} 的加载器版本号「{version}」不可用：{problem}"),
        )
    })?;
    Ok(version)
}

/// Modrinth 的加载器依赖：至多一个。新出现的依赖 id 按格式约定可能随时增加，不认识的只记日志。
fn modrinth_loader(dependencies: &BTreeMap<String, String>) -> Result<Option<PackLoader>> {
    let mut found = Vec::new();
    for (key, value) in dependencies {
        if key == "minecraft" {
            continue;
        }
        let Some(kind) = PACK_LOADER_KINDS
            .into_iter()
            .find(|kind| loader_dependency_key(*kind) == key)
        else {
            tracing::warn!(dependency = %key, version = %value, "Modrinth 整合包依赖里有不认识的项，忽略");
            continue;
        };
        found.push(PackLoader {
            kind,
            version: loader_version(MODRINTH_DOCUMENT, &format!("dependencies.{key}"), value)?,
        });
    }
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => Err(Error::invalid(
            MODRINTH_DOCUMENT,
            "dependencies 里同时要求了多个加载器",
        )),
    }
}

/// 加载器在 Modrinth 清单 `dependencies` 里的键。读包与写包共用，两边对同一个加载器不会认出两种写法。
pub(crate) fn loader_dependency_key(kind: PackLoaderKind) -> &'static str {
    match kind {
        PackLoaderKind::Fabric => "fabric-loader",
        PackLoaderKind::Quilt => "quilt-loader",
        PackLoaderKind::Forge => "forge",
        PackLoaderKind::NeoForge => "neoforge",
    }
}

/// CurseForge 的加载器 id：`<加载器>-<版本>`，如 `forge-47.2.0`、`neoforge-21.1.42`、`fabric-0.15.0`。
fn curseforge_loader(id: &str) -> Result<PackLoader> {
    let (kind, version) = id
        .split_once('-')
        .ok_or_else(|| Error::invalid(CURSEFORGE_DOCUMENT, format!("加载器 id {id} 缺少版本")))?;
    let kind = match kind.to_ascii_lowercase().as_str() {
        "fabric" => PackLoaderKind::Fabric,
        "quilt" => PackLoaderKind::Quilt,
        "forge" => PackLoaderKind::Forge,
        "neoforge" => PackLoaderKind::NeoForge,
        _ => {
            return Err(Error::invalid(
                CURSEFORGE_DOCUMENT,
                format!("加载器 {id} 不支持"),
            ));
        }
    };
    Ok(PackLoader {
        kind,
        version: loader_version(CURSEFORGE_DOCUMENT, "minecraft.modLoaders[].id", version)?,
    })
}

/// 下载地址只收 https、不带用户凭据、主机在 `allowed` 的某一张表里；返回拒收原因。读包与导出共用这一套
/// 判定，只是认的主机表不同。
pub(crate) fn check_download_url(
    raw: &str,
    allowed: &[&[&str]],
) -> std::result::Result<(), &'static str> {
    let url = url::Url::parse(raw).map_err(|_| "不是合法地址")?;
    if url.scheme() != "https" {
        return Err("不是 https");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("带有用户凭据");
    }
    let host = url.host_str().ok_or("没有主机名")?;
    if !allowed.iter().any(|hosts| hosts.contains(&host)) {
        return Err("的主机不在允许范围内");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(files: serde_json::Value, dependencies: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "测试包",
            "files": files, "dependencies": dependencies
        }))
        .unwrap()
    }

    fn file(path: &str, client: Option<&str>, url: &str) -> serde_json::Value {
        let mut value = serde_json::json!({
            "path": path,
            "hashes": {"sha1": "0F4A890D07402280686A518579FA9FA02309E315", "sha512": "x"},
            "downloads": [url],
            "fileSize": 10
        });
        if let Some(client) = client {
            value["env"] = serde_json::json!({"client": client, "server": "required"});
        }
        value
    }

    const CDN: &str = "https://cdn.modrinth.com/data/a/versions/b/a.jar";

    #[test]
    fn parses_real_modrinth_index_excerpt() {
        let bytes =
            include_bytes!("../tests/fixtures/fabulously-optimized-14.1.1.modrinth.index.json");
        let pack = PackManifest::parse_modrinth(bytes).unwrap();
        assert_eq!(pack.format, PackFormat::Modrinth);
        assert_eq!(pack.name, "Fabulously Optimized");
        assert_eq!(pack.version.as_deref(), Some("14.1.1"));
        assert_eq!(pack.minecraft, "26.2");
        assert_eq!(
            pack.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.19.5".into()
            })
        );
        let RemoteFiles::Modrinth(files) = &pack.remote else {
            panic!("应为 Modrinth 文件");
        };
        assert_eq!(files.len(), 3);
        assert_eq!(
            files[0].path.as_str(),
            "mods/BetterGrassify-1.8.7+fabric.26.2.jar"
        );
        assert_eq!(files[0].sha1, "0f4a890d07402280686a518579fa9fa02309e315");
        assert_eq!(
            files[0].sha512.as_deref(),
            Some(
                "7b70e796cea2ee57a6022108092517b6aa39d5a19b8da1de26685ae53b8fbb4717cd91ee1d232c54efa8e210ebe9b760d3dab79bf9a5fdb5ae75d97b461a1fab"
            )
        );
        assert_eq!(files[0].size, 88858);
        assert!(!files[0].optional);
        assert_eq!(
            pack.override_layers,
            vec!["overrides/", "client-overrides/"]
        );
    }

    #[test]
    fn parses_real_curseforge_manifest_excerpt() {
        let bytes = include_bytes!("../tests/fixtures/fabulously-optimized-14.1.1.manifest.json");
        let pack = PackManifest::parse_curseforge(bytes).unwrap();
        assert_eq!(pack.format, PackFormat::CurseForge);
        assert_eq!(pack.name, "Fabulously Optimized");
        assert_eq!(pack.version.as_deref(), Some("14.1.1"));
        assert_eq!(pack.author.as_deref(), Some("robotkoer"));
        assert_eq!(pack.minecraft, "26.2");
        assert_eq!(pack.loader.as_ref().unwrap().kind, PackLoaderKind::Fabric);
        assert_eq!(pack.loader.as_ref().unwrap().version, "0.19.5");
        assert_eq!(
            pack.remote,
            RemoteFiles::CurseForge(vec![
                CurseForgeFileRef {
                    project_id: 844662,
                    file_id: 9064962
                },
                CurseForgeFileRef {
                    project_id: 308702,
                    file_id: 8966634
                },
                CurseForgeFileRef {
                    project_id: 1367508,
                    file_id: 8973656
                },
            ])
        );
        assert_eq!(pack.override_layers, vec!["overrides/"]);
        assert_eq!(pack.recommended_ram_mb, None, "这份真实清单没写推荐内存");
    }

    #[test]
    fn curseforge_recommended_ram_is_read_and_bad_values_are_ignored() {
        let with_ram = |ram: serde_json::Value| {
            let mut doc: serde_json::Value =
                serde_json::from_slice(&curseforge(serde_json::json!([]), serde_json::json!([])))
                    .unwrap();
            doc["minecraft"]["recommendedRam"] = ram;
            PackManifest::parse_curseforge(&serde_json::to_vec(&doc).unwrap())
                .unwrap()
                .recommended_ram_mb
        };
        assert_eq!(with_ram(serde_json::json!(10240)), Some(10240));
        assert_eq!(with_ram(serde_json::json!(0)), None, "0 是导出时没填");
        for bad in [
            serde_json::json!(-1),
            serde_json::json!(8192.5),
            serde_json::json!("8G"),
            serde_json::json!(u64::from(u32::MAX) + 1),
            serde_json::Value::Null,
        ] {
            assert_eq!(with_ram(bad.clone()), None, "{bad}");
        }
        let modrinth = PackManifest::parse_modrinth(&index(
            serde_json::json!([]),
            serde_json::json!({"minecraft": "1.20.1"}),
        ))
        .unwrap();
        assert_eq!(modrinth.recommended_ram_mb, None);
    }

    #[test]
    fn modrinth_env_skips_server_only_and_marks_optional() {
        let pack = PackManifest::parse_modrinth(&index(
            serde_json::json!([
                file("mods/a.jar", Some("required"), CDN),
                file("mods/b.jar", Some("optional"), CDN),
                file("mods/server-only.jar", Some("unsupported"), CDN),
                file("mods/c.jar", None, CDN)
            ]),
            serde_json::json!({"minecraft": "1.21.1"}),
        ))
        .unwrap();
        let RemoteFiles::Modrinth(files) = pack.remote else {
            panic!()
        };
        let paths: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str().to_owned(), f.optional))
            .collect();
        assert_eq!(
            paths,
            vec![
                ("mods/a.jar".to_owned(), false),
                ("mods/b.jar".to_owned(), true),
                ("mods/c.jar".to_owned(), false)
            ]
        );
        assert_eq!(pack.loader, None, "只有 minecraft 依赖即原版整合包");
    }

    /// sha512 转小写；缺、为 null、长度不对、不是十六进制、写成别的类型都记 None，整份清单照收。
    #[test]
    fn modrinth_sha512_is_lowercased_and_malformed_values_are_dropped_not_rejected() {
        let with_sha512 = |path: &str, sha512: serde_json::Value| {
            let mut value = file(path, None, CDN);
            value["hashes"]["sha512"] = sha512;
            value
        };
        let mut missing = file("mods/missing.jar", None, CDN);
        missing["hashes"].as_object_mut().unwrap().remove("sha512");
        let pack = PackManifest::parse_modrinth(&index(
            serde_json::json!([
                with_sha512("mods/upper.jar", serde_json::json!("AB".repeat(64))),
                with_sha512("mods/short.jar", serde_json::json!("ab".repeat(63))),
                with_sha512("mods/not-hex.jar", serde_json::json!("zz".repeat(64))),
                with_sha512("mods/number.jar", serde_json::json!(512)),
                with_sha512("mods/null.jar", serde_json::Value::Null),
                missing,
                file("mods/placeholder.jar", None, CDN)
            ]),
            serde_json::json!({"minecraft": "1.21.1"}),
        ))
        .unwrap();
        let RemoteFiles::Modrinth(files) = pack.remote else {
            panic!("应为 Modrinth 文件")
        };
        let lower = "ab".repeat(64);
        let sha512: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.sha512.as_deref()))
            .collect();
        assert_eq!(
            sha512,
            vec![
                ("mods/upper.jar", Some(lower.as_str())),
                ("mods/short.jar", None),
                ("mods/not-hex.jar", None),
                ("mods/number.jar", None),
                ("mods/null.jar", None),
                ("mods/missing.jar", None),
                ("mods/placeholder.jar", None),
            ]
        );
    }

    fn optional_pack() -> RemoteFiles {
        PackManifest::parse_modrinth(&index(
            serde_json::json!([
                file("mods/required.jar", Some("required"), CDN),
                file("mods/Helper.jar", Some("optional"), CDN),
                file("resourcepacks/extra.zip", Some("optional"), CDN),
                file("mods/plain.jar", None, CDN)
            ]),
            serde_json::json!({"minecraft": "1.21.1"}),
        ))
        .unwrap()
        .remote
    }

    fn remaining(remote: &RemoteFiles) -> Vec<String> {
        let RemoteFiles::Modrinth(files) = remote else {
            panic!("应为 Modrinth 文件")
        };
        files.iter().map(|f| f.path.as_str().to_owned()).collect()
    }

    #[test]
    fn exclude_optional_drops_only_the_chosen_optional_files() {
        let mut remote = optional_pack();
        assert_eq!(remote.len(), 4);
        assert_eq!(remote.exclude_optional(&[]).unwrap(), 0);
        assert_eq!(remote.len(), 4);

        assert_eq!(
            remote
                .exclude_optional(&["resourcepacks/extra.zip".into()])
                .unwrap(),
            1
        );
        assert_eq!(remote.len(), 3);
        assert_eq!(
            remaining(&remote),
            vec!["mods/required.jar", "mods/Helper.jar", "mods/plain.jar"]
        );

        // 落点按 Windows 规则比较；同一个文件写两遍只去掉一次。
        assert_eq!(
            remote
                .exclude_optional(&["MODS/helper.JAR".into(), "mods/Helper.jar".into()])
                .unwrap(),
            1
        );
        assert_eq!(
            remaining(&remote),
            vec!["mods/required.jar", "mods/plain.jar"]
        );
    }

    #[test]
    fn exclude_optional_rejects_paths_that_are_not_optional_and_leaves_list_intact() {
        for bad in [
            "mods/required.jar",
            "mods/plain.jar",
            "mods/not-in-pack.jar",
            "../mods/Helper.jar",
            "",
        ] {
            let mut remote = optional_pack();
            // 合法的那一项排在前面：出错时也不能先把它去掉。
            let err = remote
                .exclude_optional(&["mods/Helper.jar".into(), bad.into()])
                .unwrap_err();
            assert!(
                matches!(&err, Error::NotOptional { path } if path == bad),
                "{bad}: {err:?}"
            );
            assert_eq!(remote.len(), 4, "{bad}");
        }
    }

    #[test]
    fn exclude_optional_on_curseforge_only_accepts_an_empty_list() {
        let mut remote = RemoteFiles::CurseForge(vec![CurseForgeFileRef {
            project_id: 1,
            file_id: 10,
        }]);
        assert_eq!(remote.exclude_optional(&[]).unwrap(), 0);
        let err = remote.exclude_optional(&["mods/a.jar".into()]).unwrap_err();
        assert!(matches!(&err, Error::NotOptional { path } if path == "mods/a.jar"));
        assert_eq!(remote.len(), 1);
    }

    #[test]
    fn exclude_optional_random_subsets_shrink_by_exactly_the_subset() {
        // 固定种子的 xorshift：每轮随机挑一组可选文件跳过，可复现。
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..32 {
            let total = (next() % 40) as usize + 1;
            let files: Vec<_> = (0..total)
                .map(|i| {
                    let client = if next() % 2 == 0 {
                        "optional"
                    } else {
                        "required"
                    };
                    file(&format!("mods/m{i:02}.jar"), Some(client), CDN)
                })
                .collect();
            let mut remote = PackManifest::parse_modrinth(&index(
                serde_json::Value::Array(files),
                serde_json::json!({"minecraft": "1.21.1"}),
            ))
            .unwrap()
            .remote;
            let RemoteFiles::Modrinth(parsed) = &remote else {
                panic!()
            };
            let mut chosen = Vec::new();
            for f in parsed.iter().filter(|f| f.optional) {
                match next() % 3 {
                    0 => {}
                    1 => chosen.push(f.path.as_str().to_owned()),
                    _ => chosen.push(f.path.as_str().to_uppercase()),
                }
            }
            let removed = remote.exclude_optional(&chosen).unwrap();
            assert_eq!(removed, chosen.len(), "round {round}");
            assert_eq!(remote.len(), total - chosen.len(), "round {round}");
            let left: HashSet<String> = remaining(&remote)
                .into_iter()
                .map(|p| p.to_lowercase())
                .collect();
            assert!(
                chosen.iter().all(|c| !left.contains(&c.to_lowercase())),
                "round {round}"
            );
        }
    }

    #[test]
    fn modrinth_loader_dependency_maps_each_kind_and_rejects_two() {
        for (key, kind) in [
            ("fabric-loader", PackLoaderKind::Fabric),
            ("quilt-loader", PackLoaderKind::Quilt),
            ("forge", PackLoaderKind::Forge),
            ("neoforge", PackLoaderKind::NeoForge),
        ] {
            let pack = PackManifest::parse_modrinth(&index(
                serde_json::json!([]),
                serde_json::json!({"minecraft": "1.21.1", key: "1.2.3", "some-future-thing": "9"}),
            ))
            .unwrap();
            assert_eq!(
                pack.loader.unwrap(),
                PackLoader {
                    kind,
                    version: "1.2.3".into()
                }
            );
        }
        let err = PackManifest::parse_modrinth(&index(
            serde_json::json!([]),
            serde_json::json!({"minecraft": "1.21.1", "forge": "1", "fabric-loader": "2"}),
        ))
        .unwrap_err();
        assert!(matches!(err, Error::ManifestInvalid { .. }), "{err:?}");
    }

    /// 加载器版本号会拼进安装器的下载地址、缓存文件名与版本 id：带分隔符、`..` 或盘符的取值在读清单时就
    /// 拒掉，预览与导入都报清单不合法，不等到安装时才出问题。
    #[test]
    fn loader_versions_that_are_not_a_single_path_segment_are_rejected() {
        for version in [r"47.2.0\..\..\x", "47.2.0/../x", "..", "C:47", "47.2.0."] {
            let err = PackManifest::parse_modrinth(&index(
                serde_json::json!([]),
                serde_json::json!({"minecraft": "1.20.1", "forge": version}),
            ))
            .unwrap_err();
            assert!(
                matches!(
                    &err,
                    Error::ManifestInvalid { document, reason }
                        if *document == MODRINTH_DOCUMENT
                            && reason.contains("dependencies.forge")
                            && reason.contains(version)
                ),
                "{version}：{err:?}"
            );

            let err = PackManifest::parse_curseforge(&curseforge(
                serde_json::json!([{"id": format!("forge-{version}"), "primary": true}]),
                serde_json::json!([]),
            ))
            .unwrap_err();
            assert!(
                matches!(
                    &err,
                    Error::ManifestInvalid { document, reason }
                        if *document == CURSEFORGE_DOCUMENT && reason.contains(version)
                ),
                "{version}：{err:?}"
            );
        }
    }

    #[test]
    fn modrinth_rejects_format_game_and_missing_minecraft() {
        let mut bad_format: serde_json::Value = serde_json::from_slice(&index(
            serde_json::json!([]),
            serde_json::json!({"minecraft": "1.21.1"}),
        ))
        .unwrap();
        bad_format["formatVersion"] = 2.into();
        let err =
            PackManifest::parse_modrinth(&serde_json::to_vec(&bad_format).unwrap()).unwrap_err();
        assert!(matches!(&err, Error::ManifestInvalid { reason, .. } if reason.contains('2')));

        let mut bad_game = bad_format.clone();
        bad_game["formatVersion"] = 1.into();
        bad_game["game"] = "terraria".into();
        assert!(PackManifest::parse_modrinth(&serde_json::to_vec(&bad_game).unwrap()).is_err());

        let err =
            PackManifest::parse_modrinth(&index(serde_json::json!([]), serde_json::json!({})))
                .unwrap_err();
        assert!(
            matches!(&err, Error::ManifestInvalid { reason, .. } if reason.contains("minecraft"))
        );

        let err = PackManifest::parse_modrinth(b"{not json").unwrap_err();
        assert!(matches!(
            err,
            Error::ManifestInvalid {
                document: "modrinth.index.json",
                ..
            }
        ));
    }

    #[test]
    fn modrinth_rejects_unsafe_paths_hosts_hashes_and_duplicates() {
        let deps = serde_json::json!({"minecraft": "1.21.1"});
        let traversal = PackManifest::parse_modrinth(&index(
            serde_json::json!([file("mods/../../evil.jar", None, CDN)]),
            deps.clone(),
        ))
        .unwrap_err();
        assert!(matches!(traversal, Error::UnsafePath { .. }));

        let meta = format!("{}/modpack.json", petalfall_instance::PETALFALL_META_DIR);
        let into_meta = PackManifest::parse_modrinth(&index(
            serde_json::json!([file(&meta, None, CDN)]),
            deps.clone(),
        ))
        .unwrap_err();
        assert!(matches!(into_meta, Error::UnsafePath { .. }));

        for url in [
            "http://cdn.modrinth.com/a.jar",
            "https://192.168.1.2/a.jar",
            "https://evil.example.com/a.jar",
            "https://user:pw@cdn.modrinth.com/a.jar",
            "not a url",
        ] {
            let err = PackManifest::parse_modrinth(&index(
                serde_json::json!([file("mods/a.jar", None, url)]),
                deps.clone(),
            ))
            .unwrap_err();
            assert!(
                matches!(err, Error::ManifestInvalid { .. }),
                "{url}: {err:?}"
            );
        }
        assert!(
            PackManifest::parse_modrinth(&index(
                serde_json::json!([file(
                    "mods/a.jar",
                    None,
                    "https://edge.forgecdn.net/files/1/2/a.jar"
                )]),
                deps.clone(),
            ))
            .is_ok()
        );

        let mut bad_hash = file("mods/a.jar", None, CDN);
        bad_hash["hashes"]["sha1"] = "abc".into();
        assert!(matches!(
            PackManifest::parse_modrinth(&index(serde_json::json!([bad_hash]), deps.clone())),
            Err(Error::ManifestInvalid { .. })
        ));

        let duplicate = PackManifest::parse_modrinth(&index(
            serde_json::json!([file("mods/A.jar", None, CDN), file("mods/a.jar", None, CDN)]),
            deps,
        ))
        .unwrap_err();
        assert!(matches!(duplicate, Error::DuplicatePath { path } if path == "mods/a.jar"));
    }

    /// 游戏版本号会拼成 `versions/<版本号>/<版本号>.json` 去读、去装：写成网络路径（`\\主机\共享\x`）时
    /// Windows 上整条路径会被它替换，读一下就连出去了；带 `..` 的走出游戏目录。读清单时就拒掉。带空格的
    /// 版本号是真有的（1.14 的几个预发布版、愚人节版本），照常放行。多段的相对路径不带 `..` 也不行：要的是
    /// 单个路径段。
    #[test]
    fn game_versions_that_are_not_a_single_path_segment_are_rejected() {
        for version in [
            r"\\attacker.example\share\x",
            "//attacker.example/share/x",
            r"1.20.1\..\..\x",
            "../../x",
            "1.20.1/x",
            "..",
            "C:1.20.1",
            "1.20.1.",
        ] {
            let err = PackManifest::parse_modrinth(&index(
                serde_json::json!([]),
                serde_json::json!({"minecraft": version}),
            ))
            .unwrap_err();
            assert!(
                matches!(
                    &err,
                    Error::ManifestInvalid { document, reason }
                        if *document == MODRINTH_DOCUMENT
                            && reason.contains("dependencies.minecraft")
                            && reason.contains(version)
                ),
                "{version}：{err:?}"
            );

            let mut doc: serde_json::Value =
                serde_json::from_slice(&curseforge(serde_json::json!([]), serde_json::json!([])))
                    .unwrap();
            doc["minecraft"]["version"] = version.into();
            let err =
                PackManifest::parse_curseforge(&serde_json::to_vec(&doc).unwrap()).unwrap_err();
            assert!(
                matches!(
                    &err,
                    Error::ManifestInvalid { document, reason }
                        if *document == CURSEFORGE_DOCUMENT
                            && reason.contains("minecraft.version")
                            && reason.contains(version)
                ),
                "{version}：{err:?}"
            );
        }

        let pack = PackManifest::parse_modrinth(&index(
            serde_json::json!([]),
            serde_json::json!({"minecraft": " 3D Shareware v1.34 "}),
        ))
        .unwrap();
        assert_eq!(pack.minecraft, "3D Shareware v1.34");
        let pack = PackManifest::parse_modrinth(&index(
            serde_json::json!([]),
            serde_json::json!({"minecraft": "1.14.2 Pre-Release 4"}),
        ))
        .unwrap();
        assert_eq!(pack.minecraft, "1.14.2 Pre-Release 4");
    }

    fn curseforge(loaders: serde_json::Value, files: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "minecraft": {"version": "1.20.1", "modLoaders": loaders},
            "manifestType": "minecraftModpack", "manifestVersion": 1,
            "name": "Pack", "version": "2.0", "author": "someone", "files": files,
            "overrides": "overrides"
        }))
        .unwrap()
    }

    #[test]
    fn curseforge_loader_ids_parse_and_primary_wins() {
        for (id, kind, version) in [
            ("forge-47.2.0", PackLoaderKind::Forge, "47.2.0"),
            ("neoforge-21.1.42", PackLoaderKind::NeoForge, "21.1.42"),
            ("fabric-0.15.11", PackLoaderKind::Fabric, "0.15.11"),
            (
                "quilt-0.26.0-beta.1",
                PackLoaderKind::Quilt,
                "0.26.0-beta.1",
            ),
        ] {
            let pack = PackManifest::parse_curseforge(&curseforge(
                serde_json::json!([{"id": id, "primary": true}]),
                serde_json::json!([]),
            ))
            .unwrap();
            assert_eq!(
                pack.loader.unwrap(),
                PackLoader {
                    kind,
                    version: version.into()
                }
            );
        }
        let pack = PackManifest::parse_curseforge(&curseforge(
            serde_json::json!([{"id": "forge-1", "primary": false}, {"id": "neoforge-2", "primary": true}]),
            serde_json::json!([]),
        ))
        .unwrap();
        assert_eq!(pack.loader.unwrap().kind, PackLoaderKind::NeoForge);
        for bad in ["rift-1.0", "forge", "forge-"] {
            let err = PackManifest::parse_curseforge(&curseforge(
                serde_json::json!([{"id": bad, "primary": true}]),
                serde_json::json!([]),
            ))
            .unwrap_err();
            assert!(matches!(err, Error::ManifestInvalid { .. }), "{bad}");
        }
        let vanilla = PackManifest::parse_curseforge(&curseforge(
            serde_json::json!([]),
            serde_json::json!([]),
        ))
        .unwrap();
        assert_eq!(vanilla.loader, None);
    }

    #[test]
    fn curseforge_drops_unrequired_and_duplicate_files() {
        let pack = PackManifest::parse_curseforge(&curseforge(
            serde_json::json!([{"id": "forge-47.2.0", "primary": true}]),
            serde_json::json!([
                {"projectID": 1, "fileID": 10, "required": true},
                {"projectID": 2, "fileID": 20, "required": false},
                {"projectID": 1, "fileID": 10, "required": true},
                {"projectID": 3, "fileID": 30}
            ]),
        ))
        .unwrap();
        assert_eq!(
            pack.remote,
            RemoteFiles::CurseForge(vec![
                CurseForgeFileRef {
                    project_id: 1,
                    file_id: 10
                },
                CurseForgeFileRef {
                    project_id: 3,
                    file_id: 30
                },
            ])
        );
        assert_eq!(pack.remote.len(), 2);
    }

    #[test]
    fn curseforge_rejects_wrong_type_and_unsafe_overrides_dir() {
        let mut doc: serde_json::Value =
            serde_json::from_slice(&curseforge(serde_json::json!([]), serde_json::json!([])))
                .unwrap();
        doc["manifestType"] = "minecraftServer".into();
        assert!(matches!(
            PackManifest::parse_curseforge(&serde_json::to_vec(&doc).unwrap()),
            Err(Error::ManifestInvalid { .. })
        ));
        doc["manifestType"] = "minecraftModpack".into();
        doc["overrides"] = "../outside".into();
        assert!(matches!(
            PackManifest::parse_curseforge(&serde_json::to_vec(&doc).unwrap()),
            Err(Error::UnsafePath { .. })
        ));
        doc["overrides"] = "custom-overrides".into();
        let pack = PackManifest::parse_curseforge(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(pack.override_layers, vec!["custom-overrides/"]);
    }
}
