//! Forge 与 NeoForge 安装（安装器注入式）。
//!
//! 现代 Forge（1.13+）与 NeoForge 走同构逻辑：installer jar 内含 `install_profile.json`（声明
//! 一批处理器 JVM 调用与一张 data 占位符表）加一份 `version.json`（最终版本描述）。安装 =
//! 解出 version.json → 下载 install_profile 与 version 声明的库 → 把 data 表按目标 side
//! 塌缩并解析 `[maven坐标]`/`/jar内路径`/`'字面量'` 三种取值 → 逐个处理器把 `{占位符}` 替换成
//! 实际值后调 java 运行 → 校验各处理器 outputs 的 sha1 → version.json 落盘。旧版 Forge
//! （install_profile 带 `install` 字段而无 processors）则从 zip 解出通用 jar、下完库后把
//! `versionInfo` 落盘，不跑处理器。
//!
//! 版本 JSON 都是最后一步：版本列表只凭它认版本，失败或取消时这个版本就是没装上。
//!
//! 占位符替换、data 塌缩、classpath 组装、Main-Class 解析都抽成纯函数，表驱动单测覆盖；真正的
//! java 子进程执行与库下载是集成层，本模块负责把它们按 install_profile 的语义正确编排。

use std::collections::BTreeMap;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitStatus;

use petalfall_download::{CancellationToken, SourcePlan};
use serde::Deserialize;
use tokio::process::{Child, Command};

use crate::complete;
use crate::context::{InstallContext, InstallPhase};
use crate::error::{
    Error, JavaExecutable, ProcessorOutput, ProcessorOutputMismatch, Result, io_err, zip_err,
};
use crate::layout::checked_segment;
use crate::net;
use crate::plan;
use crate::process_tree::ProcessTree;
use petalfall_version::VersionJson;

/// install_profile.json 模型（现代与 legacy 字段并存，按 `installer 是否含 install/processors` 分流）。
#[derive(Debug, Clone, Deserialize)]
struct InstallProfile {
    /// 现代：待安装版本 id（如 `1.20.1-forge-47.2.0`）。
    #[serde(default)]
    version: Option<String>,
    /// 现代：installer jar 内 version.json 的路径（如 `/version.json`）。
    #[serde(default)]
    json: Option<String>,
    /// 目标 Minecraft 版本号。
    #[serde(default)]
    minecraft: Option<String>,
    /// data 占位符表：键 -> {client, server}。
    #[serde(default)]
    data: BTreeMap<String, SidedData>,
    /// 处理器（JVM 调用）列表。
    #[serde(default)]
    processors: Vec<Processor>,
    /// 运行处理器所需的库（piston 结构）。
    #[serde(default)]
    libraries: Vec<petalfall_version::Library>,
    /// legacy：安装指令块（含通用 jar 坐标与 zip 内路径）。
    #[serde(default)]
    install: Option<LegacyInstall>,
    /// legacy：直接内联的版本 JSON。
    #[serde(rename = "versionInfo", default)]
    version_info: Option<serde_json::Value>,
}

/// data 表某键的两侧取值。
#[derive(Debug, Clone, Deserialize)]
struct SidedData {
    client: String,
    server: String,
}

/// 一个处理器的定义。
#[derive(Debug, Clone, Deserialize)]
struct Processor {
    /// 适用 side；缺省表示 client/server 都跑。
    #[serde(default)]
    sides: Option<Vec<String>>,
    /// 可执行 jar 的 maven 坐标（其 Main-Class 被调用）。
    jar: String,
    /// classpath 上的 maven 坐标。
    #[serde(default)]
    classpath: Vec<String>,
    /// 命令行参数（含 `{占位符}` 与 `[坐标]`）。
    #[serde(default)]
    args: Vec<String>,
    /// 期望产物：路径占位符 -> sha1 占位符。
    #[serde(default)]
    outputs: BTreeMap<String, String>,
}

/// legacy 安装指令块。
#[derive(Debug, Clone, Deserialize)]
struct LegacyInstall {
    /// 通用 jar 的 maven 坐标。
    #[serde(default)]
    path: Option<String>,
    /// 通用 jar 在 installer zip 内的路径。
    #[serde(rename = "filePath", default)]
    file_path: Option<String>,
}

/// 一次 Forge/NeoForge 安装的结果计数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeSummary {
    /// 安装的版本 id。
    pub id: String,
    /// 下载的库文件数。
    pub libraries: usize,
    /// 实际执行的处理器数（legacy 为 0）。
    pub processors: usize,
}

/// data 表取值的三种语义。
#[derive(Debug, Clone, PartialEq, Eq)]
enum DataValue {
    /// `[maven 坐标]`：解析为库文件绝对路径。
    Coordinate(String),
    /// `/jar 内路径`：从 installer jar 解出到临时目录。
    ExtractedFile(String),
    /// `'字面量'` 或裸字面量：原样（去引号）。
    Literal(String),
}

/// 判定一个 data 取值的语义。
fn classify_data_value(raw: &str) -> DataValue {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    if len >= 2 && bytes[0] == b'[' && bytes[len - 1] == b']' {
        DataValue::Coordinate(raw[1..len - 1].to_owned())
    } else if len >= 2 && bytes[0] == b'\'' && bytes[len - 1] == b'\'' {
        DataValue::Literal(raw[1..len - 1].to_owned())
    } else if raw.starts_with('/') {
        DataValue::ExtractedFile(raw.to_owned())
    } else {
        DataValue::Literal(raw.to_owned())
    }
}

/// 取 data 表某键在指定 side 的原始取值。
fn sided_value<'a>(data: &'a SidedData, side: &str) -> &'a str {
    if side == "server" {
        &data.server
    } else {
        &data.client
    }
}

/// 把 data 表按 side 塌缩并解析为「键 -> 实际值字符串」。
///
/// `extracted` 是「`/jar 内路径` -> 已解出的临时文件路径」映射，由调用方先从 installer jar 解出。
fn resolve_data(
    data: &BTreeMap<String, SidedData>,
    side: &str,
    layout: &crate::layout::GameLayout,
    extracted: &BTreeMap<String, PathBuf>,
) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (key, sided) in data {
        let raw = sided_value(sided, side);
        let value = match classify_data_value(raw) {
            DataValue::Coordinate(coord) => layout
                .checked_coordinate_path(&coord)?
                .to_string_lossy()
                .into_owned(),
            DataValue::ExtractedFile(path) => extracted
                .get(&path)
                .ok_or_else(|| Error::InstallerEntryMissing {
                    entry: path.clone(),
                })?
                .to_string_lossy()
                .into_owned(),
            DataValue::Literal(literal) => literal,
        };
        out.insert(key.clone(), value);
    }
    Ok(out)
}

/// 把字符串里所有 `{KEY}` 占位符替换为 `values` 中的值；引用未知键即报错，不静默留空。
fn replace_placeholders(input: &str, values: &BTreeMap<String, String>) -> Result<String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            // 没有闭合花括号，剩余部分当字面量。
            out.push('{');
            rest = after;
            continue;
        };
        let key = &after[..close];
        let value = values.get(key).ok_or_else(|| Error::DataKeyMissing {
            key: key.to_owned(),
        })?;
        out.push_str(value);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// 替换单个处理器参数：整体 `[坐标]` 直接解析为库路径，否则做 `{占位符}` 替换。
fn substitute_arg(
    arg: &str,
    values: &BTreeMap<String, String>,
    layout: &crate::layout::GameLayout,
) -> Result<String> {
    let bytes = arg.as_bytes();
    let len = bytes.len();
    if len >= 2 && bytes[0] == b'[' && bytes[len - 1] == b']' {
        let coord = &arg[1..len - 1];
        return Ok(layout
            .checked_coordinate_path(coord)?
            .to_string_lossy()
            .into_owned());
    }
    replace_placeholders(arg, values)
}

/// classpath 分隔符：Windows 用 `;`，其余用 `:`。
fn classpath_separator() -> char {
    if cfg!(windows) { ';' } else { ':' }
}

/// 组装处理器的 `-cp` 串：classpath 坐标（保序）后接可执行 jar 坐标，均解析为库绝对路径。
fn build_classpath(
    jar: &str,
    classpath: &[String],
    layout: &crate::layout::GameLayout,
) -> Result<String> {
    let mut parts = Vec::with_capacity(classpath.len() + 1);
    for coord in classpath.iter().chain(std::iter::once(&jar.to_owned())) {
        let path = layout.checked_coordinate_path(coord)?;
        parts.push(path.to_string_lossy().into_owned());
    }
    Ok(parts.join(&classpath_separator().to_string()))
}

/// 从 MANIFEST.MF 文本解析 Main-Class（处理 72 列续行：续行以单空格起头）。
fn parse_main_class(manifest: &str) -> Option<String> {
    let mut lines = manifest.lines();
    while let Some(line) = lines.next() {
        if let Some(value) = line.strip_prefix("Main-Class:") {
            let mut result = value.trim().to_owned();
            // 续行拼接。
            for cont in lines.by_ref() {
                if let Some(more) = cont.strip_prefix(' ') {
                    result.push_str(more.trim_end_matches(['\r', '\n']));
                } else {
                    break;
                }
            }
            if result.is_empty() {
                return None;
            }
            return Some(result);
        }
    }
    None
}

/// 判断处理器是否适用于指定 side。
fn side_applies(sides: Option<&Vec<String>>, side: &str) -> bool {
    match sides {
        None => true,
        Some(list) => list.iter().any(|s| s == side),
    }
}

/// 构造 Forge 官方 installer 的下载 URL。
pub fn forge_installer_url(mc_version: &str, forge_version: &str) -> String {
    format!(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/{mc_version}-{forge_version}/forge-{mc_version}-{forge_version}-installer.jar"
    )
}

/// 构造 NeoForge 官方 installer 的下载 URL。1.20.1 的构建（47.x）沿用 Forge 坐标
/// `net.neoforged:forge:1.20.1-<版本>`，其余走 `net.neoforged:neoforge:<版本>`。
pub fn neoforge_installer_url(neoforge_version: &str) -> String {
    if neoforge_version.starts_with(crate::forge_versions::NEOFORGE_LEGACY_PREFIX) {
        return format!(
            "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-{neoforge_version}/forge-1.20.1-{neoforge_version}-installer.jar"
        );
    }
    format!(
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/{neoforge_version}/neoforge-{neoforge_version}-installer.jar"
    )
}

/// 安装产物落在哪里。
#[derive(Debug, Clone, Copy)]
enum Target<'t> {
    /// 传统布局：全部就绪后版本 JSON 写到 `versions/<forge 版本 id>/`，处理器读原版目录里的客户端 jar，
    /// 临时文件放在 installer 缓存目录下。
    Standalone,
    /// 按实例安装：版本 JSON 不落盘（交给调用方与原版合并后写进实例目录），处理器读实例目录里的
    /// 客户端 jar，临时文件也放在实例目录下。
    Instance(&'t str),
}

/// 同一时刻只让一个 Forge / NeoForge 安装跑处理器。
///
/// 处理器把产物直接写进共享的 libraries（同一游戏版本的映射表、改过的客户端 jar），不经下载引擎的
/// 原子落位：两个实例同时装同一个 Forge 版本，甚至同一游戏版本的不同 Forge 版本，都会并发写同一批
/// 文件，产物校验随之失败或留下坏文件。串行的代价只是后来的那个多等一会儿。
///
/// 下载那一段（installer、声明的库、自带库）不用排：下载引擎对同一目标串行落位，自带库解出时是原子写，
/// 并发写同一文件只会落下同样的字节；共享缓存里的 installer 由 [`InstallerHold`] 防着被别的安装删掉。
static FORGE_INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 进程内各安装对缓存里 installer 的占用计数，按路径记。installer 缓存在共享位置，下载又不排队，先装完的
/// 一方删掉它时，另一方可能正要读它。
static INSTALLER_HOLDS: std::sync::Mutex<BTreeMap<PathBuf, usize>> =
    std::sync::Mutex::new(BTreeMap::new());

fn installer_holds() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, usize>> {
    // 锁里只做计数增减与删文件，不会在改到一半时 panic，中毒后表照样一致。
    INSTALLER_HOLDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 对缓存里某个 installer 的一份占用：放下时计数减一，见 [`INSTALLER_HOLDS`]。
struct InstallerHold {
    path: PathBuf,
}

impl InstallerHold {
    fn take(path: PathBuf) -> Self {
        *installer_holds().entry(path.clone()).or_insert(0) += 1;
        Self { path }
    }

    /// 安装成功后放下占用：没有别人占着时删掉 installer 与空了的缓存目录，有人占着就留给他。删不掉不影响安装
    /// 结果，只记日志。
    fn release_and_discard(self) {
        let holds = installer_holds();
        // 判断与删除都在锁里做：放锁之后才占上的安装会看到文件已经没了，自己重下，不会读到删了一半的文件。
        if holds.get(&self.path) == Some(&1) {
            match std::fs::remove_file(&self.path) {
                Ok(()) => {
                    // 目录里还有别的 installer 时 remove_dir 失败，正是想要的结果。
                    if let Some(dir) = self.path.parent() {
                        let _ = std::fs::remove_dir(dir);
                    }
                }
                Err(err) => {
                    tracing::warn!(path = %self.path.display(), %err, "删除已用完的 installer 失败")
                }
            }
        } else {
            tracing::debug!(path = %self.path.display(), "installer 还被别的安装占着，留给它");
        }
        drop(holds);
    }
}

impl Drop for InstallerHold {
    fn drop(&mut self) {
        let mut holds = installer_holds();
        if let Some(count) = holds.get_mut(&self.path) {
            *count -= 1;
            if *count == 0 {
                holds.remove(&self.path);
            }
        }
    }
}

/// 等到 [`FORGE_INSTALL`] 轮到自己；等待期间照样响应取消。
async fn wait_forge_turn(
    cancel: Option<&CancellationToken>,
) -> Result<tokio::sync::MutexGuard<'static, ()>> {
    // 锁是公平的：放锁时直接交给排在最前的等待者，空着才拿得到，不会插到排队的前面。
    if let Ok(guard) = FORGE_INSTALL.try_lock() {
        return Ok(guard);
    }
    tracing::info!("前面有 Forge / NeoForge 安装在跑，排队等它装完");
    let Some(token) = cancel else {
        return Ok(FORGE_INSTALL.lock().await);
    };
    tokio::select! {
        guard = FORGE_INSTALL.lock() => Ok(guard),
        () = token.cancelled() => Err(petalfall_download::Error::Cancelled.into()),
    }
}

/// 轮到这一个 Forge / NeoForge 安装跑处理器的凭据，持有期间别的安装的处理器那一段都在排队（见 [`FORGE_INSTALL`]）；
/// 下载那一段不排。
///
/// 安装器在跑处理器之前也会自己排队，但那是在调用方备好 Java 之后：调用方要先报排队、拿到凭据再进 Java 一步，就先经
/// [`ForgeTurn::acquire`] 拿凭据，再经 [`ForgeInstaller::with_turn`] 交给安装器，凭据随安装器一起放下。
pub struct ForgeTurn {
    _guard: tokio::sync::MutexGuard<'static, ()>,
}

impl ForgeTurn {
    /// 先报 [`InstallPhase::LoaderQueue`]，再等到轮到自己；等待期间照样响应上下文里的取消令牌。前面没有安装在跑时
    /// 转眼就过，这一步也照报：步骤表里排了它，前端不该看到跳步。
    pub async fn acquire(cx: &InstallContext<'_>) -> Result<Self> {
        cx.enter(InstallPhase::LoaderQueue);
        Ok(Self {
            _guard: wait_forge_turn(cx.cancel).await?,
        })
    }
}

/// 处理器产物校验不过时换用的 Java 从哪里取，交回 java 可执行文件与它的主版本（主版本只用来写报错正文）。按需
/// 求值：只有真的对不上才去取，取的时候可能要下载一个运行时；一次安装最多求值一次。取回的就是注入的那个 Java 时
/// 交回 [`FallbackJavaError::SameJava`]，是不是同一个由来源判断（见那一项）。
pub type FallbackJava<'a> = Box<dyn Fn() -> FallbackJavaFuture<'a> + Send + Sync + 'a>;

/// [`FallbackJava`] 每次求值交回的 future。
pub type FallbackJavaFuture<'a> = Pin<
    Box<dyn Future<Output = std::result::Result<JavaExecutable, FallbackJavaError>> + Send + 'a>,
>;

/// 没能取到另一个可以换上的 Java。
#[derive(Debug)]
pub enum FallbackJavaError {
    /// 取的途中被取消：安装照常以取消结束。
    Cancelled,
    /// 取回的就是处理器正在用的那个 Java：同一个 Java 再跑一遍只会生成同样的字节，安装器不重跑，照没换 Java 报。
    /// 同一个 java 可执行文件会以不同写法到来源手里（大小写不同、一边是符号链接），认不认得出要按来源认 Java 的
    /// 口径，安装器自己不另做一套路径规范化，所以由来源判断。
    SameJava,
    /// 取不到（本机没有、关着自动下载、下载失败等）：原因挂进 [`Error::ProcessorOutputMismatch`]，玩家据此知道补上
    /// 什么就能装上。
    Unavailable(Box<dyn std::error::Error + Send + Sync>),
}

/// Forge/NeoForge 安装器。需注入 java 可执行文件路径以运行处理器。
///
/// 取消看上下文里的令牌（[`InstallContext::with_cancel`]）：触发后 `.sha1` 抓取与排队立刻停下，
/// 不再起新的处理器，正在跑的处理器子进程被结束、等它真正退出后以
/// [`petalfall_download::Error::Cancelled`] 返回。下载阶段的取消由上下文里的下载池自己负责。
pub struct ForgeInstaller<'a> {
    cx: InstallContext<'a>,
    java: JavaExecutable,
    side: String,
    sources: Option<SourcePlan>,
    fallback_java: Option<FallbackJava<'a>>,
    turn: Option<ForgeTurn>,
}

/// 安装器与它声明的库都已下好，只差跑处理器、写版本 JSON。持有期间缓存目录里的安装器不会被别的安装删掉。
pub struct ForgeDownloads {
    installer: PathBuf,
    profile: InstallProfile,
    kind: ForgeKind,
    /// 要装的版本 id，已核对过能作路径段。
    id: String,
    /// installer 内嵌的版本 JSON（带 inheritsFrom，尚未与原版合并）。
    embedded: VersionJson,
    /// 传统布局原样落盘的版本 JSON 字节。
    version_bytes: Vec<u8>,
    libraries: usize,
    /// 缓存里由本次下载的 installer 才有；调用方给的 installer 不归安装器删。
    hold: Option<InstallerHold>,
}

/// installer 是新版（跑处理器）还是旧版（只解出通用 jar）。
enum ForgeKind {
    Modern { minecraft: String },
    Legacy,
}

/// 下载 installer 与它声明的库（自带的从 installer 解出），不跑处理器，也不用排队等 [`ForgeTurn`]：与原版文件、Java
/// 同时下。installer 旁的 `.sha1` 按 `sources` 在官方与镜像之间兜底抓取。
pub async fn download_forge(
    cx: InstallContext<'_>,
    sources: Option<&SourcePlan>,
    installer_url: &str,
) -> Result<ForgeDownloads> {
    let file_name = installer_url.rsplit('/').next().unwrap_or("installer.jar");
    // 地址由加载器版本号拼出，版本号来自远端版本列表或导入的整合包，原样成了文件名：Windows 上
    // 反斜杠也是分隔符，带 `..` 时会落到缓存目录之外。
    checked_segment(file_name, || "Forge 安装器的缓存文件名".to_owned())?;
    let dest = installer_cache_dir(cx.layout).join(file_name);
    // 下之前就占上：别的安装此刻装完，看到有人占着就不删它。
    let hold = InstallerHold::take(dest.clone());
    download_installer(&cx, sources, installer_url, &dest).await?;
    let mut downloads = prepare_downloads(&cx, &dest).await?;
    downloads.hold = Some(hold);
    Ok(downloads)
}

/// installer 下到 `<根>/.<slug>-cache/<文件名>`，带 Maven 侧 `.sha1` 校验：同一版本重试安装时
/// 校验通过的旧文件直接复用，不再重下几十 MB。
async fn download_installer(
    cx: &InstallContext<'_>,
    sources: Option<&SourcePlan>,
    installer_url: &str,
    dest: &Path,
) -> Result<()> {
    let mut task = petalfall_download::DownloadTask::new(installer_url, dest.to_path_buf());
    match installer_sha1(cx, sources, installer_url).await {
        Ok(sha1) => task = task.with_sha1(sha1),
        Err(err) if err.is_cancelled() => return Err(err),
        // 拿不到校验值只影响复用：没有 sha1 时下载引擎每次都重下，安装本身照常进行。
        Err(err) => {
            tracing::warn!(url = installer_url, error = %err, "取不到 installer 的 sha1，本次不复用缓存")
        }
    }
    cx.run_batch(vec![task], "installer", None).await?;
    Ok(())
}

fn installer_cache_dir(layout: &crate::layout::GameLayout) -> PathBuf {
    layout
        .root()
        .join(concat!(".", petalfall_base::app_slug!(), "-cache"))
}

async fn installer_sha1(
    cx: &InstallContext<'_>,
    sources: Option<&SourcePlan>,
    installer_url: &str,
) -> Result<String> {
    net::get_decoded_from(
        cx.client,
        sources,
        &format!("{installer_url}.sha1"),
        cx.policy,
        cx.cancel,
        "installer 的 sha1",
        parse_sha1_file,
    )
    .await
}

/// 读 install_profile，解出自带的库（旧版解出通用 jar），下声明的库。不占 installer：由调用方决定要不要占。
async fn prepare_downloads(cx: &InstallContext<'_>, installer: &Path) -> Result<ForgeDownloads> {
    let profile_bytes = read_zip_entry_async(installer, "install_profile.json").await?;
    let profile: InstallProfile = net::parse_json(&profile_bytes, "install_profile.json")?;

    if profile.install.is_some() && profile.processors.is_empty() {
        prepare_legacy(cx, installer, profile).await
    } else if profile.json.is_some() {
        prepare_modern(cx, installer, profile).await
    } else {
        Err(Error::UnsupportedInstallProfile {
            reason: "既无 processors/json 也无 legacy install 字段".to_owned(),
        })
    }
}

/// 新版：解出 version.json，下 install_profile 与 version.json 声明的库。
async fn prepare_modern(
    cx: &InstallContext<'_>,
    installer: &Path,
    profile: InstallProfile,
) -> Result<ForgeDownloads> {
    let version_id = profile
        .version
        .clone()
        .ok_or_else(|| Error::UnsupportedInstallProfile {
            reason: "install_profile 缺 version".to_owned(),
        })?;
    let minecraft = profile
        .minecraft
        .clone()
        .ok_or_else(|| Error::UnsupportedInstallProfile {
            reason: "install_profile 缺 minecraft".to_owned(),
        })?;
    let json_entry = profile.json.clone().expect("已判定 json 存在");
    // 两个 id 都来自远端 installer，随后原样拼进 versions/<id>/ 下的路径。
    checked_segment(&version_id, || "Forge install_profile 的版本 id".to_owned())?;
    checked_segment(&minecraft, || "Forge install_profile 的游戏版本".to_owned())?;

    let version_bytes = read_zip_entry_async(installer, json_entry.trim_start_matches('/')).await?;
    let embedded: VersionJson = net::parse_json(&version_bytes, "Forge version.json")?;

    // 下载地址留空的是 installer 自带的（放在 `maven/` 下），从 installer 解出，不进下载批次：空地址交给
    // 下载引擎只会整批失败。
    let mut libs = profile.libraries.clone();
    libs.extend(embedded.libraries.clone());
    let (bundled, remote): (Vec<_>, Vec<_>) = libs.into_iter().partition(is_bundled);
    extract_bundled_libraries(installer, &bundled, cx.layout).await?;
    let tasks = complete::skip_present_unverifiable(plan::tasks_for_libraries(
        &remote, cx.runtime, cx.layout,
    )?)
    .await?;
    let libraries = cx.run_batch(tasks, "Forge 库", None).await?;

    Ok(ForgeDownloads {
        installer: installer.to_path_buf(),
        profile,
        kind: ForgeKind::Modern { minecraft },
        id: version_id,
        embedded,
        version_bytes,
        libraries,
        hold: None,
    })
}

/// 旧版：解出通用 jar、下 versionInfo 里的库。
async fn prepare_legacy(
    cx: &InstallContext<'_>,
    installer: &Path,
    profile: InstallProfile,
) -> Result<ForgeDownloads> {
    let version_info =
        profile
            .version_info
            .clone()
            .ok_or_else(|| Error::UnsupportedInstallProfile {
                reason: "legacy install 缺 versionInfo".to_owned(),
            })?;
    let version_bytes = serde_json::to_vec(&version_info).map_err(|source| Error::Json {
        context: "legacy versionInfo".to_owned(),
        source,
    })?;
    let embedded: VersionJson =
        serde_json::from_value(version_info).map_err(|source| Error::Json {
            context: "legacy versionInfo".to_owned(),
            source,
        })?;
    let id = embedded.id.clone();
    checked_segment(&id, || "Forge versionInfo 的版本 id".to_owned())?;

    // 从 installer zip 解出通用 jar 到其 maven 落点。
    let install = profile.install.as_ref().expect("已判定 install 存在");
    let coord = install
        .path
        .clone()
        .ok_or_else(|| Error::UnsupportedInstallProfile {
            reason: "legacy install 缺 path".to_owned(),
        })?;
    let file_path = install
        .file_path
        .clone()
        .ok_or_else(|| Error::UnsupportedInstallProfile {
            reason: "legacy install 缺 filePath".to_owned(),
        })?;
    let dest = cx.layout.checked_coordinate_path(&coord)?;
    extract_universal_jar(installer, file_path.trim_start_matches('/'), &dest).await?;

    // versionInfo 里的 Forge 库条目只有坐标和仓库地址，仓库里那个坐标并没有文件（只有
    // `-universal.jar`）；它就是刚解出的通用 jar，在盘上即算就绪。
    let tasks = complete::skip_present_unverifiable(plan::tasks_for_libraries(
        &embedded.libraries,
        cx.runtime,
        cx.layout,
    )?)
    .await?;
    let libraries = cx.run_batch(tasks, "Forge 库", None).await?;

    Ok(ForgeDownloads {
        installer: installer.to_path_buf(),
        profile,
        kind: ForgeKind::Legacy,
        id,
        embedded,
        version_bytes,
        libraries,
        hold: None,
    })
}

impl<'a> ForgeInstaller<'a> {
    /// 用下好的 `downloads` 按传统布局装完：跑处理器，版本 JSON 写到 `versions/<forge 版本 id>/`。前提：对应原版已装好。
    pub async fn finish(&self, downloads: ForgeDownloads) -> Result<ForgeSummary> {
        Ok(self.finish_to(downloads, Target::Standalone).await?.1)
    }

    /// 用下好的 `downloads` 为实例 `instance_id` 装完，其余同 [`install_for_instance`](Self::install_for_instance)。
    pub async fn finish_for_instance(
        &self,
        downloads: ForgeDownloads,
        instance_id: &str,
    ) -> Result<(VersionJson, ForgeSummary)> {
        self.finish_to(downloads, Target::Instance(instance_id))
            .await
    }

    /// 排到处理器那一段（带着凭据时不排）、跑处理器、传统布局写版本 JSON；成功后放下对 installer 的占用，没有别人
    /// 占着就删掉它。失败时 installer 留在缓存里，重试时校验通过直接复用。
    async fn finish_to(
        &self,
        downloads: ForgeDownloads,
        target: Target<'_>,
    ) -> Result<(VersionJson, ForgeSummary)> {
        let _turn = self.exclusive().await?;
        // 旧版没有处理器，这一步照样报：步骤表开工前按加载器排定，那时还不知道是新版还是旧版，跳过会让步号断档。
        self.cx.enter(InstallPhase::LoaderProcessors);
        let ForgeDownloads {
            installer,
            profile,
            kind,
            id,
            embedded,
            version_bytes,
            libraries,
            hold,
        } = downloads;

        let processors = match kind {
            ForgeKind::Modern { minecraft } => {
                self.run_modern(&installer, &profile, &minecraft, target)
                    .await?
            }
            ForgeKind::Legacy => 0,
        };

        // 版本 JSON 是最后一步。传统布局原样落盘，按实例安装交给调用方。
        if let Target::Standalone = target {
            petalfall_base::fs::atomic_write(&self.cx.layout.version_json(&id), &version_bytes)
                .await?;
        }
        if let Some(hold) = hold {
            hold.release_and_discard();
        }

        Ok((
            embedded,
            ForgeSummary {
                id,
                libraries,
                processors,
            },
        ))
    }

    /// 用共享上下文与 java 可执行文件构造，默认安装 client 侧。
    pub fn new(cx: InstallContext<'a>, java_path: impl Into<PathBuf>) -> Self {
        Self {
            cx,
            java: JavaExecutable {
                path: java_path.into(),
                major: None,
            },
            side: "client".to_owned(),
            sources: None,
            fallback_java: None,
            turn: None,
        }
    }

    /// 用调用方已经拿到的凭据安装，不再自己排队（锁不可重入，自己再排就等不到了）。凭据随安装器放下。
    pub fn with_turn(mut self, turn: ForgeTurn) -> Self {
        self.turn = Some(turn);
        self
    }

    /// 注入的 java 的主版本，只用来在产物对不上的报错里写成「Java 8」；`None` 时写可执行文件的文件名。
    pub fn with_java_major(mut self, major: Option<u32>) -> Self {
        self.java.major = major;
        self
    }

    /// installer 旁的 `.sha1` 校验文件按此方案在官方与镜像之间兜底抓取。
    pub fn with_sources(mut self, sources: SourcePlan) -> Self {
        self.sources = Some(sources);
        self
    }

    /// 处理器跑完后产物校验不过时，按 `fallback` 取另一个 Java 把这个处理器重跑一次，本次安装余下的处理器也改用
    /// 它；传 `None` 表示不换，直接报 [`Error::ProcessorOutputMismatch`]。处理器只是安装期的工具，不必与游戏用同
    /// 一个 Java。
    pub fn with_fallback_java(mut self, fallback: Option<FallbackJava<'a>>) -> Self {
        self.fallback_java = fallback;
        self
    }

    /// 等到轮到自己安装（见 [`FORGE_INSTALL`]）；等待期间照样响应取消。带着调用方给的凭据时不排，返回 `None`。
    /// 不报排队一步：没经 [`ForgeTurn::acquire`] 的调用方，步骤表里没有那一步。
    async fn exclusive(&self) -> Result<Option<tokio::sync::MutexGuard<'static, ()>>> {
        if self.turn.is_some() {
            return Ok(None);
        }
        Ok(Some(wait_forge_turn(self.cx.cancel).await?))
    }

    /// 下载 installer 到缓存目录再安装，版本 JSON 写到 `versions/<forge 版本 id>/`。
    pub async fn install(&self, installer_url: &str) -> Result<ForgeSummary> {
        let downloads = download_forge(self.cx, self.sources.as_ref(), installer_url).await?;
        self.finish(downloads).await
    }

    /// 为实例 `instance_id` 安装：处理器读实例目录里已就绪的客户端 jar；返回 installer 内嵌的
    /// 版本 JSON（带 inheritsFrom，尚未与原版合并）与安装计数，版本 JSON 由调用方合并后落盘。
    pub async fn install_for_instance(
        &self,
        installer_url: &str,
        instance_id: &str,
    ) -> Result<(VersionJson, ForgeSummary)> {
        let downloads = download_forge(self.cx, self.sources.as_ref(), installer_url).await?;
        self.finish_for_instance(downloads, instance_id).await
    }

    /// 从已下载的 installer jar 安装（传统布局）。installer 是调用方的，装完不删。
    pub async fn install_from_installer(&self, installer: &Path) -> Result<ForgeSummary> {
        let downloads = prepare_downloads(&self.cx, installer).await?;
        self.finish(downloads).await
    }

    /// 新版的处理器那一段：解出 data 表里的文件、跑处理器；返回实际执行的处理器数。
    async fn run_modern(
        &self,
        installer: &Path,
        profile: &InstallProfile,
        minecraft: &str,
        target: Target<'_>,
    ) -> Result<usize> {
        // 解出 data 表里 `/jar 内路径` 型取值到独立临时目录。传统布局不放进版本目录：它在版本 JSON
        // 就位之前不该出现，安装的 future 被整个丢弃时临时目录也来不及清，会在版本列表里留下一行。
        let scratch_parent = match target {
            Target::Standalone => installer_cache_dir(self.cx.layout),
            Target::Instance(id) => self.cx.layout.version_dir(id),
        };
        let tmp_dir = scratch_parent.join(concat!(".", petalfall_base::app_slug!(), "-forge-tmp"));
        let minecraft_jar = match target {
            Target::Standalone => self.cx.layout.version_jar(minecraft),
            Target::Instance(id) => self.cx.layout.version_jar(id),
        };
        let ran = self
            .run_processors(installer, profile, minecraft, &minecraft_jar, &tmp_dir)
            .await;

        // 成败都清：解出的补丁包有几 MB，重试时会重新解出。清不掉不影响安装结果，仅记日志。
        if let Err(err) = tokio::fs::remove_dir_all(&tmp_dir).await {
            tracing::debug!(dir = %tmp_dir.display(), %err, "清理 Forge 安装临时目录失败");
        }
        ran
    }

    /// 把 data 表里的文件解到 `tmp_dir`，组好占位符表，逐个处理器执行；返回实际执行的处理器数，产物都已
    /// 就绪而跳过的不计。
    async fn run_processors(
        &self,
        installer: &Path,
        profile: &InstallProfile,
        minecraft: &str,
        minecraft_jar: &Path,
        tmp_dir: &Path,
    ) -> Result<usize> {
        let extracted = extract_data_files(installer, &profile.data, &self.side, tmp_dir).await?;

        // 组装占位符表：解析后的 data + 安装器注入的特殊变量。
        let values = self.build_values(profile, minecraft, minecraft_jar, installer, extracted)?;

        let mut java = ProcessorJava {
            current: self.java.clone(),
            fallback: self.fallback_java.as_ref(),
        };
        let mut ran = 0usize;
        for processor in &profile.processors {
            if !side_applies(processor.sides.as_ref(), &self.side) {
                continue;
            }
            if self.cx.cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(petalfall_download::Error::Cancelled.into());
            }
            if self.run_processor(processor, &values, &mut java).await? {
                ran += 1;
            }
        }
        Ok(ran)
    }

    /// 组装处理器占位符表。
    fn build_values(
        &self,
        profile: &InstallProfile,
        minecraft: &str,
        minecraft_jar: &Path,
        installer: &Path,
        extracted: BTreeMap<String, PathBuf>,
    ) -> Result<BTreeMap<String, String>> {
        let layout = self.cx.layout;
        let mut values = resolve_data(&profile.data, &self.side, layout, &extracted)?;
        let insert_path = |m: &mut BTreeMap<String, String>, k: &str, p: PathBuf| {
            m.insert(k.to_owned(), p.to_string_lossy().into_owned());
        };
        values.insert("SIDE".to_owned(), self.side.clone());
        values.insert("MINECRAFT_VERSION".to_owned(), minecraft.to_owned());
        insert_path(&mut values, "MINECRAFT_JAR", minecraft_jar.to_path_buf());
        insert_path(&mut values, "ROOT", layout.root().to_path_buf());
        insert_path(&mut values, "INSTALLER", installer.to_path_buf());
        insert_path(&mut values, "LIBRARY_DIR", layout.libraries_dir());
        Ok(values)
    }
    /// 执行单个处理器：产物都已就绪时跳过（返回 `false`），否则读 Main-Class、组 classpath、替换参数、
    /// 调 java、校验 outputs（返回 `true`）。产物对不上时换备用 Java 重跑一次（见 [`Self::with_fallback_java`]）。
    async fn run_processor(
        &self,
        processor: &Processor,
        values: &BTreeMap<String, String>,
        java: &mut ProcessorJava<'_, 'a>,
    ) -> Result<bool> {
        let outputs = resolve_outputs(processor, values, self.cx.layout)?;
        if outputs_ready(&processor.jar, &outputs).await? {
            tracing::info!(jar = %processor.jar, "处理器的产物都已就绪且校验通过，跳过");
            return Ok(false);
        }

        let jar_path = self.cx.layout.checked_coordinate_path(&processor.jar)?;
        let manifest = read_zip_entry_async(&jar_path, "META-INF/MANIFEST.MF").await?;
        let main_class =
            parse_main_class(&String::from_utf8_lossy(&manifest)).ok_or_else(|| {
                Error::ProcessorMainClassMissing {
                    jar: processor.jar.clone(),
                }
            })?;
        let classpath = build_classpath(&processor.jar, &processor.classpath, self.cx.layout)?;
        let mut args = Vec::with_capacity(processor.args.len());
        for arg in &processor.args {
            args.push(substitute_arg(arg, values, self.cx.layout)?);
        }

        let first = java.current.clone();
        self.execute_processor(
            processor,
            &first.path,
            &classpath,
            &main_class,
            &args,
            &outputs,
        )
        .await?;
        let mismatches = mismatched_outputs(&outputs).await?;
        let Some(mismatch) = mismatches.first() else {
            return Ok(true);
        };
        log_mismatches(&processor.jar, &mismatches, &first.path);

        // 不报新的一步：已经在处理器这一步了，Java 那一步早就报过，再报会让步骤倒退。取备用 Java 时要是下载运行时，
        // 下载进度就算在处理器这一步里。
        let Some(fetch) = java.fallback.take() else {
            return Err(mismatch.to_error(&processor.jar, &first, None, None));
        };
        // 取消之后不再去取：取的时候要发阶段事件，还可能要探测、下载一个运行时。
        if self.cx.cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(petalfall_download::Error::Cancelled.into());
        }
        let fetched = fetch().await;
        // 取 Java 可能花了几分钟：这期间取消了就不再删产物、不再起第二个处理器。来源因为被打断而报取不到（探测被打断
        // 之类）时也照样以取消结束，不报成产物不符。
        if self.cx.cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(petalfall_download::Error::Cancelled.into());
        }
        let fallback = match fetched {
            Ok(java) => java,
            Err(FallbackJavaError::Cancelled) => {
                return Err(petalfall_download::Error::Cancelled.into());
            }
            Err(FallbackJavaError::Unavailable(reason)) => {
                return Err(mismatch.to_error(&processor.jar, &first, None, Some(reason)));
            }
            Err(FallbackJavaError::SameJava) => {
                tracing::warn!(jar = %processor.jar, java = %first.path.display(), "取到的备用 Java 就是正在用的这个，处理器不重跑");
                return Err(mismatch.to_error(&processor.jar, &first, None, None));
            }
        };
        tracing::warn!(
            jar = %processor.jar,
            from = %first.path.display(),
            to = %fallback.path.display(),
            "处理器生成的产物与安装器声明的不符，换用备用 Java 重跑，本次安装余下的处理器也用它"
        );
        // 对不上的产物先删掉（被占着时照样报占用）：jarsplitter 带自己的缓存文件，产物还在就不会重新生成。
        for stale in &mismatches {
            discard_stale_output(&processor.jar, &stale.path).await?;
        }
        java.current = fallback;
        self.execute_processor(
            processor,
            &java.current.path,
            &classpath,
            &main_class,
            &args,
            &outputs,
        )
        .await?;
        let mismatches = mismatched_outputs(&outputs).await?;
        let Some(mismatch) = mismatches.first() else {
            return Ok(true);
        };
        log_mismatches(&processor.jar, &mismatches, &java.current.path);
        Err(mismatch.to_error(&processor.jar, &first, Some(&java.current), None))
    }

    /// 用 `java` 起一次处理器子进程并等它跑完；非零退出时报处理器失败（要写的文件被占着时报占用），取消时结束它。
    async fn execute_processor(
        &self,
        processor: &Processor,
        java: &Path,
        classpath: &str,
        main_class: &str,
        args: &[String],
        outputs: &[(PathBuf, String)],
    ) -> Result<()> {
        let launch_error = |source| Error::JavaLaunch {
            path: java.to_path_buf(),
            source,
        };
        let mut command = processor_command(java);
        command.arg("-cp").arg(classpath).arg(main_class).args(args);
        let mut child = command.spawn().map_err(launch_error)?;
        // 放不进去只是退回到只结束处理器本身，不值得因此让安装失败
        let _tree = ProcessTree::adopt(&child)
            .inspect_err(|err| tracing::warn!(jar = %processor.jar, %err, "处理器的进程树没能接管"))
            .ok();
        let capture = OutputCapture::start(&mut child);
        let status = match wait_or_kill(&mut child, self.cx.cancel).await {
            Ok(Some(status)) => status,
            Ok(None) => {
                // 取消有时限，不等剩下的输出读完。
                capture.abandon();
                tracing::info!(jar = %processor.jar, "安装被取消，处理器子进程已结束");
                return Err(petalfall_download::Error::Cancelled.into());
            }
            Err(source) => {
                capture.abandon();
                return Err(launch_error(source));
            }
        };
        let output = capture.finish().await;
        if !status.success() {
            tracing::warn!(
                jar = %processor.jar,
                status = ?status.code(),
                output = %output,
                "处理器执行失败"
            );
            let touched = outputs
                .iter()
                .map(|(path, _)| path.clone())
                .chain(library_files_in(args, self.cx.layout))
                .collect();
            if let Some(path) = first_held_open(touched).await {
                return Err(Error::ProcessorOutputLocked {
                    jar: processor.jar.clone(),
                    path,
                    output: Some(output),
                });
            }
            return Err(Error::ProcessorFailed {
                jar: processor.jar.clone(),
                status: status.code(),
                output,
            });
        }
        tracing::debug!(
            jar = %processor.jar,
            lines = output.lines.len() + output.dropped,
            "处理器执行完成"
        );
        Ok(())
    }
}

// ---- zip 读取/解出（同步核心 + spawn_blocking 包装）----

/// 同步读取 zip 内某条目的全部字节。条目缺失映射为 [`Error::InstallerEntryMissing`]。
fn read_zip_entry(archive: &Path, entry: &str) -> Result<Vec<u8>> {
    let file = std::fs::File::open(archive).map_err(|source| io_err(archive, source))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|source| zip_err(archive, source))?;
    let mut entry_reader = match zip.by_name(entry) {
        Ok(reader) => reader,
        Err(zip::result::ZipError::FileNotFound) => {
            return Err(Error::InstallerEntryMissing {
                entry: entry.to_owned(),
            });
        }
        Err(source) => return Err(zip_err(archive, source)),
    };
    // 不按条目声明的大小预分配：那个数由压缩包自己写，写得离谱时分配失败会让整个程序退出。
    let mut buf = Vec::new();
    entry_reader
        .read_to_end(&mut buf)
        .map_err(|source| io_err(archive, source))?;
    Ok(buf)
}

pub(crate) async fn read_zip_entry_async(archive: &Path, entry: &str) -> Result<Vec<u8>> {
    let archive = archive.to_path_buf();
    let entry = entry.to_owned();
    tokio::task::spawn_blocking(move || read_zip_entry(&archive, &entry))
        .await
        .map_err(|join| {
            io_err(
                PathBuf::from("<zip>"),
                std::io::Error::other(join.to_string()),
            )
        })?
}

/// 把 zip 内某条目解出到目标路径（原子写）。
async fn extract_zip_entry_to_async(archive: &Path, entry: &str, dest: &Path) -> Result<()> {
    let bytes = read_zip_entry_async(archive, entry).await?;
    petalfall_base::fs::atomic_write(dest, &bytes).await?;
    Ok(())
}

/// 把旧版通用 jar 解到库目录。
async fn extract_universal_jar(installer: &Path, entry: &str, dest: &Path) -> Result<()> {
    let bytes = read_zip_entry_async(installer, entry).await?;
    write_library(dest, &bytes).await
}

/// 把 installer 里的库文件写到落点。盘上已经是这些字节时不写：同一 Forge 版本的游戏可能正开着，
/// Windows 上覆盖被占用的 jar 会失败，而这里常常没有 sha1 可比。写不进去时看落点是不是被占着，
/// 是就指认文件，否则照原样报 IO 失败。
pub(crate) async fn write_library(dest: &Path, bytes: &[u8]) -> Result<()> {
    if tokio::fs::read(dest)
        .await
        .is_ok_and(|current| current == bytes)
    {
        return Ok(());
    }
    let Err(source) = petalfall_base::fs::atomic_write(dest, bytes).await else {
        return Ok(());
    };
    match first_held_open(vec![dest.to_path_buf()]).await {
        Some(path) => Err(Error::LibraryFileLocked { path, source }),
        None => Err(source.into()),
    }
}

/// 解析 Maven 旁的 `.sha1` 文件：取第一段，必须是 40 位十六进制。
fn parse_sha1_file(bytes: Vec<u8>) -> Result<String> {
    let text = String::from_utf8(bytes).map_err(|err| Error::UnsupportedInstallProfile {
        reason: format!("installer 的 .sha1 不是文本: {err}"),
    })?;
    let sha1 = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::UnsupportedInstallProfile {
            reason: format!("installer 的 .sha1 内容不是 sha1：{text}"),
        });
    }
    Ok(sha1)
}

/// 库条目声明了下载件、地址却留空：这类库由 installer 自带。
fn is_bundled(lib: &petalfall_version::Library) -> bool {
    lib.downloads
        .as_ref()
        .and_then(|d| d.artifact.as_ref())
        .is_some_and(|artifact| artifact.url.is_empty())
}

/// 把 installer 自带的库从 `maven/<路径>` 解到库目录，按条目声明的 sha1 校验。
///
/// 盘上已有且 sha1 对得上的不再重写：同一 Forge 版本的另一个实例可能正在运行，Windows 上覆盖
/// 一个被占用的 jar 会失败。
///
/// 地址留空的库不一定在 installer 里：1.20.4 起 version.json 把处理器才生成的 `:client` jar 也列了
/// 进来。这里只解 installer 里有的，其余留给处理器（官方 installer 也是这样处理），处理器没生成出来
/// 时由补全报 [`Error::LoaderLibraryMissing`]。
async fn extract_bundled_libraries(
    installer: &Path,
    libraries: &[petalfall_version::Library],
    layout: &crate::layout::GameLayout,
) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for lib in libraries {
        let artifact = lib
            .downloads
            .as_ref()
            .and_then(|d| d.artifact.as_ref())
            .expect("is_bundled 已保证带下载件");
        // 路径与 sha1 来自同一份远端 installer，sha1 拦不住越界路径，落盘前逐段校验。
        let rel = match &artifact.path {
            Some(path) => path.clone(),
            None => crate::layout::coordinate_path(&lib.name)?,
        };
        if !seen.insert(rel.clone()) {
            continue;
        }
        let dest = layout.checked_library_path(&lib.name, &rel)?;
        if file_matches_sha1(&dest, &artifact.sha1).await? {
            continue;
        }
        let bytes = match read_zip_entry_async(installer, &format!("maven/{rel}")).await {
            Ok(bytes) => bytes,
            Err(Error::InstallerEntryMissing { .. }) => continue,
            Err(err) => return Err(err),
        };
        if !artifact.sha1.is_empty() {
            let mut hasher = petalfall_base::fs::Sha1Hasher::new();
            hasher.update(&bytes);
            hasher.verify(&artifact.sha1)?;
        }
        write_library(&dest, &bytes).await?;
    }
    Ok(())
}

/// 落点上是否已经是 sha1 对得上的文件。没有 sha1 可比时一律算不上（自带库重新解出、处理器重跑）。
async fn file_matches_sha1(dest: &Path, sha1: &str) -> Result<bool> {
    if sha1.is_empty() {
        return Ok(false);
    }
    match petalfall_base::fs::verify_sha1(dest, sha1).await {
        Ok(()) => Ok(true),
        Err(petalfall_base::Error::HashMismatch { .. }) => Ok(false),
        Err(petalfall_base::Error::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(false)
        }
        Err(err) => Err(err.into()),
    }
}

/// 把 data 表里 `/jar 内路径` 型取值从 installer 解出到 `tmp_dir`，返回「原始取值 -> 临时路径」映射。
async fn extract_data_files(
    installer: &Path,
    data: &BTreeMap<String, SidedData>,
    side: &str,
    tmp_dir: &Path,
) -> Result<BTreeMap<String, PathBuf>> {
    let mut out = BTreeMap::new();
    for (index, (key, sided)) in data.iter().enumerate() {
        let raw = sided_value(sided, side);
        if let DataValue::ExtractedFile(path) = classify_data_value(raw) {
            if out.contains_key(&path) {
                continue;
            }
            // 用 zip 内条目的文件名 + 序号避免重名碰撞。
            let file_name = path.rsplit('/').next().unwrap_or("data.bin");
            // 文件名出自远端 installer，Windows 上反斜杠也是分隔符，`..` 能藏在里面走出临时目录。
            petalfall_version::check_path_segment(file_name).map_err(|problem| {
                Error::UnsafePath {
                    entry: format!("Forge 安装器的数据项 {key}"),
                    path: path.clone(),
                    problem,
                }
            })?;
            let dest = tmp_dir.join(format!("{index}-{file_name}"));
            extract_zip_entry_to_async(installer, path.trim_start_matches('/'), &dest).await?;
            out.insert(path, dest);
        }
    }
    Ok(out)
}

// ---- 处理器产物：缓存命中、占用探测 ----

/// 展开处理器声明的产物，得到「落点 -> 期望 sha1」。求值规则照官方 installer：键整体是 `[坐标]` 时
/// 取该坐标的库路径，否则做 `{占位符}` 替换；值做 `{占位符}` 替换。
fn resolve_outputs(
    processor: &Processor,
    values: &BTreeMap<String, String>,
    layout: &crate::layout::GameLayout,
) -> Result<Vec<(PathBuf, String)>> {
    processor
        .outputs
        .iter()
        .map(|(path, sha1)| {
            Ok((
                PathBuf::from(substitute_arg(path, values, layout)?),
                replace_placeholders(sha1, values)?,
            ))
        })
        .collect()
}

/// 处理器能否跳过：照官方 installer 的缓存规则，声明了产物、且每一项都在盘上并与期望 sha1 吻合。
///
/// 有一项缺失或对不上就要重跑。对不上的旧文件先删掉（官方也这样做），删之前确认它没被别的进程
/// 占着：另一个实例正用同一个加载器版本运行时，游戏的 JVM 打开着这些 jar。没写期望 sha1 的产物无从
/// 校验，算作未就绪，旧文件留给处理器覆盖。
async fn outputs_ready(jar: &str, outputs: &[(PathBuf, String)]) -> Result<bool> {
    if outputs.is_empty() {
        return Ok(false);
    }
    let mut ready = true;
    for (path, sha1) in outputs {
        if sha1.is_empty() {
            ready = false;
            continue;
        }
        if file_matches_sha1(path, sha1).await? {
            continue;
        }
        ready = false;
        discard_stale_output(jar, path).await?;
    }
    Ok(ready)
}

/// 删掉 sha1 对不上的旧产物；它正被别的进程占着时报 [`Error::ProcessorOutputLocked`]。
async fn discard_stale_output(jar: &str, path: &Path) -> Result<()> {
    let probe = path.to_path_buf();
    let held = tokio::task::spawn_blocking(move || petalfall_base::fs::held_open(&probe))
        .await
        .map_err(|join| io_err(path, std::io::Error::other(join.to_string())))?
        .map_err(|source| io_err(path, source))?;
    if held {
        return Err(Error::ProcessorOutputLocked {
            jar: jar.to_owned(),
            path: path.to_path_buf(),
            output: None,
        });
    }
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_err(path, source)),
    }
}

/// 本次安装跑处理器用的 Java：起初是注入的那个，换过备用的之后余下的处理器都用备用的。
struct ProcessorJava<'f, 'a> {
    current: JavaExecutable,
    /// 还没取过的备用来源；取过一次就清掉，一次安装只换一次。
    fallback: Option<&'f FallbackJava<'a>>,
}

/// 处理器跑完后一项产物与期望 sha1 的不符。
struct OutputMismatch {
    path: PathBuf,
    expected: String,
    actual: String,
}

impl OutputMismatch {
    fn to_error(
        &self,
        jar: &str,
        java: &JavaExecutable,
        retried_with: Option<&JavaExecutable>,
        fallback_error: Option<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Error {
        Error::ProcessorOutputMismatch(Box::new(ProcessorOutputMismatch {
            jar: jar.to_owned(),
            path: self.path.clone(),
            expected: self.expected.clone(),
            actual: self.actual.clone(),
            java: java.clone(),
            retried_with: retried_with.cloned(),
            fallback_error,
        }))
    }
}

/// 处理器跑完后逐个核对声明了 sha1 的产物（占位符替换后），交回全部对不上的；sha1 值为空的不核对。读不了产物
/// （没生成出来、读盘失败）照原样报错。
async fn mismatched_outputs(outputs: &[(PathBuf, String)]) -> Result<Vec<OutputMismatch>> {
    let mut mismatches = Vec::new();
    for (path, sha1) in outputs {
        if sha1.is_empty() {
            continue;
        }
        match petalfall_base::fs::verify_sha1(path, sha1).await {
            Ok(()) => {}
            Err(petalfall_base::Error::HashMismatch {
                expected, actual, ..
            }) => mismatches.push(OutputMismatch {
                path: path.clone(),
                expected,
                actual,
            }),
            Err(err) => return Err(err.into()),
        }
    }
    Ok(mismatches)
}

fn log_mismatches(jar: &str, mismatches: &[OutputMismatch], java: &Path) {
    for mismatch in mismatches {
        tracing::warn!(
            jar,
            path = %mismatch.path.display(),
            expected = %mismatch.expected,
            actual = %mismatch.actual,
            java = %java.display(),
            "处理器生成的产物与安装器声明的 sha1 不符"
        );
    }
}

/// 参数里指向库目录下的那些路径：处理器失败后据此找出是不是撞上了被占用的文件。
fn library_files_in(args: &[String], layout: &crate::layout::GameLayout) -> Vec<PathBuf> {
    let libraries = layout.libraries_dir();
    args.iter()
        .map(PathBuf::from)
        .filter(|path| path.starts_with(&libraries))
        .collect()
}

/// 第一个正被别的进程占着的现有文件。只用于给已经发生的失败找原因：探测本身出错时记一笔日志、
/// 当它没被占用，原来的失败照原样报出，不被探测的错误顶替。
async fn first_held_open(paths: Vec<PathBuf>) -> Option<PathBuf> {
    let probed = tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter(|path| path.is_file())
            .find(|path| match petalfall_base::fs::held_open(path) {
                Ok(held) => held,
                Err(err) => {
                    tracing::warn!(path = %path.display(), %err, "探测处理器用到的文件是否被占用失败");
                    false
                }
            })
    })
    .await;
    match probed {
        Ok(found) => found,
        Err(join) => match join.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(join) => {
                tracing::warn!(error = %join, "探测文件占用的任务被中止");
                None
            }
        },
    }
}

// ---- 处理器子进程 ----

/// 处理器输出只留最后这么多行：binarypatcher、重命名工具一跑能打出上万行，失败时有用的是末尾的异常。
const OUTPUT_TAIL_LINES: usize = 200;

/// 单行输出留下的上限。末尾缓冲只限行数：处理器把一大段内容打在一行里、甚至一直不换行时，这一行会
/// 涨到把内存吃光。16 KiB 放得下带整条 classpath 的命令行和最长的异常信息，200 行也才 3.2 MB。
const OUTPUT_LINE_MAX_BYTES: usize = 16 * 1024;

/// 子进程退出后等读取任务读完剩余输出的时限，stdout 与 stderr 共用。处理器若把管道句柄传给了还活着
/// 的孙进程，管道不会关闭、读取任务会一直等下去；限时后放弃剩下的输出，不让安装卡在这里。
const OUTPUT_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// 收集处理器的 stdout 与 stderr：各起一个读取任务，按到达顺序合进同一份末尾缓冲。管道必须一直有人
/// 读，否则输出多的处理器写满管道缓冲后会卡住不动。
pub(crate) struct OutputCapture {
    tail: std::sync::Arc<std::sync::Mutex<OutputTail>>,
    readers: Vec<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
struct OutputTail {
    lines: std::collections::VecDeque<String>,
    dropped: usize,
}

impl OutputCapture {
    pub(crate) fn start(child: &mut Child) -> Self {
        let tail = std::sync::Arc::new(std::sync::Mutex::new(OutputTail::default()));
        let mut readers = Vec::with_capacity(2);
        if let Some(stdout) = child.stdout.take() {
            readers.push(tokio::spawn(collect_lines(stdout, tail.clone())));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(tokio::spawn(collect_lines(stderr, tail.clone())));
        }
        Self { tail, readers }
    }

    /// 不要输出了：结束读取任务。
    pub(crate) fn abandon(self) {
        for reader in self.readers {
            reader.abort();
        }
    }

    /// 等读取任务读完（两路共用一个 [`OUTPUT_DRAIN_GRACE`] 的时限），交出收集到的输出。
    pub(crate) async fn finish(self) -> ProcessorOutput {
        // 截止时刻只算一次：两路都卡住时一共等一个时限。排在后面的那一路过了截止时刻才轮到时，
        // timeout_at 仍会先看它读完没有，已经读完的不算超时。
        let deadline = tokio::time::Instant::now() + OUTPUT_DRAIN_GRACE;
        for mut reader in self.readers {
            match tokio::time::timeout_at(deadline, &mut reader).await {
                Ok(Ok(())) => {}
                Ok(Err(join)) => match join.try_into_panic() {
                    Ok(payload) => std::panic::resume_unwind(payload),
                    Err(join) => push_line(
                        &self.tail,
                        format!("（读取处理器输出的任务被中止：{join}）"),
                    ),
                },
                Err(_) => {
                    reader.abort();
                    push_line(
                        &self.tail,
                        "（处理器已退出，管道仍被占用，后续输出未读完）".to_owned(),
                    );
                }
            }
        }
        let tail = self
            .tail
            .lock()
            .expect("输出缓冲的锁只在追加一行时短暂持有");
        ProcessorOutput {
            lines: tail.lines.iter().cloned().collect(),
            dropped: tail.dropped,
        }
    }
}

async fn collect_lines(
    stream: impl tokio::io::AsyncRead + Unpin,
    tail: std::sync::Arc<std::sync::Mutex<OutputTail>>,
) {
    use tokio::io::AsyncBufReadExt;

    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = PendingLine::default();
    loop {
        let chunk = match reader.fill_buf().await {
            Ok(chunk) => chunk,
            Err(err) => {
                line.flush_partial(&tail);
                push_line(&tail, format!("（读取处理器输出中断：{err}）"));
                return;
            }
        };
        if chunk.is_empty() {
            line.flush_partial(&tail);
            return;
        }
        let newline = chunk.iter().position(|byte| *byte == b'\n');
        let body = &chunk[..newline.unwrap_or(chunk.len())];
        line.append(body);
        let consumed = body.len() + usize::from(newline.is_some());
        reader.consume(consumed);
        if newline.is_some() {
            line.flush(&tail);
        }
    }
}

/// 正在收的一行：只留开头 [`OUTPUT_LINE_MAX_BYTES`]，超出的只计数。
#[derive(Default)]
struct PendingLine {
    kept: Vec<u8>,
    cut: usize,
}

impl PendingLine {
    fn append(&mut self, bytes: &[u8]) {
        let room = OUTPUT_LINE_MAX_BYTES - self.kept.len();
        let taken = bytes.len().min(room);
        self.kept.extend_from_slice(&bytes[..taken]);
        self.cut += bytes.len() - taken;
    }

    /// 这一行收完了，交给末尾缓冲。
    fn flush(&mut self, tail: &std::sync::Mutex<OutputTail>) {
        let decoded = decode_output(&self.kept);
        let text = decoded.trim_end_matches('\r');
        push_line(
            tail,
            match self.cut {
                0 => text.to_owned(),
                cut => format!("{text}（此行过长，已略去后面 {cut} 字节）"),
            },
        );
        self.kept.clear();
        self.cut = 0;
    }

    /// 输出到头了：没有换行符结尾的最后半行也要交上去，什么都没收到时不多出一个空行。
    fn flush_partial(&mut self, tail: &std::sync::Mutex<OutputTail>) {
        if !self.kept.is_empty() {
            self.flush(tail);
        }
    }
}

/// 解码处理器的一行输出，只用于展示与排查。
///
/// JVM 往管道写时用 `native.encoding`，也就是系统 ANSI 代码页（简体中文系统上是 GBK），与
/// `file.encoding` 无关。不先试 UTF-8：GBK 的「目录」恰好是合法 UTF-8。
#[cfg(windows)]
fn decode_output(bytes: &[u8]) -> String {
    decode_code_page(bytes, windows_sys::Win32::Globalization::CP_ACP)
}

#[cfg(not(windows))]
fn decode_output(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// 按代码页解码；非法字节由系统换成替换字符，不让一行读不出就丢掉整段输出。系统不认这个代码页时
/// 退回按 UTF-8 有损解码并记日志：处理器的失败才是要报的错，不能被解码的问题顶替。
#[cfg(windows)]
fn decode_code_page(bytes: &[u8], code_page: u32) -> String {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;

    if bytes.is_empty() {
        return String::new();
    }
    let fall_back = || {
        let err = std::io::Error::last_os_error();
        tracing::warn!(code_page, %err, "按代码页解码处理器输出失败，改按 UTF-8 解码");
        String::from_utf8_lossy(bytes).into_owned()
    };
    let input_len = i32::try_from(bytes.len()).expect("处理器输出的单行长度有上限");
    // SAFETY: 输入指针与长度出自同一切片；输出缓冲传空指针与 0，只询问需要的 UTF-16 长度。
    let needed = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            input_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return fall_back();
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: 输入同上；输出缓冲是刚按 needed 分配的 wide，长度如实告知。
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            input_len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return fall_back();
    }
    wide.truncate(written as usize);
    String::from_utf16_lossy(&wide)
}

fn push_line(tail: &std::sync::Mutex<OutputTail>, line: String) {
    let mut tail = tail.lock().expect("输出缓冲的锁只在追加一行时短暂持有");
    if tail.lines.len() == OUTPUT_TAIL_LINES {
        tail.lines.pop_front();
        tail.dropped += 1;
    }
    tail.lines.push_back(line);
}

/// 处理器子进程的命令骨架（参数由调用方补上）。
///
/// 丢弃即结束：取消宽限期满时安装的 future 会被整个丢弃，子进程不跟着结束的话，java 会在实例锁
/// 已经放开之后继续往共享的 libraries 目录写产物，和紧接着的重试互相踩。不弹控制台：java.exe 是
/// 控制台程序，从没有控制台的启动器里起它，Windows 会给每个处理器开一个黑框，玩家顺手关掉就等于
/// 杀掉处理器。stdout 与 stderr 接成管道，由 [`OutputCapture`] 收集。
pub(crate) fn processor_command(java_path: &Path) -> Command {
    let mut command = Command::new(java_path);
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    configure_no_window(&mut command);
    command
}

#[cfg(windows)]
fn configure_no_window(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn configure_no_window(_command: &mut Command) {}

/// 等子进程退出并返回退出状态；取消令牌先触发时结束它，等它真正退出后返回 `None`。
///
/// 只发结束信号就返回是不够的：调用方随后会释放实例锁，那一刻处理器必须已经不在了。
pub(crate) async fn wait_or_kill(
    child: &mut Child,
    cancel: Option<&CancellationToken>,
) -> std::io::Result<Option<ExitStatus>> {
    let Some(token) = cancel else {
        return child.wait().await.map(Some);
    };
    tokio::select! {
        status = child.wait() => status.map(Some),
        () = token.cancelled() => {
            child.kill().await?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests;
