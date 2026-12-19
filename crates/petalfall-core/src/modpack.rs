//! 整合包导入为新实例。
//!
//! 来源有两种：平台上某整合包的一个版本（先下载到缓存目录），或用户选的本地 `.mrpack` / `.zip`。
//! 导入总是新建一个实例目录 `versions/<实例名>/`，按顺序：
//!
//! 1. 读清单、去掉用户选择跳过的可选文件、校验实例名并查重、确认包里没有文件落在实例自己的版本文件上
//!    （`ensure_pack_spares_instance_files`）、确认原版与加载器要落的版本目录名下不是别的东西
//!    （`Petalfall::ensure_natural_versions_usable`）；CurseForge 包先把全部文件 id 换成下载
//!    地址——有作者禁止第三方分发、（设置打开时）拼出的地址也下不了、用户也还没手动下载认领的文件就在这
//!    一步整体报错，不先装几百 MB 游戏再告诉用户装不完。这一步不动游戏目录（[`Petalfall::prepare_modpack`]），调用方可以在这之后占住实例名再往下走。
//! 2. 核对游戏目录的数据格式记号，把原版与加载器要落的版本目录再查一遍（准备之后可能有实例被改名或移到
//!    那个名字下），原子地建目录（同名即报错），写下带任务 id 的未完成标记（[`Petalfall::import_modpack`]
//!    从这里开始）。
//! 3. 装整合包要求的原版与加载器（与「安装版本」同一条路径，落在它们自然的版本目录里）。这次新落下的目录
//!    记进依赖版本记录，不进实例库；目录原本就在的是玩家的，不记。
//! 4. 在实例目录写一份以实例名为 id 的版本 JSON：有加载器时是加载器 JSON 的副本，原版时只
//!    `inheritsFrom` 原版。启动按 `inheritsFrom` 找客户端 jar，实例目录里不需要 jar。
//! 5. 实例强制隔离：整合包的 Mod 与配置只该出现在这个实例里。
//! 6. 放入认领到的手动下载文件、下载远程文件、解出覆盖文件（覆盖文件在后，作者打进包里的配置压过
//!    下载来的默认值）。
//! 7. 按落盘后的样子记下归属账本（`pack_sync::import_ledger`），写整合包信息，去掉未完成标记。
//!
//! 写下未完成标记之后任何一步失败或取消，导入自己删掉这次建出的实例目录；标记没写下、删不掉或导入的 future
//! 被丢弃时，由调用方经 [`Petalfall::discard_modpack_import`] 再清。名下的目录是不是这次建的只认
//! [`InstanceDirCreated`]，不看未完成标记；建目录时撞上已有目录的，什么都不删。删之前先把已经下好的远程文件留给
//! 下一次导入（`pack_retry`）。
//! 原版与加载器的自然版本目录留着：它们是完整可用的版本，别的实例也可能在用。
//!
//! 进度按步骤报（`CoreEvent::Phase`）。开工时还没读到包（平台整合包要先下载），加载器、有没有要放的文件与覆盖
//! 文件都不知道，只能先按原版包预排一份表（`import_prelude_plan`）；读完包把还没报到的步骤改写成确切的表
//! （`import_plan`），已经报过的拿包、读包两步原样不动。准备与落盘分两步调时，报到哪随准备结果交给落盘一步
//! 接着报，不从头报。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petalfall_download::{
    BatchOptions, BatchPriority, CredentialScope, DownloadCredential, DownloadTask,
};
use petalfall_install::GameLayout;
use petalfall_instance::{
    DiscoveredVersion, IncompleteKind, IncompleteMarker, IsolationOverride, MarkerStore,
    NameViolation, PETALFALL_META_DIR, VERSIONS_DIR, VersionSettings, VersionSettingsStore,
    check_name_format, discover_version,
};
use petalfall_modpack::{
    CurseForgeFileRef, LeftOut, ModrinthFile, OverrideEntry, PackArchive, PackFormat, PackLoader,
    PackLoaderKind, PackManifest, RemoteFiles, SafeRelativePath, SourceFormat,
};
use petalfall_modplatform::{CurseForgeClient, CurseForgeFile, CurseForgeMod, Platform};
use petalfall_version::LoaderKind;
use serde::{Deserialize, Serialize};

use crate::blocked::{BlockedFile, CLAIMS_DIR, ClaimedCopy, PACK_CACHE_DIR, place_claimed};
use crate::data_format::{GameDirCheck, GuardMode};
use crate::download_stage::{DownloadStage, StageHold};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, InstallPhase, emit};
use crate::facade::Petalfall;
use crate::install::LoaderChoice;
use crate::instance_install::{
    MarkerSettlement, PhaseAnnouncer, PhaseCursor, now_millis, template_stage,
};
use crate::instances::java_readable_name;
use crate::modpack_open::{OpenedPack, UnwrappedPack};
use crate::pack_identify::PackOrigin;
use crate::pack_landing::{ProtectedLanding, protected_landing};
use crate::pack_retry::{KeptBatch, KeptFile, game_dir_retry_root};
use crate::pack_sync::hash::{Checksum, ChecksumAlgo, checksum_file};
use crate::pack_sync::import_ledger::{ImportFacts, ImportedFile, build_import_ledger};
use crate::pack_sync::model::PathKey;
use crate::pack_sync::store::FileOrigin;
use crate::resources::{
    curseforge_fallback_url, is_safe_file_name, is_safe_platform_file_name, join_landing,
    task_for_file_url,
};

/// 实例目录里的整合包信息文件名（在启动器元数据目录下）。
pub(crate) const MODPACK_INFO_FILE: &str = "modpack.json";
/// 整合包信息的格式版本；字段不兼容地变化时递增。
pub(crate) const MODPACK_INFO_SCHEMA: u32 = 1;
/// CurseForge 批量接口一次带多少个 id。接口文档没写上限，大整合包有四五百个文件，
/// 分批是为了让单个请求体与响应都保持在常规大小。
const CURSEFORGE_BATCH: usize = 200;
/// 平台整合包的下载缓存放多久还没删就算残留。
const STALE_PACK_CACHE_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

// CurseForge 的资源大类 id（与发现页分类表同一来源：官方分类接口的真实响应）。
const CF_CLASS_RESOURCE_PACKS: u32 = 12;
const CF_CLASS_SHADERS: u32 = 6552;
const CF_CLASS_DATA_PACKS: u32 = 6945;
const CF_CLASS_MODS: u32 = 6;

/// 整合包从哪来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModpackSource {
    /// 平台上的一个整合包版本（Modrinth 版本 id / CurseForge 文件 id）。
    Platform {
        platform: Platform,
        project_id: String,
        version_id: String,
    },
    /// 本地 `.mrpack` / `.zip`。
    File { path: PathBuf },
}

/// 本地整合包文件的预览，供导入前确认。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackPreview {
    pub format: PackFormat,
    pub name: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    /// 导入要下载的远程文件数，与 `remote_bytes` 同一批文件：落点被覆盖层盖住的不算。
    pub remote_files: usize,
    /// 导入后落进 `mods/` 的 Mod 数，与平台摘要同一口径（见 `count_pack_mods`）。
    pub mod_files: usize,
    /// 导入要下载的远程文件总字节数，落点被覆盖层盖住的不算；平台没给齐每个文件的大小时为 `None`。
    pub remote_bytes: Option<u64>,
    /// 包内自带的覆盖文件数。
    pub override_files: usize,
    /// 覆盖文件总字节数。
    pub override_bytes: u64,
    /// 导入后落进 `mods/` 的每个文件，与 `mod_files` 同一口径（`mods.len() == mod_files`）：同一落点只留
    /// 一份、覆盖层胜出，按路径不分大小写排序。
    pub mods: Vec<PackModEntry>,
    /// 不直接落进 `mods/` 的可选远程文件（资源包、光影、配置等），排序同上。
    pub optional_extras: Vec<PackModEntry>,
    /// 覆盖层里随包自带的全部 jar，不限 `mods/`（口径见 `bundled_jars`）；`mods` 里覆盖层的那几项也在其中。
    pub bundled_jars: Vec<BundledJar>,
    /// 作者不允许启动器直接下载、（设置打开时）拼出的 CDN 地址也下不了、暂存位里也还没有校验通过的副本的
    /// 文件：导入前要用户手动下载。
    pub blocked_files: Vec<BlockedFile>,
    /// 包里写着、导入时不采用的内容（JVM 参数、启动命令、服务器自动更新地址、装不了的组件）。
    pub left_out: Vec<LeftOut>,
}

/// 覆盖层里随包自带的一个 jar（任意深度、按落点去重，上层胜出），未经平台验证。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledJar {
    /// 相对实例目录、正斜杠的落点。
    pub path: String,
    /// 解压后的字节数。
    pub size: u64,
    /// 落点直接在 mods/ 下：加载器会加载它。
    pub loaded: bool,
}

/// 整合包里的一个文件从哪来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackFileOrigin {
    /// 清单里的远程文件，导入时下载。
    Remote,
    /// 包里自带的覆盖文件。
    Override,
}

/// 整合包里的一个文件导入时怎么拿到。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackFileAvailability {
    /// 启动器直接下载。
    Download,
    /// 包里自带。
    Bundled,
    /// 作者不允许启动器直接下载，要用户手动下载。
    Blocked,
    /// 受限文件，但已经从下载文件夹认领到了校验通过的副本。
    Claimed,
}

/// 预览里列出的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackModEntry {
    /// 相对实例目录的落点，正斜杠分隔。
    pub path: String,
    pub file_name: String,
    pub origin: PackFileOrigin,
    /// 可选文件（mrpack 里 `env.client` 为 `optional`），导入时可以跳过。
    pub optional: bool,
    /// CurseForge 远程文件的工程与文件 id；Modrinth 文件与覆盖文件为 `None`。
    pub project_id: Option<u32>,
    pub file_id: Option<u32>,
    pub availability: PackFileAvailability,
}

/// 导入时用户的选择。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSelection {
    /// 跳过不装的可选文件，取清单里的落点写法。
    #[serde(default)]
    pub excluded_optional: Vec<String>,
    /// 平台链接片段要求的包文件 SHA-512 前缀（小写十六进制）；下载完成后核对，不符则中止导入。
    #[serde(default)]
    pub expected_pack_hash: Option<String>,
}

/// 落点是否直接在 `mods/` 下（加载器只读这一层）。`key` 已转小写。
fn directly_in_mods(key: &str) -> bool {
    key.strip_prefix("mods/")
        .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// 整合包导入后落进 `mods/` 的 Mod 数，平台摘要与本地预览都用它：清单里落点直接在 `mods/` 下的远程
/// 文件（CurseForge 是工程大类为 Mod 的那些），加上覆盖层里直接在 `mods/` 下的 `.jar`。
///
/// 覆盖层的 `mods/` 里常带说明与配置，所以只认 `.jar`；子目录里的文件加载器不读，也不算。同一落点只算
/// 一次：覆盖文件会盖掉同名的下载文件，叠起来的几层覆盖也只留一份。比较不分大小写，与 Windows 上落盘
/// 的结果一致。`overrides` 给去掉覆盖层前缀之后、相对实例目录的路径。
pub(crate) fn count_pack_mods<'a>(
    remote: impl IntoIterator<Item = &'a str>,
    overrides: impl IntoIterator<Item = &'a str>,
) -> usize {
    let mut landed: HashSet<String> = HashSet::new();
    for path in remote {
        let key = path.to_lowercase();
        if directly_in_mods(&key) {
            landed.insert(key);
        }
    }
    for path in overrides {
        let key = path.to_lowercase();
        if directly_in_mods(&key) && key.ends_with(".jar") {
            landed.insert(key);
        }
    }
    landed.len()
}

/// 覆盖层里随包自带的 jar，平台摘要与本地预览都用它：落点小写后以 `.jar` 结尾的覆盖文件，不论深度，按落点
/// 不分大小写排序。`mods/` 之外的 jar 加载器不读，但同样未经平台验证、会落进实例目录，所以一并列出。
/// `overrides` 给已按层去重的覆盖文件：去掉覆盖层前缀之后的落点与解压后的字节数。
pub(crate) fn bundled_jars<'a>(
    overrides: impl IntoIterator<Item = (&'a str, u64)>,
) -> Vec<BundledJar> {
    let mut jars: Vec<BundledJar> = overrides
        .into_iter()
        .filter_map(|(path, size)| {
            let key = path.to_lowercase();
            key.ends_with(".jar").then(|| BundledJar {
                path: path.to_owned(),
                size,
                loaded: directly_in_mods(&key),
            })
        })
        .collect();
    jars.sort_by_cached_key(|jar| jar.path.to_lowercase());
    jars
}

/// 一次整合包导入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackInstallOutcome {
    /// 新实例的版本 id（即实例名）。
    pub version_id: String,
    /// 新实例目录。
    pub version_dir: PathBuf,
    /// 写进实例的整合包信息。
    pub modpack: InstanceModpack,
    /// 没下完、先放过的资源文件数，启动前会再补。
    pub missing_assets: usize,
}

/// 实例里记下的整合包信息（`<实例>/<元数据目录>/modpack.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceModpack {
    pub schema: u32,
    pub format: PackFormat,
    /// 平台、工程与版本：从平台装来的，或本地文件按内容认出来的；认不出的本地文件都为 `None`。
    pub platform: Option<Platform>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    /// 整合包自己的名字与版本（实例名可以被用户改成别的）。
    pub name: String,
    pub version: Option<String>,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub remote_files: usize,
    pub override_files: usize,
    /// 导入完成的时刻（Unix 秒）。
    pub installed_at: u64,
    /// 作者写的推荐内存（MiB），自动内存按它估算。早于这一项的记录与没写推荐值的包都没有，所以缺省为 `None`；
    /// 是 `None` 时不写出，旧版落樱读新记录不受影响。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_ram_mb: Option<u32>,
    /// 包本身的格式不是平台的两种（MCBBS、HMCL、MultiMC）时记下它，`format` 只是导入时借用的形状。早于这一项的
    /// 记录与平台格式的包都没有，缺省为 `None`、不写出。旧版落樱只在认出平台来源与就地更新时重写这份记录：
    /// HMCL、MultiMC 的包两样都碰不上；有 CurseForge 来源的 MCBBS 包经旧版本就地更新会丢掉这一项，丢了只是诊断包
    /// 改写成 CurseForge 格式，所以不为它加数据格式号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_format: Option<SourceFormat>,
}

/// 校验导入得到的新实例的名字（不查重），返回去掉首尾空白后的名字。规则与新建、改名是同一套；导入的实例一律隔离，
/// 名字总落在交给 Java 的路径上，Java 读不了的不收。
pub fn validate_instance_name(raw: &str) -> std::result::Result<String, NameViolation> {
    let name = raw.trim();
    check_name_format(name)?;
    java_readable_name(name)?;
    Ok(name.to_owned())
}

/// 读实例里的整合包信息；不是从整合包导入的实例返回 `None`。
pub async fn read_instance_modpack(version_dir: &Path) -> Result<Option<InstanceModpack>> {
    let path = version_dir.join(PETALFALL_META_DIR).join(MODPACK_INFO_FILE);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| CoreError::JsonFileInvalid { path, source })
}

/// 把整合包信息原子地写进实例（`<实例>/<元数据目录>/modpack.json`）。导入写第一份，就地更新改写它。
pub(crate) async fn write_instance_modpack(
    version_dir: &Path,
    info: &InstanceModpack,
) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(info).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(
        version_dir.join(PETALFALL_META_DIR).join(MODPACK_INFO_FILE),
        &bytes,
    )
    .await?;
    Ok(())
}

/// 一个要下载的远程文件；Modrinth 清单可以给多个地址，前一个失败换下一个。
#[derive(Debug)]
pub(crate) struct RemoteDownload {
    pub(crate) task: DownloadTask,
    pub(crate) fallbacks: Vec<String>,
}

/// 清单里一个会落进实例的远程文件（下载的与认领复制的都算）：落点与平台声明的校验值、大小，CurseForge 另有工程号与
/// 文件号。导入落盘后按它建账，不为远程文件再读一遍盘。
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteLanding {
    path: SafeRelativePath,
    sha1: Option<String>,
    sha512: Option<String>,
    size: Option<u64>,
    curseforge: Option<CurseForgeFileRef>,
}

impl RemoteLanding {
    fn modrinth(file: &ModrinthFile) -> Self {
        Self {
            path: file.path.clone(),
            sha1: Some(file.sha1.clone()),
            sha512: file.sha512.clone(),
            size: Some(file.size),
            curseforge: None,
        }
    }

    /// 账本只收过得了整合包路径校验的落点。CurseForge 的文件名只按平台文件名的规则查过，个别名字（新系统上能落盘
    /// 的设备名）过不了这一道：照常导入，不入账，就地更新也就不碰它。
    fn curseforge(reference: &CurseForgeFileRef, file: &CurseForgeFile, sub: &str) -> Option<Self> {
        let landing = join_landing(sub, &file.file_name);
        let path = match SafeRelativePath::new(landing.as_str()) {
            Ok(path) => path,
            Err(err) => {
                tracing::warn!(%landing, error = %err, "整合包文件的落点过不了路径校验，不记进归属账本");
                return None;
            }
        };
        Some(Self {
            path,
            sha1: file.sha1().map(str::to_owned),
            sha512: None,
            size: file.file_length,
            curseforge: Some(*reference),
        })
    }
}

/// 准备好、还没落盘的一次整合包导入：包已在本地、清单已读、实例名已定并查过重，游戏目录还没动。
///
/// 导入拆成准备与落盘两步，是为了让调用方在实例名定下之后、建目录之前占住这个名字：平台整合包
/// 要先下载下来才读得到清单里的名字，而目录一旦建出来，启动、改名、删除就都能看见它。
#[derive(Debug)]
pub struct PreparedModpack {
    origin: PackOrigin,
    name: String,
    pack_path: PathBuf,
    archive: PackArchive,
    /// 覆盖文件从哪个文件里解，见 [`OpenedPack`]；带启动器的压缩包取出的里层包随 `unwrapped` 留到导入结束。
    overrides_from: PathBuf,
    unwrapped: Option<UnwrappedPack>,
    remote: Vec<RemoteDownload>,
    /// 认领到暂存位的受限文件：导入时复制进实例，不下载。
    claimed: Vec<ClaimedCopy>,
    /// 上面两类文件的落点与声明的校验值，建账用。
    remote_landed: Vec<RemoteLanding>,
    /// 平台整合包下载到的缓存，见 [`PackCache`]；本地文件与认领到的手动下载副本为 `None`。
    cache: Option<PackCache>,
    /// 步骤报到了哪，表已改写成确切的：落盘一步接着报，前端看到的是同一个任务的下一步。
    phases: PhaseCursor,
    /// 落盘一步建出实例目录时置位，见 [`InstanceDirCreated`]。
    dir_created: InstanceDirCreated,
}

/// 这次导入有没有建出实例目录。准备结果交给落盘一步之前先取一份（[`PreparedModpack::dir_created`]）。
///
/// 导入失败或被放弃之后，调用方要按实例名清掉半成品（[`Petalfall::discard_modpack_import`]）。名字查过重、
/// 占住了，也不等于名下的目录就是这次建的：Windows 上同一个目录可以有不止一个名字（生成 8.3 短名的卷上，
/// `ALLTHE~1` 指向「All the Mods 10」；文件系统把「Σ」与「σ」折叠成同一个字母，查重按整串小写比却认不出
/// 词尾的那一个），按目录列表查重看不出来，建目录时才撞上；查重与建目录之间，别的程序也可能抢先建出同名
/// 目录。所以清理只认这个记号：建目录那一步成功才置位，没置位时名下的目录是别人的，一个字节都不能动。
///
/// 置了位也不等于名下的目录永远是这次的：导入失败时自己会把建出来的目录删掉，删成了就再记一笔。那之后名下
/// 再出现的目录是别人的（别的命令把实例改名或移到了这个名字的另一种写法下，或别的程序建的），同样不能动。
///
/// 目录里下载了哪些文件也登记在这里（`track_downloads`）：导入的 future 被丢弃之后，来清理的调用方凭它在删目录
/// 之前把已经下好的留给下一次。
#[derive(Debug, Clone, Default)]
pub struct InstanceDirCreated(Arc<ImportedDir>);

#[derive(Debug, Default)]
struct ImportedDir {
    state: AtomicU8,
    downloads: OnceLock<Arc<KeptBatch>>,
}

/// 建出来了，还没有被导入自己删掉：名下的目录是这次导入的半成品。
const DIR_CREATED: u8 = 1;
/// 建出来过，导入自己的失败路径已经把它删掉。
const DIR_REMOVED_BY_IMPORT: u8 = 2;

impl InstanceDirCreated {
    /// 实例目录是不是这次导入建出来的（后来有没有被导入自己删掉不论）。
    pub fn get(&self) -> bool {
        self.0.state.load(Ordering::SeqCst) != 0
    }

    fn set(&self) {
        self.0.state.store(DIR_CREATED, Ordering::SeqCst);
    }

    pub(crate) fn set_removed_by_import(&self) {
        self.0.state.store(DIR_REMOVED_BY_IMPORT, Ordering::SeqCst);
    }

    fn removed_by_import(&self) -> bool {
        self.0.state.load(Ordering::SeqCst) == DIR_REMOVED_BY_IMPORT
    }

    /// 一次导入只走到下载一步一次，登记也只有一次。
    pub(crate) fn track_downloads(&self, batch: KeptBatch) -> Arc<KeptBatch> {
        self.0.downloads.get_or_init(|| Arc::new(batch)).clone()
    }

    pub(crate) fn downloads(&self) -> Option<Arc<KeptBatch>> {
        self.0.downloads.get().cloned()
    }
}

/// [`Petalfall::discard_modpack_import`] 清理的结果。前两种都说明这次导入建出过实例目录、它的半成品现在已经
/// 不在，调用方接着清配置里对这个名字的引用；第三种什么都没动，引用也不该动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardedImport {
    /// 这次导入建的实例目录还留着（导入的 future 被丢弃了，或导入自己没删掉），已经删掉。
    Removed,
    /// 这次导入建过实例目录，它已经不在：导入自己的失败路径删掉了（这时不再看盘，名下后来出现的目录不是
    /// 这次的），或来清的时候名下已经没有目录。
    AlreadyGone,
    /// 这次导入没建出实例目录：名下有没有目录都与它无关，没有查也没有动。
    NotCreated,
}

/// 清单里的远程文件准备成的样子：要下载的，与认领到暂存位、直接复制的；`landed` 是这两类文件的落点与声明的
/// 校验值（落点被覆盖层盖住的文件两类都不进，也不在其中）。
#[derive(Debug, Default)]
struct RemotePlan {
    downloads: Vec<RemoteDownload>,
    claimed: Vec<ClaimedCopy>,
    landed: Vec<RemoteLanding>,
}

impl PreparedModpack {
    /// 导入后的实例名（也是版本 id）。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 导入要写的自然版本目录：先是导入出的实例将继承的原版（客户端 jar 与 natives 所在），有加载器时再加
    /// 加载器版本。实例 JSON 是加载器 JSON 的副本，它的 `inheritsFrom` 就是这个原版，写出来之前要读加载器目录。
    /// 调用方据此在导入期间占住它们，不必等实例 JSON 写出来再扫。
    pub fn natural_versions(&self) -> Vec<String> {
        natural_versions(&self.archive.manifest)
    }

    /// 落盘一步有没有建出实例目录的记号。导入的 future 可能被丢弃，调用方要在交出准备结果之前取走这一份，
    /// 之后才知道名下的目录该不该由自己清。
    pub fn dir_created(&self) -> InstanceDirCreated {
        self.dir_created.clone()
    }

    /// 不导入了（调用方占不到实例名之类）：平台整合包留进重试位、删掉这次的缓存目录，本地文件不动。
    pub async fn discard(self) {
        if let Some(cache) = &self.cache {
            cache.keep_for_retry().await;
        }
    }
}

fn natural_versions(manifest: &PackManifest) -> Vec<String> {
    natural_versions_of(&manifest.minecraft, manifest.loader.as_ref())
}

/// 一个游戏版本加一个加载器装出来的自然版本目录：先原版，有加载器时再加加载器版本。整合包导入、
/// 从其他启动器导入与就地更新共用这一口径。
pub(crate) fn natural_versions_of(minecraft: &str, loader: Option<&PackLoader>) -> Vec<String> {
    let mut versions = vec![minecraft.to_owned()];
    if let Some(loader) = loader {
        versions.push(loader_choice(loader.kind).natural_version_id(
            minecraft,
            strip_minecraft_prefix(&loader.version, minecraft),
        ));
    }
    versions
}

/// 拿到包与读包两步。读包之前就要报，预排的表与确切的表在这一段必须相同，两张表都从这里起头。
fn pack_phases(source: &ModpackSource) -> Vec<InstallPhase> {
    let mut plan = Vec::new();
    if matches!(source, ModpackSource::Platform { .. }) {
        plan.push(InstallPhase::ModpackDownload);
    }
    plan.push(InstallPhase::ModpackRead);
    plan
}

/// 开工时预排的步骤表：包还没读，加载器不知道，先按原版包排，下载所需文件之后算上解覆盖文件。读完包由
/// [`import_plan`] 改写成确切的。
fn import_prelude_plan(source: &ModpackSource) -> Vec<InstallPhase> {
    use InstallPhase::*;
    let mut plan = pack_phases(source);
    plan.extend([Downloads, ModpackOverrides]);
    plan
}

/// 读完包之后确切的步骤表。游戏本体、加载器与整合包的文件合成一步下载，Forge / NeoForge 再排队、执行安装器，
/// 见 [`base_install_phases`]；没有元数据一步：清单在下载那一步里与 Mod 同时取。新建实例的表（`install_plan`）
/// 不能照搬：那里有元数据，Forge / NeoForge 末尾还有 Verify。包里没有覆盖文件、配置没开默认设置时，对应的一步
/// 不排，免得前端画出一步永远走不到的步骤。
fn import_plan(
    source: &ModpackSource,
    loader: Option<PackLoaderKind>,
    has_overrides: bool,
    template: bool,
) -> Vec<InstallPhase> {
    use InstallPhase::*;
    let mut plan = pack_phases(source);
    plan.extend(
        base_install_phases(loader)
            .into_iter()
            .filter(|phase| *phase != Metadata),
    );
    if has_overrides {
        plan.push(ModpackOverrides);
    }
    if template {
        plan.push(Template);
    }
    plan
}

/// 装原版与加载器的各步：元数据，下载所需文件（游戏本体、加载器、Java 与同时下的别的文件合成一步），Forge /
/// NeoForge 再排队、执行安装器。整合包导入、从其他启动器导入、签名订阅与就地更新换加载器共用这一段。
pub(crate) fn base_install_phases(loader: Option<PackLoaderKind>) -> Vec<InstallPhase> {
    use InstallPhase::*;
    let mut plan = vec![Metadata, Downloads];
    if let Some(PackLoaderKind::Forge | PackLoaderKind::NeoForge) = loader {
        plan.extend([LoaderQueue, LoaderProcessors]);
    }
    plan
}

/// 平台整合包这次下载到的缓存目录，与同一个平台版本的重试位。
///
/// 目录只属于这一次导入：同一个版本同时导入两次时，先结束的一路删目录不能动另一路手里的包。导入成了包就没用了，
/// 连目录删掉；没成（准备或落盘哪一步失败、取消，或调用方放弃）时用户多半会重试，包先挪进重试位再删目录，下一次
/// 导入同一个版本时挪回来（[`PackCache::take_parked`]），不用把几十上百 MB 再下一遍。重试位没人来取时由
/// [`sweep_stale_pack_caches`] 按七天清掉，启动时（[`Petalfall::sweep_pack_caches`]）与每次下载平台整合包时各清一次。
#[derive(Debug)]
struct PackCache {
    dir: PathBuf,
    file_name: String,
    retry: PathBuf,
}

impl PackCache {
    /// 包下载到哪：这次的目录下、平台给的文件名。
    fn pack(&self) -> PathBuf {
        self.dir.join(&self.file_name)
    }

    async fn remove(&self) {
        remove_pack_cache(Some(&self.dir)).await;
    }

    /// 重试位里有上一次导入同一个版本没成时留下的包，就挪到这次的下载落点，返回挪到了没有。
    ///
    /// 挪到了也不等于能用：照常交给下载引擎，引擎按平台给的大小与哈希核对，对得上才不再下载，对不上照常重下。
    /// 挪是原子的，同一个版本同时开几次导入也只有一路拿得到，各路仍只动自己的目录；包挪进的是这次新建的目录，
    /// 目录的修改时间是此刻，清残留不会把正在用的它当成老目录。取不到只是要重新下载，留日志即可。
    async fn take_parked(&self) -> bool {
        let taken = async {
            tokio::fs::create_dir_all(&self.dir).await?;
            tokio::fs::rename(self.retry.join(&self.file_name), self.pack()).await
        }
        .await;
        match taken {
            Ok(()) => {
                // 重试位只放这一个包，取走就空了。别的导入恰好往里放包时删不掉，留给它。
                if let Err(err) = tokio::fs::remove_dir(&self.retry).await
                    && !matches!(
                        err.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                    )
                {
                    tracing::warn!(dir = %self.retry.display(), error = %err, "整合包重试位没能删除");
                }
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => {
                tracing::warn!(retry = %self.retry.display(), dir = %self.dir.display(), error = %err, "没能取回上次下好的整合包，重新下载");
                false
            }
        }
    }

    /// 挪不进重试位只是下一次要重新下载，不影响这次的结局，留日志即可。重试位里已有同名的包（另一路导入同一个
    /// 版本也没成）时盖掉它：两份都是按平台给的大小与哈希下完的同一个文件。
    async fn keep_for_retry(&self) {
        let parked = async {
            tokio::fs::create_dir_all(&self.retry).await?;
            tokio::fs::rename(self.pack(), self.retry.join(&self.file_name)).await
        }
        .await;
        if let Err(err) = parked {
            tracing::warn!(dir = %self.dir.display(), retry = %self.retry.display(), error = %err, "下好的整合包没能留进重试位，下一次导入要重新下载");
        }
        self.remove().await;
    }
}

/// 下载来的包只是导入的中间产物；删不掉不影响任何实例，留日志即可。下载在建目录之前就失败时目录不存在。
async fn remove_pack_cache(dir: Option<&Path>) {
    let Some(dir) = dir else {
        return;
    };
    if let Err(err) = tokio::fs::remove_dir_all(dir).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), error = %err, "整合包下载缓存未能删除");
    }
}

/// 核对整合包文件的 SHA-512 前缀是否与平台链接片段一致；不符报 [`CoreError::PackHashMismatch`]。
async fn verify_pack_hash_prefix(pack_path: &Path, expected: &str) -> Result<()> {
    let expected = expected.trim().to_ascii_lowercase();
    let actual_sha512 = petalfall_base::fs::sha512_hex(pack_path).await?;
    let actual = crate::pack_link::pack_hash_prefix(&actual_sha512);
    if expected != actual {
        return Err(CoreError::PackHashMismatch { expected, actual });
    }
    Ok(())
}

/// 清掉下载缓存根下的残留，认领暂存位不动。
///
/// 导入结束后缓存就删了；进程被杀、或取消宽限期满丢弃了导入，目录会留下来，而它只属于那一次导入，不会再有
/// 人接手。比 [`STALE_PACK_CACHE_AGE`] 老的才算残留：再慢的导入也用不了这么久，不会删到别的导入手里的包。
/// 导入没成时留进重试位的包（见 [`PackCache`]）与下好的文件（见 `pack_retry`）同一口径：最后一次动它之后七天没人
/// 来取，就不再留。
/// 与删缓存同理，清不掉不影响导入，留日志即可。
async fn sweep_stale_pack_caches(root: &Path, now: SystemTime) {
    let mut entries = match tokio::fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            tracing::warn!(dir = %root.display(), error = %err, "读不了整合包下载缓存目录，这次不清残留");
            return;
        }
    };
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(dir = %root.display(), error = %err, "读不了整合包下载缓存目录，这次不清残留");
                return;
            }
        };
        if entry.file_name() == CLAIMS_DIR {
            continue;
        }
        let dir = entry.path();
        let stale = match entry.metadata().await.and_then(|meta| meta.modified()) {
            Ok(modified) => now
                .duration_since(modified)
                .is_ok_and(|age| age > STALE_PACK_CACHE_AGE),
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "读不了残留缓存的修改时间，留着");
                false
            }
        };
        if stale {
            remove_pack_cache(Some(&dir)).await;
        }
    }
}

impl Petalfall {
    /// 预览本地整合包文件：只读清单与条目表，不解压覆盖文件（带启动器的压缩包要先取出里层的包，读完即删，见
    /// [`OpenedPack`]）。CurseForge 清单有远程文件时要问两个批量接口才
    /// 数得出 Mod、算得出下载量（导入同样要问），没配 API key 或断网时与导入报同样的错。
    ///
    /// CurseForge 包里没给下载地址的文件逐个问 download-url 端点，设置 `download_restricted_curseforge_files`
    /// 打开时端点也不给的再拼 CDN 地址探测（能下的导入时直接下载，不列），都拿不到地址的列进
    /// `blocked_files`，暂存位里已有校验通过副本的记为已认领，落点被覆盖层盖住的不用下载、也不列。受限文件
    /// 不让预览失败：用户要在这一步就看到要手动下载哪些；探测本身出错（网络不通、CDN 回 5xx）照常报错。
    pub async fn preview_modpack_file(&self, path: &Path) -> Result<ModpackPreview> {
        let OpenedPack { archive, .. } = self.open_pack_file(path).await?;
        let remote = self
            .remote_facts(&archive.manifest.remote, BlockedProbe::Probe)
            .await?;
        let covered = override_landings(&archive);
        let mut claimed = HashSet::new();
        let mut blocked = Vec::new();
        for item in remote.entries.iter().filter_map(|e| e.blocked.as_ref()) {
            if covered.contains(&item.destination.to_lowercase()) {
                continue;
            }
            if self.claimed_copy(item).await?.is_some() {
                claimed.insert(item.file_id);
            } else {
                blocked.push(item.clone());
            }
        }
        Ok(preview_of(&archive, remote, &claimed, blocked))
    }

    /// 把整合包导入为新实例：[`Petalfall::prepare_modpack`] 之后紧接 [`Petalfall::import_modpack`]。
    /// 需要在建目录前占住实例名的调用方分开调用这两步。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，平台整合包
    /// 也不下载。
    pub async fn install_modpack(
        &self,
        source: &ModpackSource,
        name: Option<&str>,
        selection: &ImportSelection,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ModpackInstallOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let prepared = self
            .prepare_modpack(source, name, selection, events)
            .await?;
        self.import_modpack(prepared, task_id, events).await
    }

    /// 导入的第一步：拿到整合包（平台整合包先下载到缓存目录）、读清单、去掉 `selection` 里跳过的可选
    /// 文件、定下实例名并查重，把远程文件换成下载任务（落点被覆盖层盖住的不下载；CurseForge 禁止分发的文件在
    /// 设置打开时先拼 CDN 地址探测，能下就直接下载；还拿不到、又没认领到副本的文件在这里整体报错，认领到的
    /// 改为从暂存位复制）。
    /// `name` 缺省用整合包自己的名字。本地文件另向平台问一次它是哪个版本（见 `pack_identify`），问不成不影响导入。
    ///
    /// 步骤报到读包为止；读完包把步骤表改写成确切的，报到哪随准备结果交给落盘一步接着报。
    ///
    /// 不动游戏目录。之后交给 [`Petalfall::import_modpack`]，不导入了就 [`PreparedModpack::discard`]。
    pub async fn prepare_modpack(
        &self,
        source: &ModpackSource,
        name: Option<&str>,
        selection: &ImportSelection,
        events: Option<&EventSink>,
    ) -> Result<PreparedModpack> {
        let announcer = PhaseAnnouncer::new(events, import_prelude_plan(source));
        let (pack_path, cache) = match source {
            ModpackSource::File { path } => (path.clone(), None),
            ModpackSource::Platform {
                platform,
                project_id,
                version_id,
            } => {
                // 用认领到的手动下载副本时这一步也照报：表是读包之前排的，这一步瞬间就过去。
                announcer.enter(InstallPhase::ModpackDownload);
                self.download_platform_pack(*platform, project_id, version_id, events)
                    .await?
            }
        };
        if let Some(expected) = selection.expected_pack_hash.as_deref()
            && let Err(err) = verify_pack_hash_prefix(&pack_path, expected).await
        {
            // 不留给重试：链接要的不是平台上这个版本的包，拿同一个链接重试照样对不上，留着只占地方。
            if let Some(cache) = &cache {
                cache.remove().await;
            }
            return Err(err);
        }
        announcer.enter(InstallPhase::ModpackRead);
        match self
            .read_prepared(source, name, selection, &pack_path, events)
            .await
        {
            Ok((name, opened, remote)) => {
                let OpenedPack {
                    archive,
                    overrides_from,
                    unwrapped,
                } = opened;
                let origin = self
                    .pack_origin(
                        source,
                        archive.manifest.format,
                        archive.manifest.source_format,
                    )
                    .await?;
                let phases = announcer.revise(import_plan(
                    source,
                    archive.manifest.loader.as_ref().map(|loader| loader.kind),
                    !archive.overrides.is_empty(),
                    self.config().new_instance_template,
                ));
                Ok(PreparedModpack {
                    origin,
                    name,
                    pack_path,
                    archive,
                    overrides_from,
                    unwrapped,
                    remote: remote.downloads,
                    claimed: remote.claimed,
                    remote_landed: remote.landed,
                    cache,
                    phases,
                    dir_created: InstanceDirCreated::default(),
                })
            }
            Err(err) => {
                if let Some(cache) = &cache {
                    cache.keep_for_retry().await;
                }
                Err(err)
            }
        }
    }

    /// 导入的第二步：建实例目录、写下带 `task_id` 的未完成标记，装游戏与加载器、下载远程文件、
    /// 解出覆盖文件、写整合包信息。写下标记之后任何一步失败都删掉这个实例目录，删之前把已经下好的远程文件留进
    /// 重试位，下一次导入先取回来、只补没下完的（见 `pack_retry`）；目录建成了、标记却没写下，
    /// 任务被强行放弃（future 被丢弃），或这里删不掉时，目录还留着，由调用方经
    /// [`Petalfall::discard_modpack_import`] 再清一次。平台整合包的下载缓存目录不论成败都删掉，没成时包先留进
    /// 重试位（见 [`PackCache`]）。步骤接着准备一步报到的地方往下报。
    ///
    /// 实例目录由这一步原子地建出来，名下已经有目录就报重名、什么都不动；建成时置位准备结果带的
    /// [`InstanceDirCreated`]，调用方凭它判断名下的目录是不是这次建的。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，不下载、
    /// 不建实例目录。游戏目录原本不在时，建好 `versions/` 就补写记号，之后才建实例目录、落任何数据。
    pub async fn import_modpack(
        &self,
        prepared: PreparedModpack,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ModpackInstallOutcome> {
        let PreparedModpack {
            origin,
            name,
            pack_path,
            archive,
            overrides_from,
            // 取出的里层包要用到覆盖文件解完，函数结束时才删。
            unwrapped: _unwrapped,
            remote,
            claimed,
            remote_landed,
            cache,
            phases,
            dir_created,
        } = prepared;
        let announcer = PhaseAnnouncer::resume(events, phases);
        let outcome = self
            .import_into_new_dir(
                &archive,
                &pack_path,
                &overrides_from,
                &origin,
                name,
                RemotePlan {
                    downloads: remote,
                    claimed,
                    landed: remote_landed,
                },
                &dir_created,
                task_id,
                &announcer,
                events,
            )
            .await;
        if let Some(cache) = &cache {
            match &outcome {
                Ok(_) => cache.remove().await,
                Err(_) => cache.keep_for_retry().await,
            }
        }
        outcome
    }

    /// 删掉一次没成的导入留下的实例目录 `versions/<name>`，结果分三种，见 [`DiscardedImport`]。
    ///
    /// 目录是不是这次导入建的只认 `created`（[`PreparedModpack::dir_created`]）：没置位就立刻返回
    /// [`DiscardedImport::NotCreated`]，游戏目录不核对、名字不校验、盘上什么都不看。调用方占住了名字、查过重也
    /// 不够，见 [`InstanceDirCreated`]。导入自己已经把目录删掉的，同样立刻返回
    /// [`DiscardedImport::AlreadyGone`]、不看盘：从它删掉到这里之间，名下再出现的目录不是这次的，而占住名字的
    /// 守卫按名字的字面比，挡不住名字的另一种写法。不看未完成标记：标记可能还没来得及写下，也可能读不出来，
    /// 按标记找会漏掉这两种半成品。
    ///
    /// 只处理文件，配置里对这个名字的引用不在这里清：导入跑在门面快照上，这里改了配置也到不了门面。半成品目录在的
    /// 时候侧栏固定的校验认这个名字，配置里也可能本来就留着同名的旧固定，所以返回 [`DiscardedImport::Removed`]
    /// 或 [`DiscardedImport::AlreadyGone`] 之后，调用方要趁还占着这个名字，在门面上经
    /// [`Petalfall::forget_moved_instance`] 按导入所在的游戏目录清掉（导入途中当前目录可能已经切走），否则之后
    /// 再建或再导入同名实例时它一出现就是已固定。返回 [`DiscardedImport::NotCreated`] 时名下的目录与这些引用都是
    /// 别人的，不清；返回错误时半成品还在、仍列在实例库里，引用也不清。
    ///
    /// 删之前先把已经下好的远程文件留进重试位，与导入自己的失败路径同一做法。
    ///
    /// 记号停在「建了」时，动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、
    /// 记号读不懂时报错，什么都不删。
    pub async fn discard_modpack_import(
        &self,
        name: &str,
        created: &InstanceDirCreated,
    ) -> Result<DiscardedImport> {
        // 放在最前面：没置位时连报错都不该有，调用方拿到错误会去改写名下那个目录的未完成标记。
        if !created.get() {
            return Ok(DiscardedImport::NotCreated);
        }
        if created.removed_by_import() {
            return Ok(DiscardedImport::AlreadyGone);
        }
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.instance_dir(name)?;
        match tokio::fs::metadata(&dir).await {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(DiscardedImport::AlreadyGone),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(DiscardedImport::AlreadyGone);
            }
            Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
        }
        self.keep_downloads(created).await;
        remove_instance_dir(&dir).await?;
        Ok(DiscardedImport::Removed)
    }

    /// 半成品删不掉时（文件被占用）把它的未完成标记落成这次导入的结局：否则标记一直停在进行中，
    /// 列表里看不出导入其实已经结束。保留原标记的开始时刻；原标记读不出来时取此刻，新标记覆盖它。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，标记不动。
    pub async fn settle_modpack_import(
        &self,
        name: &str,
        task_id: &str,
        settlement: MarkerSettlement,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.instance_dir(name)?;
        let started_at = match MarkerStore::for_version_dir(&dir).load().await {
            Ok(Some(marker)) => marker.started_at,
            Ok(None) => now_millis(),
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "导入半成品的未完成标记读不出来，改写一份新的");
                now_millis()
            }
        };
        let marker = IncompleteMarker::pending(
            IncompleteKind::Modpack {
                task_id: task_id.to_owned(),
            },
            started_at,
        );
        self.settle_instance_marker(name, marker, settlement).await
    }

    /// 读清单、去掉跳过的可选文件、定实例名并查重、把远程文件换成下载任务。
    async fn read_prepared(
        &self,
        source: &ModpackSource,
        name: Option<&str>,
        selection: &ImportSelection,
        pack_path: &Path,
        events: Option<&EventSink>,
    ) -> Result<(String, OpenedPack, RemotePlan)> {
        let mut opened = self.open_pack_file(pack_path).await?;
        let skipped = opened
            .archive
            .manifest
            .remote
            .exclude_optional(&selection.excluded_optional)?;
        let archive = &opened.archive;
        let manifest = &archive.manifest;
        let requested = name.unwrap_or(&manifest.name);
        let name = validate_instance_name(requested).map_err(|rule| name_error(requested, rule))?;
        if name.eq_ignore_ascii_case(&manifest.minecraft) {
            return Err(name_error(&name, NameViolation::Duplicate));
        }
        self.ensure_modpack_name_free(&name).await?;
        ensure_pack_spares_instance_files(&self.layout(), &name, archive)?;
        self.ensure_natural_versions_usable(&manifest.minecraft, manifest.loader.as_ref())
            .await?;
        let version_dir = self.game_dir().join(VERSIONS_DIR).join(&name);

        emit(
            events,
            CoreEvent::stage(format!(
                "读取整合包 {}：{} 个远程文件，{} 个覆盖文件",
                manifest.name,
                manifest.remote.len(),
                archive.overrides.len()
            )),
        );
        let remote = self
            .remote_downloads(&manifest.remote, &override_landings(archive), &version_dir)
            .await?;
        tracing::debug!(%name, ?source, remote = remote.downloads.len(), claimed = remote.claimed.len(), skipped, "整合包导入已准备好");
        Ok((name, opened, remote))
    }

    /// 整合包要用的原版与加载器装在各自的自然版本目录里（[`natural_versions`]）。那个名字下已经有一个别的版本时
    /// 不能导入：安装会把它的版本 JSON 换成原版或那个加载器的。玩家给一个装了加载器的实例起了游戏版本号当名字
    /// （别的启动器里这是常见的默认名），导入一个同游戏版本的整合包，那个实例的加载器就没了、Mod 不再加载。
    ///
    /// 只在认得出它是别的东西时才拦（[`occupied_by`]）。不拦的还有两种：目录不在、缺版本 JSON 或 JSON 读不懂
    /// 的，那里没有认得出的版本可丢，安装会补上；启动器自己落下、玩家没拿来当实例用的依赖版本目录。后一种在
    /// 加载器的位置上，导入出的实例各有一份版本 JSON 的副本，重装它不影响它们（1.20.1 上 Forge 与 NeoForge 的
    /// 版本号撞上时，两个整合包就共用这样一个目录名）；可要是有别的版本直接继承着它、要玩家先处理（别的启动器
    /// 建的叠加版本，或移动实例时带过来、上面还挂着实例的基底），换掉它就换了那个版本的底，照样拦；继承它的
    /// 只有启动器自己落下、没人用的依赖版本目录时不算（见 `blocking_dependents`）。在原版的位置上，导入出的
    /// 实例本来就直接继承它，重装等于把它还原成这些实例要的那个原版，不看有没有人继承。
    ///
    /// 查两遍。准备阶段一遍：这时还没占名字、没建目录，平台整合包虽然已经下载，游戏与加载器都还没装，早一步
    /// 报出来。落盘一步建实例目录之前再一遍：准备阶段查过之后还要解析、探测远程文件，调用方再去占名字，这期间
    /// 别的命令可能把一个实例改名或移到这个名字下；到了落盘，调用方已经占住这几个名字，改名、新建、删除这些
    /// 命令进不来。
    /// 原版 `minecraft` 与加载器 `loader` 的自然版本目录能不能拿来装，规则见
    /// [`Self::ensure_natural_versions_usable`]。整合包与其他启动器的导入共用。
    pub(crate) async fn ensure_bases_usable(
        &self,
        minecraft: &str,
        loader: Option<&PackLoader>,
    ) -> Result<()> {
        self.ensure_natural_versions_usable(minecraft, loader).await
    }

    pub(crate) async fn ensure_natural_versions_usable(
        &self,
        minecraft: &str,
        loader: Option<&PackLoader>,
    ) -> Result<()> {
        let wanted = std::iter::once(None).chain(loader.map(Some));
        for (id, loader) in natural_versions_of(minecraft, loader).iter().zip(wanted) {
            let Some(found) = discover_version(self.game_dir(), id).await? else {
                continue;
            };
            let Some(found) = occupied_by(&found, loader) else {
                continue;
            };
            let unclaimed = crate::instances::is_unclaimed_base_version(self.game_dir(), id).await;
            if unclaimed && loader.is_none() {
                continue;
            }
            // 拒收的报文要点出继承着它的版本：有人继承时改名会被拒，「改个名字」的出路走不通。
            let inherited_by =
                crate::instances::base_version_dependents(self.game_dir(), id).await?;
            if unclaimed && inherited_by.is_empty() {
                continue;
            }
            return Err(CoreError::BaseVersionOccupied {
                id: id.clone(),
                wanted: match loader {
                    None => format!("原版 {minecraft}"),
                    Some(loader) => format!(
                        "加载器 {} {}",
                        detected_kind(loader.kind).as_str(),
                        strip_minecraft_prefix(&loader.version, minecraft)
                    ),
                },
                found,
                inherited_by,
                claimed: !unclaimed,
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn import_into_new_dir(
        &self,
        archive: &PackArchive,
        pack_path: &Path,
        overrides_from: &Path,
        origin: &PackOrigin,
        name: String,
        remote: RemotePlan,
        created: &InstanceDirCreated,
        task_id: &str,
        announcer: &PhaseAnnouncer,
        events: Option<&EventSink>,
    ) -> Result<ModpackInstallOutcome> {
        let checked = self.guard_game_dir(GuardMode::Use).await?;
        let versions = self.game_dir().join(VERSIONS_DIR);
        tokio::fs::create_dir_all(&versions)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: versions.clone(),
                source,
            })?;
        // 游戏目录是上一步才建出来的：开头核对时它还不在，记号没处写，现在补上。放在建实例目录之前，进程中途被杀
        // 或后面哪一步失败时，留下的依赖版本记录与版本目录也落在一个有记号的目录里。
        if checked == GameDirCheck::Absent {
            self.guard_game_dir(GuardMode::Use).await?;
        }
        self.ensure_natural_versions_usable(
            &archive.manifest.minecraft,
            archive.manifest.loader.as_ref(),
        )
        .await?;
        let version_dir = versions.join(&name);
        create_instance_dir(&version_dir, &name, created)?;
        // 名字下还留着的记录属于在启动器之外被删掉的同名旧实例，与新建实例同一处理：放在目录建成之后，
        // 撞名时那份记录是现有实例的；清不掉不拦导入，改动已记下待补，在这个实例的第一局记下之前一定先补上。
        if let Err(err) = self.forget_play_records(&name).await {
            tracing::warn!(%name, error = %err, "清掉同名旧实例的游玩记录失败，已记下待补");
        }
        write_marker(&version_dir, task_id).await?;
        let populated = self
            .populate_instance(
                archive,
                pack_path,
                overrides_from,
                origin,
                &name,
                &version_dir,
                remote,
                created,
                announcer,
                events,
            )
            .await;
        match populated {
            Ok((modpack, missing_assets)) => Ok(ModpackInstallOutcome {
                version_id: name,
                version_dir,
                modpack,
                missing_assets,
            }),
            Err(err) => {
                self.keep_downloads(created).await;
                match remove_instance_dir(&version_dir).await {
                    // 删成了就当场记下，与上一行之间没有让出点：调用方凭它知道不必、也不该再按名字删一次。
                    Ok(()) => created.set_removed_by_import(),
                    Err(cleanup) => {
                        tracing::error!(dir = %version_dir.display(), error = %cleanup, "导入失败后未能删除半成品实例");
                    }
                }
                Err(err)
            }
        }
    }

    /// 记依赖版本、装原版与加载器（步骤经 `announcer` 报）、在实例目录写以实例名为 id 的版本 JSON。整合包与
    /// 其他启动器的导入共用：实例目录与未完成标记由调用方先建好、写好。返回没下完、先放过的资源文件数。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn install_instance_base(
        &self,
        name: &str,
        version_dir: &Path,
        minecraft: &str,
        loader: Option<&PackLoader>,
        events: Option<&EventSink>,
        stage: &DownloadStage<'_>,
        hold: Option<StageHold<'_>>,
    ) -> Result<usize> {
        let loader_version = loader.map(|l| strip_minecraft_prefix(&l.version, minecraft));
        // 在安装之前看目录在不在：装完就分不出哪些是这次落下的。先记后装，下载途中的目录不露出来，装到一半被杀、
        // 导入被放弃时也没有人再来补记。目录不分大小写。
        let present: HashSet<String> = self
            .instance_names()
            .await?
            .iter()
            .map(|id| id.to_lowercase())
            .collect();
        let is_new = |id: &String| !present.contains(&id.to_lowercase());
        let landing: Vec<String> = natural_versions_of(minecraft, loader)
            .into_iter()
            .filter(is_new)
            .collect();
        self.record_base_versions(&landing).await?;
        let installed = self
            .install_base(
                minecraft,
                loader.map(|l| loader_choice(l.kind)),
                loader_version,
                events,
                stage,
                hold,
            )
            .await;
        // 成败都核对一遍：装失败时后面的目录没落下；早期 Forge 的 legacy 安装器不一定按算出的 id 落目录。
        if let Err(err) = self.forget_unlanded_base_versions(&landing).await {
            tracing::warn!(error = %err, "未能收回没落下的依赖版本记录");
        }
        let installed = installed?;
        // 以安装结果为准：算出的 id 可能不对，并行的导入失败时也可能收回了同一个 id。
        let landed: Vec<String> = std::iter::once(&installed.vanilla.id)
            .chain(installed.loader.as_ref().map(|loader| &loader.id))
            .filter(|id| is_new(id))
            .cloned()
            .collect();
        self.record_base_versions(&landed).await?;
        let natural = installed
            .loader
            .as_ref()
            .map_or(installed.vanilla.id.as_str(), |l| l.id.as_str());
        // 原版或加载器的自然版本 id 与实例同名时，安装已经把它写进了实例目录，两者没法共存，按重名
        // 处理。失败清理会连它一起删掉：同名目录在建实例前不存在，一定是这次装出来的。
        if natural.eq_ignore_ascii_case(name) || installed.vanilla.id.eq_ignore_ascii_case(name) {
            return Err(name_error(name, NameViolation::Duplicate));
        }
        self.materialize_version_json(
            name,
            version_dir,
            &installed.vanilla.id,
            installed.loader.is_some().then_some(natural),
        )
        .await?;
        Ok(installed.vanilla.missing_assets)
    }

    /// 返回写下的整合包信息与没下完、先放过的资源文件数。覆盖文件从 `overrides_from` 解（带启动器的压缩包是取出的
    /// 里层包），归属账本记的仍是用户给的整合包文件 `pack_path`。
    #[allow(clippy::too_many_arguments)]
    async fn populate_instance(
        &self,
        archive: &PackArchive,
        pack_path: &Path,
        overrides_from: &Path,
        origin: &PackOrigin,
        name: &str,
        version_dir: &Path,
        remote: RemotePlan,
        created: &InstanceDirCreated,
        announcer: &PhaseAnnouncer,
        events: Option<&EventSink>,
    ) -> Result<(InstanceModpack, usize)> {
        let manifest = &archive.manifest;
        VersionSettingsStore::for_version_dir(version_dir)
            .save(&VersionSettings {
                isolation: IsolationOverride::Enabled,
                ..VersionSettings::default()
            })
            .await?;
        // 版本目录里有 mods/ 时启动链路无论全局档位如何都按隔离处理，这一步让导入的实例
        // 在任何隔离设置下都只用自己目录里的 Mod。
        let mods_dir = version_dir.join("mods");
        tokio::fs::create_dir_all(&mods_dir)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: mods_dir,
                source,
            })?;

        // 整合包的文件不依赖游戏本体与加载器，两路合用一份名额同时下；一路失败另一路停下收尾。
        let report_phase = |phase| announcer.enter(phase);
        let grouped = self.group_downloads(events);
        let petalfall = grouped.petalfall();
        let stage = grouped.stage(Some(&report_phase));
        let base_hold = stage.hold();
        let files_hold = (!remote.downloads.is_empty()).then(|| stage.hold());
        // 两路同时挂在一个 future 里，大小是两路相加：装游戏本体的那一路很大，放到堆上，未优化构建下导入的 future
        // 才不会撑爆线程栈。
        let base = Box::pin(petalfall.install_instance_base(
            name,
            version_dir,
            &manifest.minecraft,
            manifest.loader.as_ref(),
            events,
            &stage,
            Some(base_hold),
        ));
        let files = Box::pin(async {
            let _hold = files_hold;
            if !remote.claimed.is_empty() {
                emit(
                    events,
                    CoreEvent::stage(format!("放入 {} 个手动下载的文件", remote.claimed.len())),
                );
                place_claimed(&remote.claimed).await?;
            }
            let downloads = remote.downloads.len();
            if downloads > 0 {
                emit(
                    events,
                    CoreEvent::stage(format!("下载 {downloads} 个整合包文件")),
                );
                let kept = remote
                    .downloads
                    .iter()
                    .filter_map(|item| KeptFile::of_task(&item.task))
                    .collect();
                petalfall.reuse_kept_files(created, kept).await?;
                petalfall.download_remote(remote.downloads, events).await?;
            }
            Ok::<(), CoreError>(())
        });
        let (missing_assets, ()) =
            petalfall_download::join_or_stop(grouped.stop(), CoreError::is_cancelled, base, files)
                .await?;
        // 放下时补发合并进度的最后一份快照：排在后面几步的事件之前。
        drop(stage);
        drop(grouped);
        // 跳过的可选文件已从清单里去掉，记的是这个实例实际装进来的远程文件数（含手动下载的）。
        let remote_files = manifest.remote.len();

        let override_files = archive.overrides.len();
        if override_files > 0 {
            announcer.enter(InstallPhase::ModpackOverrides);
            emit(
                events,
                CoreEvent::stage(format!("解压 {override_files} 个覆盖文件")),
            );
            let pack = overrides_from.to_path_buf();
            let entries = archive.overrides.clone();
            let dest = version_dir.to_path_buf();
            let cancel = self.cancel_token().cloned();
            tokio::task::spawn_blocking(move || {
                let is_cancelled = || cancel.as_ref().is_some_and(|t| t.is_cancelled());
                petalfall_modpack::extract_overrides(&pack, &entries, &dest, &is_cancelled)
            })
            .await??;
        }

        // 包里写着游戏默认语言的那一行不算作者的选择：去掉之后，启动前的补全才会按系统语言来（见
        // game_lang）。放在套默认设置之前：模板里的语言是玩家自己存下的，不在此列。
        let rewritten = if self.config().follow_system_game_language {
            let changed = crate::game_lang::drop_pack_default_language(version_dir).await?;
            if !changed.is_empty() {
                tracing::info!(name, files = ?changed, "已去掉整合包自带的默认语言行");
            }
            changed
        } else {
            Vec::new()
        };
        // 空的 options.txt（本来就空，或上一步去掉默认语言行后变空）不是谁的设置，留着却会挡住模组的默认
        // 设置与下面的套默认设置，还让游戏把首次无障碍引导标成走过。不看语言开关。
        let blank_options_removed =
            crate::game_lang::remove_blank_options_file(version_dir).await?;
        if blank_options_removed {
            tracing::info!(name, "整合包带来的 options.txt 是空的，已删掉");
        }

        // 覆盖文件之后才补：包里自带的 options.txt 是作者调好的，按只补缺的规则原样留着，缺的服务器列表
        // 之类由默认设置补上。导入的实例一律隔离，套不套只看配置这一道闸。失败与其他步骤一样让导入失败。
        // 报不报这一步只看准备时排定的表、不看配置：准备与落盘是两次调用，调用方可以在两次之间改配置或换一个门面，
        // 再读一遍配置会报出表外的步骤。表里有而配置已关时照报这一步，套默认设置自己按配置跳过。
        if announcer.plans(InstallPhase::Template) {
            announcer.enter(InstallPhase::Template);
        }
        let template = self.apply_template(name).await?;
        // 留给模组的也要说：模板的文件一个都没补进来时，不说玩家就看不出默认设置为什么没生效。
        if let crate::template::TemplateOutcome::Applied {
            copied,
            left_to_mods,
            ..
        } = &template
            && (!copied.is_empty() || !left_to_mods.is_empty())
        {
            emit(events, CoreEvent::stage(template_stage(&template)));
        }
        // 报乱了步骤就在写下整合包信息、清掉未完成标记之前失败，与别的失败一样删掉半成品。
        announcer.check()?;

        // 归属账本记的是此刻盘上的样子：去掉默认语言行、删掉空 options.txt 之后，默认设置补进来的不算。写在整合包信息
        // 之前，建账失败与别的失败一样删掉半成品，不留一个有整合包信息却没有账本的实例。
        let template_copied: &[&'static str] = match &template {
            crate::template::TemplateOutcome::Applied { copied, .. } => copied,
            crate::template::TemplateOutcome::Skipped(_) => &[],
        };
        let files = imported_files(version_dir, &remote.landed, &archive.overrides).await?;
        let ledger = build_import_ledger(
            version_dir,
            ImportFacts {
                origin,
                manifest,
                pack_path,
                files,
                rewritten: &rewritten,
                blank_options_removed,
                template_copied,
            },
            now_millis(),
        )
        .await?;
        crate::pack_sync::store::save_state(version_dir, &ledger).await?;

        let bound = origin.platform();
        let info = InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: manifest.format,
            platform: bound.map(|pack| pack.platform),
            project_id: bound.map(|pack| pack.project_id.clone()),
            version_id: bound.map(|pack| pack.version_id.clone()),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            minecraft: manifest.minecraft.clone(),
            loader: manifest.loader.clone(),
            remote_files,
            override_files,
            installed_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(CoreError::SystemClock)?
                .as_secs(),
            recommended_ram_mb: manifest.recommended_ram_mb,
            source_format: manifest.source_format,
        };
        write_instance_modpack(version_dir, &info).await?;
        MarkerStore::for_version_dir(version_dir).clear().await?;
        emit(
            events,
            CoreEvent::stage(format!("整合包已导入为实例 {name}")),
        );
        Ok((info, missing_assets))
    }

    /// 在实例目录写以实例名为 id 的版本 JSON。
    async fn materialize_version_json(
        &self,
        name: &str,
        version_dir: &Path,
        vanilla_id: &str,
        loader_id: Option<&str>,
    ) -> Result<()> {
        let bytes = self.version_json_bytes(name, vanilla_id, loader_id).await?;
        petalfall_base::fs::atomic_write(version_dir.join(format!("{name}.json")), &bytes).await?;
        Ok(())
    }

    /// 以实例名为 id 的版本 JSON 的字节：有加载器时是加载器 JSON 的副本，没有时是继承原版的一份。导入直接写进
    /// 实例，就地更新先写进暂存区；两边同一套写法，同样的原版与加载器生成同样的字节。
    pub(crate) async fn version_json_bytes(
        &self,
        name: &str,
        vanilla_id: &str,
        loader_id: Option<&str>,
    ) -> Result<Vec<u8>> {
        let layout = self.layout();
        let json =
            match loader_id {
                // 复制原文而不是经模型重新序列化：加载器 JSON 里有模型不认识的字段，丢了就启动不了。
                Some(loader_id) => {
                    let path = layout.version_json(loader_id);
                    let bytes = tokio::fs::read(&path).await.map_err(|source| {
                        petalfall_base::Error::Io {
                            path: path.clone(),
                            source,
                        }
                    })?;
                    let mut value: serde_json::Value = serde_json::from_slice(&bytes)
                        .map_err(|source| CoreError::JsonFileInvalid { path, source })?;
                    value["id"] = serde_json::Value::String(name.to_owned());
                    value
                }
                None => {
                    let path = layout.version_json(vanilla_id);
                    let bytes = tokio::fs::read(&path).await.map_err(|source| {
                        petalfall_base::Error::Io {
                            path: path.clone(),
                            source,
                        }
                    })?;
                    let vanilla: serde_json::Value = serde_json::from_slice(&bytes)
                        .map_err(|source| CoreError::JsonFileInvalid { path, source })?;
                    let mut value = serde_json::json!({ "id": name, "inheritsFrom": vanilla_id });
                    // 版本类型决定按「非正式版」隔离的档位，跟原版走。
                    if let Some(kind) = vanilla.get("type") {
                        value["type"] = kind.clone();
                    }
                    value
                }
            };
        serde_json::to_vec_pretty(&json).map_err(CoreError::JsonSerialize)
    }

    /// 不区分大小写地检查 `versions/` 下有没有同名目录；有就报与准备阶段相同的重名错误。
    ///
    /// 准备阶段已经查过一次；调用方占住实例名之后再查一次，两次之间别的命令可能抢先建了同名实例，早一步
    /// 报重名。查过了也只说明目录列表里此刻没有这个名字：别名认不出来，之后才冒出来的目录也挡不住。名下的目录
    /// 是不是这次导入建的不看这里，只认 [`InstanceDirCreated`]。
    pub async fn ensure_modpack_name_free(&self, name: &str) -> Result<()> {
        let versions = self.game_dir().join(VERSIONS_DIR);
        let mut entries = match tokio::fs::read_dir(&versions).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(petalfall_base::Error::Io {
                    path: versions,
                    source,
                }
                .into());
            }
        };
        let wanted = name.to_lowercase();
        while let Some(entry) =
            entries
                .next_entry()
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: versions.clone(),
                    source,
                })?
        {
            if entry.file_name().to_string_lossy().to_lowercase() == wanted {
                return Err(name_error(name, NameViolation::Duplicate));
            }
        }
        Ok(())
    }

    /// 清一次平台整合包下载缓存里的残留，口径见 [`sweep_stale_pack_caches`]，清不掉只记日志。缓存与游戏目录不同卷时
    /// 下好的文件留在游戏目录元数据区里（见 `pack_retry`），当前游戏目录与设置里登记的其他游戏目录的那一处一并清：
    /// 玩家导入没成之后切到别的游戏目录，原目录里留下的 Mod 可能有几个 GB，不能等切回去才清。目录移出列表后就不再
    /// 清，不为这种少见的情形另外记下用过哪些目录。
    ///
    /// 下载平台整合包时也会清（[`Self::sweep_current_pack_caches`]），但用户之后不再导入的话那一处轮不到，导入没成时
    /// 留进重试位的包与文件（可能几个 GB）就一直占着磁盘，所以启动时再清一次。
    pub async fn sweep_pack_caches(&self) {
        let now = SystemTime::now();
        self.sweep_current_pack_caches(now).await;
        for extra in &self.config().extra_game_directories {
            sweep_stale_pack_caches(&game_dir_retry_root(&extra.path), now).await;
        }
    }

    /// 只清缓存与当前游戏目录里的那一处，下载平台整合包时用。登记的其他游戏目录可能在断开的网络盘上，读一次要等
    /// 系统超时，导入不能跟着等，留给启动时的后台清理。
    async fn sweep_current_pack_caches(&self, now: SystemTime) {
        sweep_stale_pack_caches(&self.cache_root().join(PACK_CACHE_DIR), now).await;
        sweep_stale_pack_caches(&game_dir_retry_root(self.game_dir()), now).await;
    }

    /// 平台整合包下载到缓存目录，返回包路径与它的缓存。
    ///
    /// 目录每次导入一个、名字带随机后缀：同一个版本同时导入两次时，先结束的一路删目录不能动另一路手里的包。
    /// 代价是下载失败后分片没有下一次来续传，当场连目录删掉。下完之后导入没成的包留在重试位，这里先取回来，
    /// 核对得上就不再下载（见 [`PackCache`]）。
    ///
    /// CurseForge 包本体也可能不允许启动器直接下载。设置 `download_restricted_curseforge_files` 打开、拼出的
    /// 地址能下时照常下载到缓存目录；拿不到能下的地址时报的受限清单里只有这个包，用户从网页下载、认领进
    /// 暂存位后，重新安装仍拿不到地址就读暂存副本，没有要删的临时目录（暂存副本留给下次用）。
    async fn download_platform_pack(
        &self,
        platform: Platform,
        project_id: &str,
        version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<(PathBuf, Option<PackCache>)> {
        // 版本 id 要拼进缓存目录名。
        if !is_safe_file_name(version_id) {
            return Err(CoreError::InvalidProjectId {
                platform: platform.display_name(),
                project_id: format!("{project_id}/{version_id}"),
            });
        }
        let root = self.cache_root().join(PACK_CACHE_DIR);
        let platform_slug = match platform {
            Platform::Modrinth => "modrinth",
            Platform::CurseForge => "curseforge",
        };
        let suffix = fastrand::u32(..);
        let dir = root.join(format!("{platform_slug}-{version_id}-{suffix:08x}"));
        let (file_name, task) = match self
            .platform_file_task(platform, project_id, version_id, &dir, "")
            .await
        {
            Ok(found) => found,
            Err(err) => {
                let (pack, staged) = self.claimed_instead_of(err).await?;
                emit(
                    events,
                    CoreEvent::stage(format!("使用手动下载的整合包 {}", pack.file_name)),
                );
                return Ok((staged, None));
            }
        };
        self.sweep_current_pack_caches(SystemTime::now()).await;
        // 随机后缀是 8 位十六进制，「retry」不是，重试位不会与哪次导入的目录同名。
        let cache = PackCache {
            dir,
            file_name,
            retry: root.join(format!("{platform_slug}-{version_id}-retry")),
        };
        // 已取消时下载池不碰落点、直接以取消返回，取回来也只是原样再放回去。
        let parked =
            !self.cancel_token().is_some_and(|t| t.is_cancelled()) && cache.take_parked().await;
        // 取回了也报下载：包核对不上时这一步就是整份重下，报「核对」会与实际不符；核对得上时这一步立刻结束。
        emit(
            events,
            CoreEvent::stage(format!("下载整合包 {}", cache.file_name)),
        );
        let dest = task.dest.clone();
        let failure = match self
            .download_pool_reporting(events)
            .download_all(vec![task], None)
            .await
        {
            Ok(report) => report.failures.into_iter().next().map(|f| f.error),
            Err(err) => Some(err),
        };
        if let Some(err) = failure {
            // 取回的包在取消时还在落点上（下载只写临时文件，下完才换过去），放回重试位，不随这次的目录删掉。
            // 别的失败里它要么没取回，要么核对不过、留着也没用。
            if parked && err.is_cancelled() {
                cache.keep_for_retry().await;
            } else {
                cache.remove().await;
            }
            return Err(err.into());
        }
        Ok((dest, Some(cache)))
    }

    /// 把清单里的远程文件变成下载任务（落点都在实例目录下）；CurseForge 的受限文件拿不到能下的地址时，
    /// 认领到了就从暂存位复制。落点在 `covered`（见 [`override_landings`]）里的不下载也不复制，与就地更新一致：
    /// 覆盖文件在下载之后解出，下了也会被包里那一份盖掉，白花流量与时间，它下载失败还会拖垮整次导入。
    async fn remote_downloads(
        &self,
        remote: &RemoteFiles,
        covered: &HashSet<String>,
        version_dir: &Path,
    ) -> Result<RemotePlan> {
        match remote {
            RemoteFiles::Modrinth(files) => {
                let scope = self.curseforge_cdn_scope();
                let credential = modrinth_cdn_credential(files, covered, &scope, || {
                    self.curseforge_credential(&self.curseforge_client()?)
                })?;
                let mut plan = RemotePlan::default();
                for file in files {
                    if covered.contains(&file.path.as_str().to_lowercase()) {
                        continue;
                    }
                    let Some((first, rest)) = file.urls.split_first() else {
                        return Err(petalfall_modpack::Error::ManifestInvalid {
                            document: "modrinth.index.json",
                            reason: format!("{} 没有下载地址", file.path),
                        }
                        .into());
                    };
                    let mut task =
                        DownloadTask::new(first.clone(), file.path.resolve_under(version_dir))
                            .with_sha1(file.sha1.clone())
                            .with_size(file.size);
                    // 凭据自带作用域，换到备用地址后引擎照样逐跳判定，所以只要有一个地址在 CDN 上就挂。
                    if let Some(credential) = &credential
                        && file.urls.iter().any(|url| on_cdn(&scope, url))
                    {
                        task = task.with_credential(credential.clone());
                    }
                    plan.downloads.push(RemoteDownload {
                        task,
                        fallbacks: rest.to_vec(),
                    });
                    plan.landed.push(RemoteLanding::modrinth(file));
                }
                Ok(plan)
            }
            RemoteFiles::CurseForge(refs) if refs.is_empty() => Ok(RemotePlan::default()),
            RemoteFiles::CurseForge(refs) => {
                let client = self.curseforge_client()?;
                self.curseforge_downloads(&client, refs, covered, version_dir)
                    .await
            }
        }
    }

    /// CurseForge 清单里的文件 id 换成下载任务：落点按 [`CurseForgeIndex::locate`]，落点被覆盖层盖住的直接跳过，
    /// 不要地址、不探测、不查认领（见 [`Self::remote_downloads`]）。其余的地址先用文件对象自带的，没给的再问
    /// download-url 端点，这两种任务挂上 CDN 下载凭据。设置 `download_restricted_curseforge_files` 打开时，端点
    /// 也不给的再按文件编号与文件名拼出 CDN 地址、探测能下就用（见 [`curseforge_fallback_url`]），这种任务不挂
    /// 凭据：作者没把文件开放给第三方分发，不以落樱的 key 去取。
    ///
    /// 都拿不到地址的是作者禁止第三方分发的文件：暂存位里有校验通过的副本就改为复制；还有没认领到的就汇总成
    /// 一个错误，只列这些。认领副本排在拼地址之后，所以设置开着时能下的受限文件不再用认领过的副本。
    async fn curseforge_downloads(
        &self,
        client: &CurseForgeClient,
        refs: &[CurseForgeFileRef],
        covered: &HashSet<String>,
        version_dir: &Path,
    ) -> Result<RemotePlan> {
        let index = CurseForgeIndex::fetch(client, refs).await?;
        let credential = self.curseforge_credential(client)?;
        let derive_restricted = self.config().download_restricted_curseforge_files;
        let mut plan = RemotePlan::default();
        let mut blocked = Vec::new();
        // 逐个串行地要地址就够了：没给地址的只有作者禁止第三方分发的那几个文件，每个多一次端点请求、
        // 设置开着时再多一次 HEAD，并发省不下多少时间。
        for reference in refs {
            let (file, sub) = index.locate(reference)?;
            if covered.contains(&join_landing(sub, &file.file_name).to_lowercase()) {
                continue;
            }
            let dest = version_dir.join(sub).join(&file.file_name);
            let task = match file.to_download_task(&dest) {
                Some(task) => task.with_credential(credential.clone()),
                None => match curseforge_fallback_url(
                    client,
                    reference.project_id,
                    reference.file_id,
                    &file.file_name,
                    derive_restricted,
                )
                .await?
                {
                    Some(url) => {
                        url.into_task(|url| task_for_file_url(url, &dest, file), &credential)
                    }
                    None => {
                        let item = index.blocked(reference, file, sub)?;
                        match self.claimed_copy(&item).await? {
                            Some(staged) => {
                                plan.claimed.push(ClaimedCopy { staged, dest });
                                plan.landed
                                    .extend(RemoteLanding::curseforge(reference, file, sub));
                            }
                            None => blocked.push(item),
                        }
                        continue;
                    }
                },
            };
            plan.downloads.push(RemoteDownload {
                task,
                fallbacks: Vec::new(),
            });
            plan.landed
                .extend(RemoteLanding::curseforge(reference, file, sub));
        }
        if !blocked.is_empty() {
            return Err(CoreError::FileDistributionBlocked { files: blocked });
        }
        Ok(plan)
    }

    /// 远程文件的落点与大小。Modrinth 清单自带；CurseForge 要多问两个批量接口，没配 API key 时
    /// 与导入一样报 key 缺失（该源被禁用），没有远程文件时不问。`probe` 决定要不要逐个探出受限文件；探的时候
    /// 按设置 `download_restricted_curseforge_files` 决定要不要再拼 CDN 地址探测，与导入同一口径（落点被
    /// 覆盖层盖住的文件除外，见 [`curseforge_remote_facts`]）。
    pub(crate) async fn remote_facts(
        &self,
        remote: &RemoteFiles,
        probe: BlockedProbe,
    ) -> Result<RemoteFacts> {
        match remote {
            RemoteFiles::Modrinth(files) => Ok(RemoteFacts {
                entries: files
                    .iter()
                    .map(|f| RemoteEntry {
                        destination: f.path.as_str().to_owned(),
                        optional: f.optional,
                        size: Some(f.size),
                        project_id: None,
                        file_id: None,
                        blocked: None,
                    })
                    .collect(),
            }),
            RemoteFiles::CurseForge(refs) if refs.is_empty() => Ok(RemoteFacts {
                entries: Vec::new(),
            }),
            RemoteFiles::CurseForge(refs) => {
                curseforge_remote_facts(
                    &self.curseforge_client()?,
                    refs,
                    probe,
                    self.config().download_restricted_curseforge_files,
                )
                .await
            }
        }
    }

    fn curseforge_cdn_scope(&self) -> CredentialScope {
        #[cfg(test)]
        if let Some(scope) = self.injected_curseforge_cdn_scope() {
            return scope.clone();
        }
        CredentialScope::curseforge_cdn()
    }

    /// 批量下载远程文件；失败的文件有备用地址就换地址再下一轮。
    pub(crate) async fn download_remote(
        &self,
        mut pending: Vec<RemoteDownload>,
        events: Option<&EventSink>,
    ) -> Result<()> {
        let pool = self.download_pool_reporting(events);
        loop {
            // 还有备用地址可换的文件失败了立刻换，不在同一个地址上多等几轮收尾重试。
            let tasks = pending
                .iter()
                .map(|r| {
                    let task = r.task.clone();
                    if r.fallbacks.is_empty() {
                        task
                    } else {
                        task.without_tail_retry()
                    }
                })
                .collect();
            // Mod 下完没有哪一步单等它，与游戏本体同组时让着后者。
            let report = pool
                .download_batch(
                    tasks,
                    BatchOptions {
                        priority: BatchPriority::Bulk,
                        ..BatchOptions::default()
                    },
                )
                .await?;
            if report.failures.is_empty() {
                return Ok(());
            }
            let mut failed: HashMap<PathBuf, petalfall_download::Error> = report
                .failures
                .into_iter()
                .map(|f| (f.task.dest, f.error))
                .collect();
            let mut retry = Vec::new();
            for mut item in pending {
                let Some(error) = failed.remove(&item.task.dest) else {
                    continue;
                };
                if item.fallbacks.is_empty() {
                    return Err(error.into());
                }
                tracing::warn!(url = %item.task.url, error = %error, "整合包文件下载失败，换备用地址");
                item.task.url = item.fallbacks.remove(0);
                retry.push(item);
            }
            pending = retry;
        }
    }
}

fn on_cdn(scope: &CredentialScope, url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| scope.allows(&url))
}

/// Modrinth 清单文件要用的 CDN 凭据。别的启动器导出的 .mrpack 会把 CurseForge 上的 Mod 写成 forgecdn 地址，
/// 这类地址与平台给出的地址一样，下载时带 key；清单里没有这类地址时不去要 key，没配 key 也照常导入。
///
/// 没配 key 时，每个文件都还有别的地址可换就只记日志（CDN 那个地址下不成时换下一个）；有文件只能从 CDN
/// 下载就在这里报错，不先装几百 MB 游戏再告诉用户装不完。key 配了但不合法是用户要改的错，不在此列。
///
/// 落点在 `covered`（见 [`override_landings`]）里的文件导入时不下载，不参与判定：被盖住的文件只有 CDN 地址时
/// 也不要 key。
fn modrinth_cdn_credential(
    files: &[ModrinthFile],
    covered: &HashSet<String>,
    scope: &CredentialScope,
    resolve: impl FnOnce() -> Result<DownloadCredential>,
) -> Result<Option<DownloadCredential>> {
    let files: Vec<&ModrinthFile> = files
        .iter()
        .filter(|file| !covered.contains(&file.path.as_str().to_lowercase()))
        .collect();
    let has_cdn_url = files
        .iter()
        .any(|file| file.urls.iter().any(|url| on_cdn(scope, url)));
    if !has_cdn_url {
        return Ok(None);
    }
    match resolve() {
        Ok(credential) => Ok(Some(credential)),
        Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing))
            if files
                .iter()
                .all(|file| file.urls.iter().any(|url| !on_cdn(scope, url))) =>
        {
            tracing::warn!(
                "整合包里有 CurseForge CDN 地址但没配下载密钥，这些地址会失败，改走备用地址"
            );
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// CurseForge 清单引用的文件与各自所属工程的大类。导入换下载任务、摘要与预览数 Mod 和算下载量都从这里
/// 取落点，保证「预先报的数」与「导入后真正落进去的」是同一条规则。
pub(crate) struct CurseForgeIndex {
    pub(crate) files: HashMap<u32, CurseForgeFile>,
    /// 批量工程接口回的整份工程：落点要它的大类，受限文件的网页链接要它的 links 与 slug。
    pub(crate) projects: HashMap<u32, CurseForgeMod>,
}

impl CurseForgeIndex {
    /// 全部文件 id 走批量文件接口、去重后的工程 id 走批量工程接口，各一个请求（超过一批时分批）。
    pub(crate) async fn fetch(
        client: &CurseForgeClient,
        refs: &[CurseForgeFileRef],
    ) -> Result<Self> {
        let file_ids: Vec<u32> = refs.iter().map(|r| r.file_id).collect();
        let mut files: HashMap<u32, CurseForgeFile> = HashMap::with_capacity(refs.len());
        for chunk in file_ids.chunks(CURSEFORGE_BATCH) {
            for file in client.get_files(chunk).await? {
                files.insert(file.id, file);
            }
        }
        let mut mod_ids: Vec<u32> = refs
            .iter()
            .map(|r| r.project_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        mod_ids.sort_unstable();
        let mut projects: HashMap<u32, CurseForgeMod> = HashMap::with_capacity(mod_ids.len());
        for chunk in mod_ids.chunks(CURSEFORGE_BATCH) {
            for project in client.get_mods(chunk).await? {
                projects.insert(project.id, project);
            }
        }
        Ok(Self { files, projects })
    }

    /// 清单引用的文件与它在实例里的落点目录（工程的大类决定落进哪个目录）。平台响应里没有这个文件报
    /// 版本不存在，文件名带路径成分报不安全：两者导入都装不了，预先报数时也不该装作没事。
    pub(crate) fn locate(
        &self,
        reference: &CurseForgeFileRef,
    ) -> Result<(&CurseForgeFile, &'static str)> {
        let file =
            self.files
                .get(&reference.file_id)
                .ok_or_else(|| CoreError::ModVersionNotFound {
                    platform: Platform::CurseForge.display_name(),
                    project_id: reference.project_id.to_string(),
                    version_id: reference.file_id.to_string(),
                })?;
        if file.mod_id != reference.project_id {
            return Err(CoreError::ModVersionNotFound {
                platform: Platform::CurseForge.display_name(),
                project_id: reference.project_id.to_string(),
                version_id: reference.file_id.to_string(),
            });
        }
        if !is_safe_platform_file_name(&file.file_name) {
            return Err(CoreError::UnsafeFileName {
                platform: Platform::CurseForge.display_name(),
                file_name: file.file_name.clone(),
            });
        }
        let class_id = self
            .projects
            .get(&reference.project_id)
            .and_then(|project| project.class_id);
        let sub = match class_id {
            Some(CF_CLASS_RESOURCE_PACKS) => "resourcepacks",
            Some(CF_CLASS_SHADERS) => "shaderpacks",
            // 数据包在整合包里是给全局数据包类 Mod 加载的，放实例根下的 datapacks/。
            Some(CF_CLASS_DATA_PACKS) => "datapacks",
            Some(CF_CLASS_MODS) => "mods",
            other => {
                tracing::warn!(project_id = reference.project_id, class_id = ?other, file = %file.file_name, "整合包文件的工程大类不认识，按 Mod 处理");
                "mods"
            }
        };
        Ok((file, sub))
    }

    /// 把一个受限文件拼成清单项。网页链接要工程信息：批量工程接口没回这个工程时，拼不出能打开的页面，
    /// 与文件缺失一样报不存在。
    pub(crate) fn blocked(
        &self,
        reference: &CurseForgeFileRef,
        file: &CurseForgeFile,
        sub: &str,
    ) -> Result<BlockedFile> {
        let project = self.projects.get(&reference.project_id).ok_or_else(|| {
            CoreError::ModVersionNotFound {
                platform: Platform::CurseForge.display_name(),
                project_id: reference.project_id.to_string(),
                version_id: reference.file_id.to_string(),
            }
        })?;
        Ok(BlockedFile::new(
            project,
            file,
            join_landing(sub, &file.file_name),
        ))
    }
}

/// 读远程文件的事实时要不要逐个探出受限文件：本地预览要（用户在导入前就该知道要手动下载哪些），平台
/// 摘要不要（只为数 Mod、报下载量，不为它多发请求）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockedProbe {
    Probe,
    Skip,
}

/// 清单里的远程文件导入后落在哪、各多大：平台摘要与本地预览据此数 Mod、报下载量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteFacts {
    /// 清单顺序的每个远程文件。
    pub(crate) entries: Vec<RemoteEntry>,
}

impl RemoteFacts {
    /// 相对实例目录的落点，正斜杠分隔。
    pub(crate) fn destinations(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.destination.as_str())
    }

    /// 导入要下载的总字节数，只算 [`Self::downloaded`] 里的文件；这些文件平台没给齐大小时为 `None`，不拿缺了
    /// 几项的和冒充总量。
    pub(crate) fn download_bytes(&self, covered: &HashSet<String>) -> Option<u64> {
        self.downloaded(covered).map(|entry| entry.size).sum()
    }

    /// 导入要下载的文件数，与 [`Self::download_bytes`] 同一批文件，预览与摘要报的文件数和下载量才对得上。
    pub(crate) fn download_files(&self, covered: &HashSet<String>) -> usize {
        self.downloaded(covered).count()
    }

    /// 导入时要下载的远程文件：落点在 `covered`（覆盖文件的落点，已转小写，见 [`override_landings`]）里的导入时
    /// 不下载，不在其中。
    fn downloaded<'a>(
        &'a self,
        covered: &'a HashSet<String>,
    ) -> impl Iterator<Item = &'a RemoteEntry> {
        self.entries
            .iter()
            .filter(|entry| !covered.contains(&entry.destination.to_lowercase()))
    }
}

/// 一个远程文件的事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteEntry {
    /// 相对实例目录的落点，正斜杠分隔。
    pub(crate) destination: String,
    pub(crate) optional: bool,
    /// 字节数；CurseForge 平台没给这个文件的大小时为 `None`。
    pub(crate) size: Option<u64>,
    /// CurseForge 的工程与文件 id；Modrinth 文件为 `None`。
    pub(crate) project_id: Option<u32>,
    pub(crate) file_id: Option<u32>,
    /// 作者不允许启动器直接下载时的清单项；没探（[`BlockedProbe::Skip`]）或不受限为 `None`。
    pub(crate) blocked: Option<BlockedFile>,
}

/// CurseForge 清单只有工程与文件 id：落点与大小经 [`CurseForgeIndex`] 向批量接口要。`probe` 为
/// [`BlockedProbe::Probe`] 时，没给下载地址的文件再经 [`curseforge_fallback_url`] 逐个判定，与导入同一口径：
/// 先问 download-url 端点，`derive_restricted`（配置里的 `download_restricted_curseforge_files`）为真时端点
/// 也不给的再拼 CDN 地址探测，能下的不算受限，探测出错照常报错。这里不知道覆盖层，落点被盖住的受限文件
/// 照样要问、设置开着时照样探测，由调用方再筛掉；导入那边不为被盖住的文件探测（见
/// `Petalfall::curseforge_downloads`）。[`BlockedProbe::Skip`] 时一个都不问，`derive_restricted` 不起作用。
pub(crate) async fn curseforge_remote_facts(
    client: &CurseForgeClient,
    refs: &[CurseForgeFileRef],
    probe: BlockedProbe,
    derive_restricted: bool,
) -> Result<RemoteFacts> {
    let index = CurseForgeIndex::fetch(client, refs).await?;
    let mut entries = Vec::with_capacity(refs.len());
    // 逐个串行地问就够了：要问的只有作者禁止第三方分发的那几个文件，每个多一次端点请求、设置开着时
    // 再多一次 HEAD，并发省不下多少时间。
    for reference in refs {
        let (file, sub) = index.locate(reference)?;
        let blocked = match probe {
            // 空白地址算没给：这条规则要与 `CurseForgeFile::to_download_task` 保持一致，导入按它决定要不要
            // 问端点，两边口径一岔开，预览说能下的文件导入时就会报受限。
            BlockedProbe::Probe
                if file
                    .download_url
                    .as_deref()
                    .is_none_or(|url| url.trim().is_empty()) =>
            {
                match curseforge_fallback_url(
                    client,
                    reference.project_id,
                    reference.file_id,
                    &file.file_name,
                    derive_restricted,
                )
                .await?
                {
                    Some(_) => None,
                    None => Some(index.blocked(reference, file, sub)?),
                }
            }
            BlockedProbe::Probe | BlockedProbe::Skip => None,
        };
        entries.push(RemoteEntry {
            destination: join_landing(sub, &file.file_name),
            optional: false,
            size: file.file_length,
            project_id: Some(reference.project_id),
            file_id: Some(reference.file_id),
            blocked,
        });
    }
    Ok(RemoteFacts { entries })
}

/// 覆盖文件的落点，已转小写，与 Windows 上落盘的结果一致。覆盖文件在下载之后解出，落点相同的远程文件
/// 反正会被盖掉，导入时不下载，受限的那些也不必让用户手动下载，也不算进预览与摘要报的下载量。
pub(crate) fn override_landings(archive: &PackArchive) -> HashSet<String> {
    archive
        .overrides
        .iter()
        .map(|entry| entry.path.as_str().to_lowercase())
        .collect()
}

/// 导入落盘后属于整合包的文件，同一落点只留盘上那一份：覆盖文件在下载之后解出，压过同落点的远程文件。CurseForge
/// 没声明 sha1 或大小的远程文件，下载时没有可核对的值，按落盘后的样子补上。
async fn imported_files(
    version_dir: &Path,
    landed: &[RemoteLanding],
    overrides: &[OverrideEntry],
) -> Result<Vec<ImportedFile>> {
    let covered: HashSet<PathKey> = overrides
        .iter()
        .map(|entry| PathKey::of(entry.path.as_str()))
        .collect();
    let mut files: BTreeMap<PathKey, ImportedFile> = BTreeMap::new();
    for remote in landed {
        let key = PathKey::of(remote.path.as_str());
        if covered.contains(&key) {
            continue;
        }
        let disk = remote.path.resolve_under(version_dir);
        let pack = match &remote.sha1 {
            Some(sha1) => Checksum::sha1(sha1),
            None => checksum_file(&disk, ChecksumAlgo::Sha1).await?,
        };
        let pack_size = match remote.size {
            Some(size) => size,
            None => tokio::fs::metadata(&disk)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: disk.clone(),
                    source,
                })?
                .len(),
        };
        files.insert(
            key,
            ImportedFile {
                path: remote.path.clone(),
                origin: FileOrigin::Remote,
                pack,
                pack_size,
                sha512: remote.sha512.clone(),
                project_id: remote.curseforge.map(|r| r.project_id.to_string()),
                version_id: remote.curseforge.map(|r| r.file_id.to_string()),
            },
        );
    }
    for entry in overrides {
        files.insert(
            PathKey::of(entry.path.as_str()),
            ImportedFile {
                path: entry.path.clone(),
                origin: FileOrigin::Override,
                pack: Checksum::crc32(entry.crc32),
                pack_size: entry.size,
                sha512: None,
                project_id: None,
                version_id: None,
            },
        );
    }
    Ok(files.into_values().collect())
}

/// 整合包的落点不许撞上启动器自己的文件：落点按 [`protected_landing`] 判成
/// [`ProtectedLanding::LauncherOwned`] 的（与实例同名的版本 JSON、主 jar 与 natives 目录），整包拒收。
///
/// 导入先写版本 JSON，再下清单文件、解覆盖文件，落在同一个名字上的那份会把它盖掉，实例从此按包里那份 JSON
/// 启动。主 jar 与 natives 目录这次导入不写，名下的位置却归日后的补全与改装用，一并不让占。撞上就整包拒收，
/// 不悄悄跳过那一个文件：包里放了它，说明作者以为它会生效。实例名是导入时才定的，换一个名字同一个包就能装。
///
/// 判成 [`ProtectedLanding::PlayerData`] 的照常放行：导入新建的实例里还没有玩家的数据，地图类整合包与启动器
/// 自己导出的包都可能带存档。CurseForge 清单里的文件落在按类型定的子目录里，到不了实例目录这一层，不用查。
fn ensure_pack_spares_instance_files(
    layout: &GameLayout,
    name: &str,
    archive: &PackArchive,
) -> Result<()> {
    let lands_on_owned = |path: &SafeRelativePath| {
        protected_landing(layout, name, path) == Some(ProtectedLanding::LauncherOwned)
    };
    let remote = match &archive.manifest.remote {
        RemoteFiles::Modrinth(files) => files.as_slice(),
        RemoteFiles::CurseForge(_) => &[],
    };
    let collision = remote
        .iter()
        .find(|file| lands_on_owned(&file.path))
        .map(|file| file.path.as_str())
        .or_else(|| {
            archive
                .overrides
                .iter()
                .find(|entry| lands_on_owned(&entry.path))
                .map(|entry| entry.entry_name.as_str())
        });
    match collision {
        Some(path) => Err(petalfall_modpack::Error::InstanceFileCollision {
            path: path.to_owned(),
            instance: name.to_owned(),
        }
        .into()),
        None => Ok(()),
    }
}

fn file_name_of(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

/// 预览里的 Mod 清单与其他可选文件。Mod 清单与 [`count_pack_mods`] 同一口径：直接落在 `mods/` 下的远程
/// 文件，加上覆盖层 `mods/` 下的 `.jar`；同一落点不分大小写只留一份，覆盖层胜出（它会盖掉下载来的那份）。
fn pack_entries(
    archive: &PackArchive,
    remote: &RemoteFacts,
    claimed: &HashSet<u32>,
) -> (Vec<PackModEntry>, Vec<PackModEntry>) {
    let mut mods: HashMap<String, PackModEntry> = HashMap::new();
    let mut extras = Vec::new();
    for entry in &remote.entries {
        let availability = match &entry.blocked {
            Some(item) if claimed.contains(&item.file_id) => PackFileAvailability::Claimed,
            Some(_) => PackFileAvailability::Blocked,
            None => PackFileAvailability::Download,
        };
        let item = PackModEntry {
            path: entry.destination.clone(),
            file_name: file_name_of(&entry.destination),
            origin: PackFileOrigin::Remote,
            optional: entry.optional,
            project_id: entry.project_id,
            file_id: entry.file_id,
            availability,
        };
        let key = entry.destination.to_lowercase();
        if directly_in_mods(&key) {
            mods.insert(key, item);
        } else if entry.optional {
            extras.push(item);
        }
    }
    for entry in &archive.overrides {
        let key = entry.path.as_str().to_lowercase();
        if directly_in_mods(&key) && key.ends_with(".jar") {
            mods.insert(
                key,
                PackModEntry {
                    path: entry.path.as_str().to_owned(),
                    file_name: file_name_of(entry.path.as_str()),
                    origin: PackFileOrigin::Override,
                    optional: false,
                    project_id: None,
                    file_id: None,
                    availability: PackFileAvailability::Bundled,
                },
            );
        }
    }
    let mut mods: Vec<PackModEntry> = mods.into_values().collect();
    mods.sort_by_cached_key(|entry| entry.path.to_lowercase());
    extras.sort_by_cached_key(|entry| entry.path.to_lowercase());
    (mods, extras)
}

fn preview_of(
    archive: &PackArchive,
    remote: RemoteFacts,
    claimed: &HashSet<u32>,
    blocked_files: Vec<BlockedFile>,
) -> ModpackPreview {
    let manifest = &archive.manifest;
    let (mods, optional_extras) = pack_entries(archive, &remote, claimed);
    let covered = override_landings(archive);
    ModpackPreview {
        format: manifest.format,
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        summary: manifest.summary.clone(),
        author: manifest.author.clone(),
        minecraft: manifest.minecraft.clone(),
        loader: manifest.loader.clone(),
        remote_files: remote.download_files(&covered),
        mod_files: count_pack_mods(
            remote.destinations(),
            archive.overrides.iter().map(|entry| entry.path.as_str()),
        ),
        remote_bytes: remote.download_bytes(&covered),
        override_files: archive.overrides.len(),
        override_bytes: archive.overrides_bytes,
        mods,
        optional_extras,
        bundled_jars: bundled_jars(
            archive
                .overrides
                .iter()
                .map(|entry| (entry.path.as_str(), entry.size)),
        ),
        blocked_files,
        left_out: archive.left_out.clone(),
    }
}

pub(crate) async fn read_pack_blocking(path: PathBuf) -> Result<PackArchive> {
    Ok(tokio::task::spawn_blocking(move || petalfall_modpack::read_pack(&path)).await??)
}

pub(crate) fn name_error(name: &str, rule: NameViolation) -> CoreError {
    CoreError::InstanceNameInvalid {
        name: name.to_owned(),
        rule,
    }
}

pub(crate) fn loader_choice(kind: PackLoaderKind) -> LoaderChoice {
    match kind {
        PackLoaderKind::Fabric => LoaderChoice::Fabric,
        PackLoaderKind::Quilt => LoaderChoice::Quilt,
        PackLoaderKind::Forge => LoaderChoice::Forge,
        PackLoaderKind::NeoForge => LoaderChoice::NeoForge,
    }
}

/// 整合包清单里的加载器种类，对应到版本 JSON 上探测出的种类。
fn detected_kind(kind: PackLoaderKind) -> LoaderKind {
    match kind {
        PackLoaderKind::Fabric => LoaderKind::Fabric,
        PackLoaderKind::Quilt => LoaderKind::Quilt,
        PackLoaderKind::Forge => LoaderKind::Forge,
        PackLoaderKind::NeoForge => LoaderKind::NeoForge,
    }
}

/// 盘上这个版本若认得出不是整合包要装在这个名字下的东西，说出它是什么（接在「它」后面的短语）；是同一个东西、
/// 或认不出它是别的东西时为 `None`。`loader` 为 `None` 表示这个名字下要装的是原版。
///
/// 原版的位置上，装着任何加载器、或继承着别的版本的都不是原版。加载器的位置上，探得到的加载器不是这一种、或
/// 除了它还装着别的（比如 OptiFine）才算；一个加载器都探不出来的版本 JSON 说不清是什么，照常重装。
fn occupied_by(found: &DiscoveredVersion, loader: Option<&PackLoader>) -> Option<String> {
    let kinds: Vec<LoaderKind> = found.loaders.iter().map(|loader| loader.kind).collect();
    let names = |kinds: &[LoaderKind]| {
        let names: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
        names.join("、")
    };
    match loader {
        None if !kinds.is_empty() => Some(format!("已安装 {}", names(&kinds))),
        None => found
            .json
            .inherits_from
            .as_deref()
            .map(str::trim)
            .filter(|parent| !parent.is_empty())
            .map(|parent| format!("继承自 {parent}")),
        Some(loader) => {
            let wanted = detected_kind(loader.kind);
            let others: Vec<LoaderKind> = kinds
                .iter()
                .copied()
                .filter(|kind| *kind != wanted)
                .collect();
            match others.len() {
                0 => None,
                // 要的那种也在：只说「装着 A、B」读起来像它已经是这个加载器了，把多出来的点出来。
                extra if extra < kinds.len() => Some(format!(
                    "除 {} 外还安装了 {}",
                    wanted.as_str(),
                    names(&others)
                )),
                _ => Some(format!("已安装 {}", names(&kinds))),
            }
        }
    }
}

/// 有的导出工具把 Forge 版本写成 `1.20.1-47.2.0`，安装器地址要的是不带 MC 前缀的部分。就地更新的计划报加载器
/// 版本时同样去掉前缀，命令层照这个写法转出。
pub fn strip_minecraft_prefix<'a>(version: &'a str, minecraft: &str) -> &'a str {
    version
        .strip_prefix(minecraft)
        .and_then(|rest| rest.strip_prefix('-'))
        .unwrap_or(version)
}

/// 原子地建实例目录（`versions/` 由调用方先建好）：同名目录已存在（含并发导入抢先建好，含名字是另一个目录
/// 的别名）即报重名。建成才置位 `created`。
///
/// 同步建：建目录与置位之间不能有让出点。导入的 future 随时可能被丢弃，异步建的话目录也许已经建出来、记号却
/// 没来得及置位，半成品就没人清了。只是一次建目录的系统调用，不值得为它挪到阻塞线程上。
pub(crate) fn create_instance_dir(
    version_dir: &Path,
    name: &str,
    created: &InstanceDirCreated,
) -> Result<()> {
    match std::fs::create_dir(version_dir) {
        Ok(()) => {
            created.set();
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(name_error(name, NameViolation::Duplicate))
        }
        Err(source) => Err(petalfall_base::Error::Io {
            path: version_dir.to_path_buf(),
            source,
        }
        .into()),
    }
}

pub(crate) async fn write_marker(version_dir: &Path, task_id: &str) -> Result<()> {
    let marker = IncompleteMarker::pending(
        IncompleteKind::Modpack {
            task_id: task_id.to_owned(),
        },
        now_millis(),
    );
    MarkerStore::for_version_dir(version_dir)
        .save(&marker)
        .await?;
    Ok(())
}

pub(crate) async fn remove_instance_dir(version_dir: &Path) -> Result<()> {
    tokio::fs::remove_dir_all(version_dir)
        .await
        .map_err(|source| {
            petalfall_base::Error::Io {
                path: version_dir.to_path_buf(),
                source,
            }
            .into()
        })
}

#[cfg(test)]
pub(crate) mod tests;
