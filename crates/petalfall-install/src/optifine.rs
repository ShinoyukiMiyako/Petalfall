//! OptiFine：版本列表与文件取自 BMCLAPI，单独安装时照它自带安装器的做法生成库文件、给出版本 JSON。
//!
//! OptiFine 官网没有可直接引用的文件地址，BMCLAPI 收录了全部版本：列表在 `/optifine/versionList`，文件在
//! `/maven/com/optifine/<游戏版本>/<文件名>`。那一跳的 302 带着 `x-bmclapi-hash` 头，给出文件的 sha1（较早
//! 上传的给 md5），下载时据此校验。下载源设置管不到这里：其他下载源都没有这些文件。
//!
//! 单独安装照 jar 里安装器（`optifine.Installer`）的做法：
//! - 用实例的游戏本体 jar 跑 jar 里的 `optifine.Patcher`，生成 `optifine:OptiFine:<mc>_<版本>` 这个库；
//! - jar 里带 `launchwrapper-of.txt` 的，把同在 jar 里的 `launchwrapper-of-<v>.jar` 解成
//!   `optifine:launchwrapper-of:<v>`；不带的（1.7.10 及更早）改用 Mojang 库服务器上的 `net.minecraft:launchwrapper:1.12`；
//! - 版本 JSON 继承原版，主类换成 `net.minecraft.launchwrapper.Launch`，游戏参数末尾加上
//!   `--tweakClass optifine.OptiFineTweaker`，库清单依次是 OptiFine 与 launchwrapper。
//!
//! 与 Forge 一起安装时 Forge 从 mods 目录加载它（旧版认清单里的 `TweakClass`，1.14 起认 jar 里登记的
//! `ITransformationService`），原样放进 mods 即可，不跑补丁程序。26.3 起支持的加载器换成了 NeoForge，同样放进 mods。

use std::cmp::Ordering;
use std::io::Read;
use std::path::{Path, PathBuf};

use petalfall_base::PathLocks;
use petalfall_base::retry::retry_async;
use petalfall_download::DownloadTask;
use petalfall_version::{
    Argument, Arguments, Artifact, Library, LibraryDownloads, LoaderKind, VersionJson,
};
use serde::{Deserialize, Serialize};

use crate::context::{InstallContext, InstallPhase};
use crate::error::{Error, Result, io_err, zip_err};
use crate::forge::{
    OutputCapture, processor_command, read_zip_entry_async, wait_or_kill, write_library,
};
use crate::forge_versions::compare_versions;
use crate::layout::coordinate_path;
use crate::net;
use crate::process_tree::ProcessTree;

/// 版本列表在 BMCLAPI 上的路径。
const LIST_PATH: &str = "/optifine/versionList";

/// 正式版的 `type`。预览版的 `type` 是 `HD_U_<下一版>`，文件名以 `preview_` 开头，不提供。
const RELEASE_TYPE: &str = "HD_U";

/// BMCLAPI 在下载地址第一跳的 302 上给出文件哈希的头。
const HASH_HEADER: &str = "x-bmclapi-hash";

const PATCHER_MAIN_CLASS: &str = "optifine.Patcher";
const LAUNCH_MAIN_CLASS: &str = "net.minecraft.launchwrapper.Launch";
const TWEAK_CLASS: &str = "optifine.OptiFineTweaker";

/// jar 里没有 launchwrapper-of 时安装器写进版本 JSON 的库。安装器只写了坐标，这里按 Mojang 库服务器上那份补全
/// 地址与校验值，补全实例文件时与其他库一样下载、校验。
const LEGACY_LAUNCHWRAPPER: &str = "net.minecraft:launchwrapper:1.12";
const LEGACY_LAUNCHWRAPPER_URL: &str =
    "https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar";
const LEGACY_LAUNCHWRAPPER_SHA1: &str = "111e7bea9c968cdb3d06ef4632bf7ff0824d0f36";
const LEGACY_LAUNCHWRAPPER_SIZE: u64 = 32999;

/// 安装器读版本号的类，按它查找的先后：第一个存在的类里第一处 `OptiFine_` 开头的字符串就是版本。
const VERSION_CLASSES: [&str; 4] = [
    "net/optifine/Config.class",
    "notch/net/optifine/Config.class",
    "Config.class",
    "VersionThread.class",
];

/// 补丁程序的产物在共用的库目录里：两个实例同时装同一版时，排队生成，后来的直接用先生成的那份。补丁程序写 zip
/// 不固定条目时间，两次生成的字节不同，后一份盖掉前一份会让先装好的实例的校验值对不上。
static PATCH_OUTPUTS: PathLocks = PathLocks::new();

/// BMCLAPI 收录的一个 OptiFine 正式版。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptiFineBuild {
    /// 适用的游戏版本 id。BMCLAPI 把 1.8、1.9 写成 1.8.0、1.9.0，这里已换回版本清单里的写法。
    pub mc_version: String,
    /// 版本号，如 `HD_U_I6`。
    pub edition: String,
    /// BMCLAPI 上的游戏版本写法，拼下载地址用。
    pub remote_mc: String,
    /// BMCLAPI 给出的文件名，如 `OptiFine_1.20.1_HD_U_I6.jar`。与 Forge、NeoForge 一起安装时 mods 里就叫这个名字。
    pub file_name: String,
    /// 列表里的 `forge` 一项；NeoForge 的要求也写在这一项里。
    pub forge: LoaderRequirement,
}

impl OptiFineBuild {
    /// 文件的下载地址。
    pub fn download_url(&self, base: &str) -> String {
        format!(
            "{base}/maven/com/optifine/{}/{}",
            self.remote_mc, self.file_name
        )
    }
}

/// OptiFine 声明的加载器要求（列表里的 `forge` 一项）。一版只写一种加载器，写着 Forge 的不能与 NeoForge 一起安装，
/// 反过来也一样。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LoaderRequirement {
    /// 不支持任何加载器：写着 `Forge N/A`、写法认不出，或没有这一项。
    Unsupported,
    /// 需要构建号不低于它的 Forge（1.12.2 及更早写作 `Forge #2847`，构建号是 Forge 版本号的第四段）。
    Build(u32),
    /// 需要不低于这个版本的 Forge（1.14.4 起写作 `Forge 47.2.18`）。
    Version(String),
    /// 需要构建号不低于它的 NeoForge（26.3 起写作 `NeoForge #119`，构建号是 NeoForge 版本号的第四段）。
    NeoForgeBuild(u32),
}

/// 一版 OptiFine 与一个加载器版本合不合得来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoaderFit {
    Fits,
    /// 要求的加载器版本比所选的新。
    NeedsNewer,
    /// 这一版不支持所选的加载器。
    Unsupported,
}

impl LoaderRequirement {
    /// 对 `loader` 的 `loader_version` 这一版的结论。`loader_version` 是加载器自己的版本号，旧版 Forge 带 `-1.7.10`、
    /// NeoForge 测试版带 `-beta` 这类后缀。
    pub fn fit(&self, loader: LoaderKind, loader_version: &str) -> LoaderFit {
        let core = loader_version.split('-').next().unwrap_or(loader_version);
        let fits = match (self, loader) {
            (LoaderRequirement::Build(required), LoaderKind::Forge)
            | (LoaderRequirement::NeoForgeBuild(required), LoaderKind::NeoForge) => {
                match core.split('.').nth(3).and_then(|b| b.parse::<u32>().ok()) {
                    Some(build) => build >= *required,
                    // 写构建号的是 1.12.2 及更早的 Forge 与 26.1 起的 NeoForge，版本号都有四段；读不出就说不准，不放行。
                    None => return LoaderFit::Unsupported,
                }
            }
            (LoaderRequirement::Version(required), LoaderKind::Forge) => {
                compare_versions(core, required) != Ordering::Less
            }
            _ => return LoaderFit::Unsupported,
        };
        if fits {
            LoaderFit::Fits
        } else {
            LoaderFit::NeedsNewer
        }
    }
}

/// jar 里读出的版本：`OptiFine_1.20.1_HD_U_I6` 拆成游戏版本与版本号，拆法与安装器相同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarVersion {
    /// jar 自己写的游戏版本，如 `1.8`（BMCLAPI 写作 1.8.0）。库坐标照它拼。
    pub mc: String,
    pub edition: String,
}

impl JarVersion {
    fn parse(raw: &str) -> Option<Self> {
        let tokens: Vec<&str> = raw.split('_').filter(|t| !t.is_empty()).collect();
        match tokens.as_slice() {
            ["OptiFine", mc, edition @ ..] if !edition.is_empty() => Some(Self {
                mc: (*mc).to_owned(),
                edition: edition.join("_"),
            }),
            _ => None,
        }
    }

    /// 库坐标里的版本：`<mc>_<版本号>`。
    pub fn library_version(&self) -> String {
        format!("{}_{}", self.mc, self.edition)
    }

    fn matches(&self, build: &OptiFineBuild) -> bool {
        game_version(&self.mc) == build.mc_version && self.edition == build.edition
    }
}

/// BMCLAPI 列表里的一项。
#[derive(Deserialize)]
struct RawBuild {
    mcversion: String,
    #[serde(rename = "type")]
    kind: String,
    patch: String,
    filename: String,
    #[serde(default)]
    forge: Option<String>,
}

/// 解析 BMCLAPI 的版本列表，只留正式版，同一游戏版本里新的在前。字段拼不出约定文件名、或含路径以外字符的项
/// 记日志后跳过：这些值要拼进下载地址与 mods 里的文件名。
pub fn parse_builds(bytes: &[u8]) -> Result<Vec<OptiFineBuild>> {
    let raw: Vec<RawBuild> = net::parse_json(bytes, "OptiFine 版本列表")?;
    let mut builds: Vec<OptiFineBuild> = raw.into_iter().filter_map(release_build).collect();
    builds.sort_by(|a, b| patch_order(&b.edition, &a.edition));
    Ok(builds)
}

fn release_build(raw: RawBuild) -> Option<OptiFineBuild> {
    if raw.kind != RELEASE_TYPE || raw.filename.starts_with("preview_") {
        return None;
    }
    let plain = |value: &str| {
        !value.is_empty()
            && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
            && petalfall_version::check_path_segment(value).is_ok()
    };
    let expected = format!("OptiFine_{}_{}_{}.jar", raw.mcversion, raw.kind, raw.patch);
    if !plain(&raw.mcversion) || !plain(&raw.patch) || raw.filename != expected {
        tracing::warn!(
            mc = raw.mcversion,
            patch = raw.patch,
            file = raw.filename,
            "OptiFine 列表里的一项字段不合约定，已跳过"
        );
        return None;
    }
    Some(OptiFineBuild {
        mc_version: game_version(&raw.mcversion),
        edition: format!("{}_{}", raw.kind, raw.patch),
        remote_mc: raw.mcversion,
        file_name: raw.filename,
        forge: loader_requirement(raw.forge.as_deref()),
    })
}

/// 版本号是不是 [`parse_builds`] 会留下的正式版写法（`HD_U_I6`）。预览版（`HD_U_I7_pre1`）与其他写法在列表里找不到，
/// 照它重装只会失败。
pub fn is_release_edition(edition: &str) -> bool {
    edition
        .strip_prefix(RELEASE_TYPE)
        .and_then(|rest| rest.strip_prefix('_'))
        .is_some_and(|patch| {
            !patch.is_empty() && patch.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        })
}

/// BMCLAPI 与 OptiFine 的 `1.8.0`、`1.9.0` 就是版本清单里的 `1.8`、`1.9`；版本清单里没有以 `.0` 结尾的三段版本号。
fn game_version(raw: &str) -> String {
    match raw.strip_suffix(".0") {
        Some(short) if short.split('.').count() == 2 => short.to_owned(),
        _ => raw.to_owned(),
    }
}

fn loader_requirement(raw: Option<&str>) -> LoaderRequirement {
    if let Some(build) = raw.and_then(|value| value.strip_prefix("NeoForge #")) {
        return build.parse::<u32>().map_or(
            LoaderRequirement::Unsupported,
            LoaderRequirement::NeoForgeBuild,
        );
    }
    let Some(rest) = raw.and_then(|value| value.strip_prefix("Forge ")) else {
        return LoaderRequirement::Unsupported;
    };
    let digits_and_dots =
        |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.');
    match rest.strip_prefix('#') {
        Some(build) => match build.parse::<u32>() {
            Ok(build) => LoaderRequirement::Build(build),
            // 也有写成 `Forge #39.1.0` 的，`#` 后面是版本号。
            Err(_) if digits_and_dots(build) => LoaderRequirement::Version(build.to_owned()),
            Err(_) => LoaderRequirement::Unsupported,
        },
        None if digits_and_dots(rest) => LoaderRequirement::Version(rest.to_owned()),
        // `N/A` 与其他写法都当不支持。
        None => LoaderRequirement::Unsupported,
    }
}

/// 同一游戏版本里补丁号的先后：`HD_U_I6` 取末段 `I6`，先比字母再比数字。
fn patch_order(a: &str, b: &str) -> Ordering {
    fn key(edition: &str) -> (String, u32) {
        let patch = edition.rsplit('_').next().unwrap_or(edition);
        let split = patch
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(patch.len());
        let (letters, number) = patch.split_at(split);
        (letters.to_owned(), number.parse().unwrap_or(0))
    }
    key(a).cmp(&key(b))
}

/// 某游戏版本的 OptiFine 正式版，新的在前。
pub fn builds_for<'b>(builds: &'b [OptiFineBuild], mc_version: &str) -> Vec<&'b OptiFineBuild> {
    builds
        .iter()
        .filter(|b| b.mc_version == mc_version)
        .collect()
}

/// BMCLAPI 给出的文件哈希。
#[derive(Debug, Clone, PartialEq, Eq)]
enum FileHash {
    Sha1(String),
    Md5(String),
}

fn parse_hash(value: &str) -> Option<FileHash> {
    let value = value.trim();
    if !value.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match value.len() {
        40 => Some(FileHash::Sha1(value.to_ascii_lowercase())),
        32 => Some(FileHash::Md5(value.to_ascii_lowercase())),
        _ => None,
    }
}

/// 取版本列表、下载文件与单独安装。
pub struct OptiFineInstaller<'a> {
    cx: InstallContext<'a>,
    /// 不跟随跳转的客户端：哈希在第一跳的 302 上，跟随跳转后就看不到了。
    manual: &'a reqwest::Client,
    base: String,
}

impl<'a> OptiFineInstaller<'a> {
    pub fn new(cx: InstallContext<'a>, manual: &'a reqwest::Client) -> Self {
        Self {
            cx,
            manual,
            base: petalfall_base::mirror::BMCL_BASE.to_owned(),
        }
    }

    /// 换成别的 BMCLAPI 地址（测试指向本地 mock）。
    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    /// 全部游戏版本的 OptiFine 正式版。
    pub async fn fetch_builds(&self) -> Result<Vec<OptiFineBuild>> {
        net::get_decoded_from(
            self.cx.client,
            None,
            &format!("{}{LIST_PATH}", self.base),
            self.cx.policy,
            self.cx.cancel,
            "OptiFine 版本列表",
            |bytes| parse_builds(&bytes),
        )
        .await
    }

    /// 列表里 `mc_version` 的 `edition` 这一版；没有时报 [`Error::OptiFineBuildNotFound`]。
    pub async fn find_build(&self, mc_version: &str, edition: &str) -> Result<OptiFineBuild> {
        self.fetch_builds()
            .await?
            .into_iter()
            .find(|b| b.mc_version == mc_version && b.edition == edition)
            .ok_or_else(|| Error::OptiFineBuildNotFound {
                mc_version: mc_version.to_owned(),
                edition: edition.to_owned(),
            })
    }

    /// 把 `build` 下载到 `dest`：按 BMCLAPI 给的哈希校验，再核对 jar 里写的版本。核对不过时删掉文件（放在 mods 里的会被
    /// 加载器加载），报 [`Error::OptiFineJarMismatch`]。不报步骤：单独安装时它是「下载」一步里的一路，与 Forge、NeoForge
    /// 一起安装时由调用方报 [`InstallPhase::OptiFineDownload`]。
    pub async fn download(&self, build: &OptiFineBuild, dest: &Path) -> Result<JarVersion> {
        let url = build.download_url(&self.base);
        let mut task = DownloadTask::new(url.as_str(), dest.to_path_buf());
        match self.file_hash(&url).await? {
            Some(FileHash::Sha1(sha1)) => task = task.with_sha1(sha1),
            Some(FileHash::Md5(md5)) => task = task.with_md5(md5),
            None => {
                tracing::warn!(
                    url,
                    "BMCLAPI 未给出 OptiFine 文件的哈希，只核对文件里的版本"
                )
            }
        }
        self.cx.run_batch(vec![task], "OptiFine", None).await?;
        let failure = match jar_version(dest).await {
            Ok(Some(version)) if version.matches(build) => return Ok(version),
            Ok(found) => Error::OptiFineJarMismatch {
                path: dest.to_path_buf(),
                expected: format!("OptiFine_{}_{}", build.mc_version, build.edition),
                found: found.map(|v| format!("OptiFine_{}", v.library_version())),
            },
            Err(err) => err,
        };
        if let Err(err) = tokio::fs::remove_file(dest).await {
            tracing::warn!(path = %dest.display(), %err, "删除核对不过的 OptiFine 文件失败");
        }
        Err(failure)
    }

    /// 下载地址第一跳 302 上的文件哈希；头不在或认不出时为 `None`。
    async fn file_hash(&self, url: &str) -> Result<Option<FileHash>> {
        let request = || async {
            let response = self
                .manual
                .head(url)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|source| Error::Http {
                    url: url.to_owned(),
                    source,
                })?;
            Ok::<_, Error>(
                response
                    .headers()
                    .get(HASH_HEADER)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
            )
        };
        let header = match self.cx.cancel {
            Some(token) => token
                .run_until_cancelled(retry_async(self.cx.policy, request))
                .await
                .ok_or(petalfall_download::Error::Cancelled)??,
            None => retry_async(self.cx.policy, request).await?,
        };
        let hash = header.as_deref().and_then(parse_hash);
        if hash.is_none() && header.is_some() {
            tracing::warn!(url, header, "BMCLAPI 给出的 OptiFine 文件哈希无法识别");
        }
        Ok(hash)
    }

    /// 单独安装：用 `client_jar`（实例的游戏本体）跑 OptiFine 自带的补丁程序、解出 launchwrapper，交回要叠在
    /// `vanilla` 上的版本 JSON。`optifine_jar` 是 [`download`](Self::download) 下好、读出 `version` 的那个文件。
    pub async fn install_standalone(
        &self,
        java: &Path,
        vanilla: &VersionJson,
        client_jar: &Path,
        optifine_jar: &Path,
        version: &JarVersion,
    ) -> Result<VersionJson> {
        self.cx.enter(InstallPhase::OptiFinePatch);
        let optifine = self
            .patched_library(java, client_jar, optifine_jar, version)
            .await?;
        let launchwrapper = self.launchwrapper(optifine_jar).await?;
        Ok(profile(vanilla, version, vec![optifine, launchwrapper]))
    }

    /// 补丁程序生成的库。库目录里已有同一版、读得出版本的那份时直接用，不再生成（见 [`PATCH_OUTPUTS`]）。
    async fn patched_library(
        &self,
        java: &Path,
        client_jar: &Path,
        optifine_jar: &Path,
        version: &JarVersion,
    ) -> Result<Library> {
        let name = format!("optifine:OptiFine:{}", version.library_version());
        let relative = coordinate_path(&name)?;
        let dest = self.cx.layout.library_path(&relative);
        let slot = PATCH_OUTPUTS.slot(&dest);
        let _held = slot.lock().await;
        if !self.reusable(&dest, version).await? {
            self.run_patcher(java, client_jar, optifine_jar, &dest, version)
                .await?;
        }
        bundled_library(name, relative, &dest).await
    }

    /// 库目录里已有的那份能不能直接用：在、是读得出的 jar、写的就是这一版。读不出的（上次写到一半、被改过）重新生成。
    async fn reusable(&self, dest: &Path, version: &JarVersion) -> Result<bool> {
        match tokio::fs::metadata(dest).await {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Ok(false),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(io_err(dest, source)),
        }
        match jar_version(dest).await {
            Ok(found) => Ok(found.as_ref() == Some(version)),
            Err(Error::Zip { .. }) => {
                tracing::warn!(path = %dest.display(), "库目录里的 OptiFine 无法读取，重新生成");
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    /// 跑 `java -cp <optifine.jar> optifine.Patcher <游戏本体> <optifine.jar> <产物>`，产物先写到旁边的临时文件，读得出
    /// 这一版才换到 `dest`。
    async fn run_patcher(
        &self,
        java: &Path,
        client_jar: &Path,
        optifine_jar: &Path,
        dest: &Path,
        version: &JarVersion,
    ) -> Result<()> {
        let parent = dest.parent().expect("库文件的落点在 libraries 目录下");
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|source| io_err(parent, source))?;
        let file_name = dest
            .file_name()
            .expect("库文件的落点带文件名")
            .to_string_lossy();
        let temp = parent.join(format!("{file_name}.{:016x}.tmp", fastrand::u64(..)));
        let outcome = self
            .patch_to(java, client_jar, optifine_jar, &temp, version)
            .await;
        let outcome = match outcome {
            Ok(()) => tokio::fs::rename(&temp, dest)
                .await
                .map_err(|source| io_err(dest, source)),
            Err(err) => Err(err),
        };
        if outcome.is_err() {
            match tokio::fs::remove_file(&temp).await {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    tracing::warn!(path = %temp.display(), %err, "删除补丁程序的临时产物失败")
                }
            }
        }
        outcome
    }

    async fn patch_to(
        &self,
        java: &Path,
        client_jar: &Path,
        optifine_jar: &Path,
        out: &Path,
        version: &JarVersion,
    ) -> Result<()> {
        let launch_error = |source| Error::JavaLaunch {
            path: java.to_path_buf(),
            source,
        };
        let mut command = processor_command(java);
        command
            .arg("-cp")
            .arg(optifine_jar)
            .arg(PATCHER_MAIN_CLASS)
            .arg(client_jar)
            .arg(optifine_jar)
            .arg(out);
        let mut child = command.spawn().map_err(launch_error)?;
        // 放不进去只是退回到只结束补丁程序本身，不值得因此让安装失败
        let _tree = ProcessTree::adopt(&child)
            .inspect_err(|err| tracing::warn!(%err, "OptiFine 补丁程序的进程树没能接管"))
            .ok();
        let capture = OutputCapture::start(&mut child);
        let status = match wait_or_kill(&mut child, self.cx.cancel).await {
            Ok(Some(status)) => status,
            Ok(None) => {
                capture.abandon();
                tracing::info!("安装被取消，OptiFine 补丁程序已结束");
                return Err(petalfall_download::Error::Cancelled.into());
            }
            Err(source) => {
                capture.abandon();
                return Err(launch_error(source));
            }
        };
        let output = capture.finish().await;
        if !status.success() {
            tracing::warn!(status = ?status.code(), %output, "OptiFine 补丁程序执行失败");
            return Err(Error::OptiFinePatchFailed {
                status: status.code(),
                output,
            });
        }
        tracing::debug!(
            lines = output.lines.len() + output.dropped,
            "OptiFine 补丁程序执行完成"
        );
        match jar_version(out).await? {
            Some(found) if &found == version => Ok(()),
            found => Err(Error::OptiFineJarMismatch {
                path: out.to_path_buf(),
                expected: format!("OptiFine_{}", version.library_version()),
                found: found.map(|v| format!("OptiFine_{}", v.library_version())),
            }),
        }
    }

    /// launchwrapper：jar 里写着 launchwrapper-of 版本号的解出那一版，没写的用 Mojang 的 1.12。
    async fn launchwrapper(&self, optifine_jar: &Path) -> Result<Library> {
        let declared = match read_zip_entry_async(optifine_jar, "launchwrapper-of.txt").await {
            Ok(bytes) => bytes,
            Err(Error::InstallerEntryMissing { .. }) => return Ok(legacy_launchwrapper()),
            Err(err) => return Err(err),
        };
        let version = String::from_utf8_lossy(&declared).trim().to_owned();
        // 安装器同样只认数字与点，这个值要拼进库坐标与 jar 里的条目名。
        if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err(Error::UnsupportedInstallProfile {
                reason: format!("OptiFine 的 launchwrapper-of.txt 内容无效：{version}"),
            });
        }
        let name = format!("optifine:launchwrapper-of:{version}");
        let relative = coordinate_path(&name)?;
        let dest = self.cx.layout.library_path(&relative);
        let bytes =
            read_zip_entry_async(optifine_jar, &format!("launchwrapper-of-{version}.jar")).await?;
        write_library(&dest, &bytes).await?;
        bundled_library(name, relative, &dest).await
    }
}

/// 只在本地生成、没有下载地址的库：地址留空，补全实例文件时按大小与 sha1 核对，缺了只能重装（与加载器安装器自带的库同一约定）。
async fn bundled_library(name: String, relative: String, path: &Path) -> Result<Library> {
    let size = tokio::fs::metadata(path)
        .await
        .map_err(|source| io_err(path, source))?
        .len();
    let sha1 = petalfall_base::fs::sha1_hex(path).await?;
    Ok(Library {
        name,
        downloads: Some(LibraryDownloads {
            artifact: Some(Artifact {
                path: Some(relative),
                sha1,
                size,
                url: String::new(),
            }),
            classifiers: None,
        }),
        ..Library::default()
    })
}

fn legacy_launchwrapper() -> Library {
    Library {
        name: LEGACY_LAUNCHWRAPPER.to_owned(),
        downloads: Some(LibraryDownloads {
            artifact: Some(Artifact {
                path: Some("net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar".to_owned()),
                sha1: LEGACY_LAUNCHWRAPPER_SHA1.to_owned(),
                size: LEGACY_LAUNCHWRAPPER_SIZE,
                url: LEGACY_LAUNCHWRAPPER_URL.to_owned(),
            }),
            classifiers: None,
        }),
        ..Library::default()
    }
}

/// 叠在 `vanilla` 上的版本 JSON，与安装器写的同样：主类换成 launchwrapper，游戏参数末尾加 tweaker。原版用旧式参数串的
/// 整串照抄再接上（合并时子版本的参数串整个替换父版本的），新式参数只写追加的两项（合并时接在父版本之后）。
fn profile(vanilla: &VersionJson, version: &JarVersion, libraries: Vec<Library>) -> VersionJson {
    let tweak = ["--tweakClass", TWEAK_CLASS];
    let (minecraft_arguments, arguments) = match &vanilla.minecraft_arguments {
        Some(base) => (Some(format!("{base} {}", tweak.join(" "))), None),
        None => (
            None,
            Some(Arguments {
                game: tweak.map(|arg| Argument::Plain(arg.to_owned())).to_vec(),
                jvm: Vec::new(),
            }),
        ),
    };
    VersionJson {
        id: format!("{}-OptiFine_{}", vanilla.id, version.edition),
        inherits_from: Some(vanilla.id.clone()),
        main_class: Some(LAUNCH_MAIN_CLASS.to_owned()),
        minecraft_arguments,
        arguments,
        asset_index: None,
        assets: None,
        libraries,
        downloads: None,
        java_version: None,
        logging: None,
        release_type: vanilla.release_type.clone(),
        release_time: vanilla.release_time.clone(),
        time: vanilla.time.clone(),
        minimum_launcher_version: None,
        compliance_level: None,
        client_version: None,
    }
}

/// 读 jar 里写的版本，读法与安装器相同；类都不在或类里没有版本字符串时为 `None`。
pub async fn jar_version(jar: &Path) -> Result<Option<JarVersion>> {
    let jar = jar.to_path_buf();
    tokio::task::spawn_blocking(move || read_jar_version(&jar))
        .await
        .map_err(|join| {
            io_err(
                PathBuf::from("<zip>"),
                std::io::Error::other(join.to_string()),
            )
        })?
}

fn read_jar_version(jar: &Path) -> Result<Option<JarVersion>> {
    let file = std::fs::File::open(jar).map_err(|source| io_err(jar, source))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|source| zip_err(jar, source))?;
    for class in VERSION_CLASSES {
        let mut entry = match archive.by_name(class) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => continue,
            Err(source) => return Err(zip_err(jar, source)),
        };
        // 不按声明的大小预分配，理由同 forge.rs 的 read_zip_entry。
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|source| io_err(jar, source))?;
        return Ok(version_in_class(&bytes).and_then(|raw| JarVersion::parse(&raw)));
    }
    Ok(None)
}

/// 类文件里第一处 `OptiFine_`，向后取到第一个不在空格到 `z` 之间的字节为止（常量池里字符串后面紧跟下一项的标记字节）。
fn version_in_class(bytes: &[u8]) -> Option<String> {
    const PREFIX: &[u8] = b"OptiFine_";
    let start = bytes.windows(PREFIX.len()).position(|w| w == PREFIX)?;
    let end = bytes[start..]
        .iter()
        .position(|b| !(32..=122).contains(b))
        .map_or(bytes.len(), |offset| start + offset);
    Some(String::from_utf8_lossy(&bytes[start..end]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_keeps_releases_only_and_maps_short_game_versions() {
        let json = br#"[
            {"mcversion":"1.20.1","type":"HD_U","patch":"I5","filename":"OptiFine_1.20.1_HD_U_I5.jar","forge":"Forge 47.0.35"},
            {"mcversion":"1.20.1","type":"HD_U","patch":"I6","filename":"OptiFine_1.20.1_HD_U_I6.jar","forge":"Forge 47.2.18"},
            {"mcversion":"1.20.1","type":"HD_U_I7","patch":"pre1","filename":"preview_OptiFine_1.20.1_HD_U_I7_pre1.jar"},
            {"mcversion":"1.8.0","type":"HD_U","patch":"I7","filename":"OptiFine_1.8.0_HD_U_I7.jar","forge":"Forge #1577"},
            {"mcversion":"1.13.2","type":"HD_U","patch":"G5","filename":"OptiFine_1.13.2_HD_U_G5.jar","forge":"Forge N/A"},
            {"mcversion":"1.18.1","type":"HD_U","patch":"H6","filename":"OptiFine_1.18.1_HD_U_H6.jar","forge":"Forge #39.1.0"},
            {"mcversion":"26.3","type":"HD_U","patch":"K3","filename":"OptiFine_26.3_HD_U_K3.jar","forge":"NeoForge #119"},
            {"mcversion":"1.12.2","type":"HD_U","patch":"G5","filename":"../OptiFine_1.12.2_HD_U_G5.jar"}
        ]"#;
        let builds = parse_builds(json).unwrap();
        let editions: Vec<(&str, &str)> = builds
            .iter()
            .map(|b| (b.mc_version.as_str(), b.edition.as_str()))
            .collect();
        assert_eq!(
            editions,
            [
                ("26.3", "HD_U_K3"),
                ("1.8", "HD_U_I7"),
                ("1.20.1", "HD_U_I6"),
                ("1.20.1", "HD_U_I5"),
                ("1.18.1", "HD_U_H6"),
                ("1.13.2", "HD_U_G5"),
            ]
        );
        let one_eight = &builds[1];
        assert_eq!(one_eight.remote_mc, "1.8.0");
        assert_eq!(
            one_eight.download_url("https://bmcl"),
            "https://bmcl/maven/com/optifine/1.8.0/OptiFine_1.8.0_HD_U_I7.jar"
        );
        assert_eq!(one_eight.forge, LoaderRequirement::Build(1577));
        assert_eq!(builds[0].forge, LoaderRequirement::NeoForgeBuild(119));
        assert_eq!(builds[4].forge, LoaderRequirement::Version("39.1.0".into()));
        assert_eq!(builds[5].forge, LoaderRequirement::Unsupported);
        assert_eq!(
            builds_for(&builds, "1.20.1")
                .iter()
                .map(|b| b.edition.as_str())
                .collect::<Vec<_>>(),
            ["HD_U_I6", "HD_U_I5"]
        );
    }

    #[test]
    fn loader_requirement_compares_build_numbers_and_versions() {
        let forge =
            |required: &LoaderRequirement, version| required.fit(LoaderKind::Forge, version);
        let build = LoaderRequirement::Build(2795);
        assert_eq!(forge(&build, "14.23.5.2847"), LoaderFit::Fits);
        assert_eq!(forge(&build, "14.23.5.2795"), LoaderFit::Fits);
        assert_eq!(forge(&build, "14.23.4.2768"), LoaderFit::NeedsNewer);
        assert_eq!(
            forge(&LoaderRequirement::Build(1614), "10.13.4.1614-1.7.10"),
            LoaderFit::Fits
        );
        let version = LoaderRequirement::Version("47.2.18".into());
        assert_eq!(forge(&version, "47.4.0"), LoaderFit::Fits);
        assert_eq!(forge(&version, "47.2.18"), LoaderFit::Fits);
        assert_eq!(forge(&version, "47.2.0"), LoaderFit::NeedsNewer);
        assert_eq!(
            forge(&LoaderRequirement::Unsupported, "47.4.0"),
            LoaderFit::Unsupported
        );
    }

    /// NeoForge 的要求与版本号第四段比；写着哪种加载器就只与哪种一起安装。
    #[test]
    fn neoforge_requirement_compares_the_fourth_segment_and_never_crosses_loaders() {
        let neoforge = LoaderRequirement::NeoForgeBuild(119);
        for (version, expected) in [
            ("26.3.0.119", LoaderFit::Fits),
            ("26.3.0.120-beta", LoaderFit::Fits),
            ("26.3.0.118", LoaderFit::NeedsNewer),
            // 三段的旧版本号没有构建号可比
            ("21.1.200", LoaderFit::Unsupported),
        ] {
            assert_eq!(
                neoforge.fit(LoaderKind::NeoForge, version),
                expected,
                "{version}"
            );
        }
        assert_eq!(
            neoforge.fit(LoaderKind::Forge, "65.0.0.200"),
            LoaderFit::Unsupported
        );
        assert_eq!(
            LoaderRequirement::Version("47.0.35".into()).fit(LoaderKind::NeoForge, "47.1.106"),
            LoaderFit::Unsupported
        );
        for raw in ["NeoForge #", "NeoForge 26.3.0.119", "NeoForge N/A"] {
            assert_eq!(
                loader_requirement(Some(raw)),
                LoaderRequirement::Unsupported,
                "{raw}"
            );
        }
    }

    #[test]
    fn hash_header_tells_sha1_from_md5() {
        assert_eq!(
            parse_hash("227914AB1037762EAE44A2E66A568B87D7A02365"),
            Some(FileHash::Sha1(
                "227914ab1037762eae44a2e66a568b87d7a02365".into()
            ))
        );
        assert_eq!(
            parse_hash("0765dc1bcbe5baa83f7c261ac2c133ed"),
            Some(FileHash::Md5("0765dc1bcbe5baa83f7c261ac2c133ed".into()))
        );
        assert_eq!(parse_hash("not-a-hash"), None);
    }

    #[test]
    fn version_string_is_cut_like_the_installer() {
        // 常量池：长度前缀、字符串、下一项的标记字节 0x01。
        let mut class = vec![0xCA, 0xFE, 0x00, 0x16];
        class.extend_from_slice(b"OptiFine_1.20.1_HD_U_I6");
        class.extend_from_slice(&[0x01, 0x00, 0x03]);
        let raw = version_in_class(&class).unwrap();
        assert_eq!(raw, "OptiFine_1.20.1_HD_U_I6");
        let parsed = JarVersion::parse(&raw).unwrap();
        assert_eq!(parsed.mc, "1.20.1");
        assert_eq!(parsed.edition, "HD_U_I6");
        assert_eq!(parsed.library_version(), "1.20.1_HD_U_I6");
        assert_eq!(JarVersion::parse("OptiFine_1.20.1"), None);
    }

    fn vanilla(minecraft_arguments: Option<&str>) -> VersionJson {
        VersionJson::from_json_str(
            &serde_json::json!({
                "id": "1.12.2",
                "mainClass": "net.minecraft.client.main.Main",
                "minecraftArguments": minecraft_arguments,
                "type": "release",
            })
            .to_string(),
        )
        .unwrap()
    }

    #[test]
    fn profile_follows_the_installer() {
        let version = JarVersion {
            mc: "1.12.2".into(),
            edition: "HD_U_G5".into(),
        };
        let legacy = profile(
            &vanilla(Some("--username ${auth_player_name}")),
            &version,
            vec![legacy_launchwrapper()],
        );
        assert_eq!(legacy.inherits_from.as_deref(), Some("1.12.2"));
        assert_eq!(legacy.main_class.as_deref(), Some(LAUNCH_MAIN_CLASS));
        assert_eq!(
            legacy.minecraft_arguments.as_deref(),
            Some("--username ${auth_player_name} --tweakClass optifine.OptiFineTweaker")
        );
        assert!(legacy.arguments.is_none());

        let modern = profile(&vanilla(None), &version, Vec::new());
        assert!(modern.minecraft_arguments.is_none());
        assert_eq!(
            modern.arguments.unwrap().game,
            [
                Argument::Plain("--tweakClass".into()),
                Argument::Plain(TWEAK_CLASS.into())
            ]
        );
    }
}
