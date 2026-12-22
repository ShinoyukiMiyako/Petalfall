//! 实例管理：列表、设置、内容、工作目录、删除、改名与侧栏固定。
//!
//! 实例就是游戏目录 `versions/` 下的一个版本目录，目录名即实例 id。这里的操作只碰本地文件，
//! 安装与补全在 [`crate::instance_install`]。id 来自前端，是不可信输入，拼进任何路径之前都先过
//! [`is_safe_instance_id`]。
//!
//! 改名与删除会牵连两类引用：别的实例经 `inheritsFrom` 依赖它（传统布局的加载器版本），这种情况
//! 直接拒绝（启动器自己落下、没人用的依赖版本目录不算，见 `blocking_dependents`）；配置里的侧栏固定、当前选中与固定服务器记住的实例由调用方拿到写锁后经
//! [`Petalfall::rename_instance_refs`] / [`Petalfall::forget_instance`] 同步再落盘，文件操作本身在快照上做，不占门面锁。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use petalfall_base::error_with_causes;
use petalfall_instance::{
    BrokenReason, BrokenVersion, DiscoveredVersion, Disposer, FileFault, IncompleteMarker,
    InstanceContent, LaunchHooks, LaunchHooksStore, MarkerStore, NameViolation, PETALFALL_META_DIR,
    PinsViolation, VersionProbe, VersionScan, VersionSettings, VersionSettingsStore, WorldEntry,
    check_instance_name, count_mod_files, count_resource_packs, count_worlds, dir_footprint,
    discover_versions, has_existing_mods_or_saves, is_backup_file_name, is_safe_instance_id,
    list_version_dirs, list_worlds, probe_version, read_instance_content, resolve_isolation,
};
use petalfall_launch::{QuickPlaySupport, path_char_outside_code_page, quick_play_support};
use petalfall_version::{LoaderInfo, VersionJson, identify_mc_version};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::InstanceError;
use crate::crashdiag::last_crash_at;
use crate::data_format::{GameDirCheck, GuardMode, is_missing};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::failure::FailureReason;
use crate::folders::same_path;
use crate::instance_install::Unrepairable;
use crate::modfs::try_exists;
use crate::modpack::{InstanceModpack, read_instance_modpack};
use crate::workdir::{read_version_json, version_json_path};

mod inheritance;
mod mutations;

#[allow(unused_imports)]
use self::inheritance::*;
pub(crate) use self::inheritance::{
    base_version_dependents, blocking_dependents, dependents_in, ensure_no_dependents,
    forget_base_versions_in, forget_departed_base_version, forget_unlanded_base_versions_in,
    has_instance_traces, hidden_base_version_ids, hide_base_versions, inheritance_root,
    is_unclaimed_base_version, read_base_versions, record_base_versions_in,
};
#[allow(unused_imports)]
use self::mutations::*;
pub(crate) use self::mutations::{java_readable_name, rewrite_version_id};

/// 侧栏最多固定的实例数。
pub const MAX_SIDEBAR_PINS: usize = 5;

/// 版本 JSON 没有声明 `javaVersion` 时用的 Java 主版本：只有 1.6 之前的老版本不带这个字段，
/// 它们都跑在 Java 8 上，官方启动器与启动流程取的是同一个值。
pub const LEGACY_JAVA_MAJOR: u32 = 8;

/// 列表阶段同时读取实例附属文件（设置、标记、mods 目录）的路数。
const LIST_CONCURRENCY: usize = 8;

/// 改名时旧版本 JSON 先挪到这个后缀的文件，新 JSON 写成功、其余文件也改完才删，失败时据此还原。
pub(crate) const RENAME_STAGED_SUFFIX: &str = concat!(".", petalfall_base::app_slug!(), "-rename");

/// 一个附属文件的读取结果。读不出来时带原因，不让一个坏文件拖垮整张列表，也不假装它是默认值。
/// 原因是种类加参数，界面按语言写句子；未完成标记带的是 [`FileFault`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readable<T, E = FailureReason> {
    Read(T),
    Unreadable(E),
}

/// 列表里的一个实例。
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceSummary {
    pub id: String,
    /// 实例目录 `versions/<id>`。
    pub dir: PathBuf,
    /// 版本 JSON 解析出的信息，或解析不了的原因。
    pub version: InstanceVersion,
    /// 实例设置（介绍、封面、隔离覆盖等）。
    pub settings: Readable<VersionSettings>,
    /// 未完成标记；`None` 表示文件齐全（或至少没有中断过的安装与修复）。
    pub incomplete: Option<Readable<IncompleteMarker, FileFault>>,
    /// 实例目录的创建时刻（Unix 毫秒）；文件系统不记录创建时间或目录读不出时为 `None`。
    pub created_at: Option<u64>,
    /// 实例目录或工作目录读不出来的原因；此时 `created_at` 或 Mod 数、存档数、隔离生效值为 `None`。
    pub dir_error: Option<FailureReason>,
    /// 从整合包导入时记下的整合包信息；`Read(None)` 表示不是整合包实例。
    pub modpack: Readable<Option<InstanceModpack>>,
    /// 是否为自托管签名整合包实例（检测 `<version_dir>/.petalfall/pack-sync-signed.json` 是否存在）。
    pub signed_pack: bool,
    /// 最近一次崩溃的时刻（Unix 毫秒）；`Read(None)` 表示没崩溃过。
    pub last_crash_at: Readable<Option<u64>>,
    /// 补全修不好的判定：只有版本 JSON 用不了（`version` 为 [`InstanceVersion::Broken`]）且补全会被拒绝时才有，
    /// 其中的原因与补全报的 [`CoreError::NotRepairable`] 里的逐字相同；修得好的损坏实例为 `None`。
    /// 版本 JSON 可用的实例不看，一律为 `None`（整合包没导入完这类拒绝从 `incomplete` 就看得出）。
    ///
    /// 版本 JSON 读不出来（[`BrokenReason::Unreadable`]）时，除了未完成标记是 modpack 的给重新导入那句，不论标记是不是
    /// install、有没有安装记录都修不好，原因是「版本 JSON 读不出来：」后接读盘错误连同系统给的原因。这一段是列表
    /// 扫描那一次读到的，补全时再读一次，系统给的原因可能不同（这一刻被占用、下一刻没有权限），两边只在这里可能差开。
    pub unrepairable: Option<Unrepairable>,
}

/// 实例的版本状态。
#[derive(Debug, Clone, PartialEq)]
pub enum InstanceVersion {
    Ready(ReadyVersion),
    Broken(BrokenReason),
}

impl InstanceVersion {
    /// 实例的名字是否落在启动时交给 Java 的路径上：没有继承别的版本时客户端 jar 与 natives 就在 `versions/<名字>` 里，
    /// 隔离时工作目录是它。落在路径上的名字含 Java 读不了的字符就一定启动不了。说不准的（损坏、读不出隔离）为 false。
    pub fn name_is_on_java_path(&self) -> bool {
        match self {
            InstanceVersion::Ready(version) => {
                version.bases.is_empty() || version.isolated == Some(true)
            }
            InstanceVersion::Broken(_) => false,
        }
    }
}

/// 版本 JSON 可用的实例。
#[derive(Debug, Clone, PartialEq)]
pub struct ReadyVersion {
    /// 原版版本号；识别不出时为 `None`。
    pub mc_version: Option<String>,
    pub loaders: Vec<LoaderInfo>,
    /// 版本 JSON 的 `type`（release / snapshot / old_beta / old_alpha）。
    pub release_type: Option<String>,
    pub is_release: bool,
    /// 需要的 Java 主版本；继承链断了（父版本不在）时为 `None`。
    pub java_major: Option<u32>,
    /// 支持哪些直达方式（进入存档、加入服务器）；继承链断了时为 `None`。
    pub quick_play: Option<QuickPlaySupport>,
    /// 继承链上除它自己以外的版本 id，由近及远，口径同 [`Petalfall::inheritance_chain`]。
    pub bases: Vec<String>,
    /// 工作目录 `mods/` 下的 Mod 文件数；设置文件读不出定不了工作目录、或工作目录读不出时为 `None`。
    pub mod_count: Option<u32>,
    /// 工作目录 `saves/` 下的存档数，口径同 [`count_worlds`]；何时为 `None` 同 `mod_count`。
    pub world_count: Option<u32>,
    /// 工作目录 `resourcepacks/` 下的资源包数，口径同 [`count_resource_packs`]（与
    /// [`Petalfall::instance_content`] 列出的资源包一一对应）；何时为 `None` 同 `mod_count`。
    pub resource_pack_count: Option<u32>,
    /// 隔离的生效值（实例覆盖、全局档位与磁盘上已有数据共同决定）；何时为 `None` 同 `mod_count`。
    pub isolated: Option<bool>,
}

/// 删除前的预览：会一起删掉的存档、占用空间与依赖它的实例。
#[derive(Debug, Clone, PartialEq)]
pub struct DeletionPreview {
    pub id: String,
    pub dir: PathBuf,
    /// 实例目录里的存档（隔离的存档随实例删除；共用 `.minecraft/saves` 的不受影响，不在这里）。
    pub worlds: Vec<WorldEntry>,
    pub size_bytes: u64,
    pub file_count: u64,
    /// 经 `inheritsFrom` 依赖它、要玩家先处理的实例（启动器自己落下、没人用的依赖版本目录不算）；非空时删除
    /// 会被拒绝。
    pub dependents: Vec<String>,
    /// 这个实例名下存档备份的目录。备份不随实例删除。
    pub backups_dir: PathBuf,
    /// 这个实例名下的备份份数（各存档清单的条目数之和）。
    pub backup_count: u32,
}

/// 读一次侧栏固定的结果，见 [`Petalfall::read_sidebar_pins`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarPins {
    /// 侧栏要显示的固定，保持配置里的顺序，重复的只留第一项。
    pub shown: Vec<String>,
    /// 确认已不在游戏目录里的固定项，按配置里的顺序、不重复，经 [`Petalfall::prune_sidebar_pins`] 从配置里去掉。
    pub gone: Vec<String>,
    /// 读的那一刻的游戏目录与配置里的整份固定列表：去掉之前据此确认配置在读完之后没被别处改过。
    game_dir: PathBuf,
    pinned: Vec<String>,
}

impl Petalfall {
    /// 实例目录路径；id 不能安全拼进路径时报 [`InstanceError::InvalidId`]。不检查目录是否存在。
    pub fn instance_dir(&self, id: &str) -> Result<PathBuf> {
        if !is_safe_instance_id(id) {
            return Err(InstanceError::InvalidId { id: id.to_owned() }.into());
        }
        Ok(self.layout().version_dir(id))
    }

    /// 已存在的实例目录；不存在报 [`CoreError::VersionNotInstalled`]。
    pub async fn existing_instance_dir(&self, id: &str) -> Result<PathBuf> {
        let dir = self.instance_dir(id)?;
        match tokio::fs::metadata(&dir).await {
            Ok(meta) if meta.is_dir() => Ok(dir),
            Ok(_) => Err(not_installed(id)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(not_installed(id)),
            Err(source) => Err(petalfall_base::Error::Io { path: dir, source }.into()),
        }
    }

    /// 实例的会话日志目录，日志页与崩溃报告读的启动日志都在这里。实例不存在报 [`CoreError::VersionNotInstalled`]，
    /// 日志目录本身可能还没建。
    pub async fn session_logs_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(petalfall_launch::logfile::logs_dir(
            &self.existing_instance_dir(id).await?,
        ))
    }

    /// `versions/` 下全部实例目录名（含版本 JSON 损坏的），按名升序。
    pub async fn instance_names(&self) -> Result<Vec<String>> {
        Ok(list_version_dirs(self.game_dir())
            .await?
            .unwrap_or_default())
    }

    /// 列出全部实例：版本信息、设置、未完成标记、Mod 与存档数、隔离生效值、整合包来源、最近崩溃时刻
    /// 与创建时间一次给齐。
    ///
    /// Mod 数只数 `mods/` 下的文件，不解析 jar；存档数只数 `saves/` 下的文件夹，不读 level.dat；
    /// 版本 JSON 解析走进程内缓存，文件没变就不重读。玩家没建过的依赖版本目录不列出。
    ///
    /// 扫描之前以「使用」方式核对游戏目录的数据格式记号（[`Petalfall::guard_game_dir`]）：号比这一版新、
    /// 记号读不懂、时限内看不出结论都直接报错，一个实例文件也不读。游戏目录不存在时交回空列表。
    pub async fn list_instances(&self) -> Result<Vec<InstanceSummary>> {
        // 关卡已在时限内判定目录不存在：不再去看第二遍，也不扫描关卡之后才冒出来、没核对过记号的目录。
        if self.guard_game_dir(GuardMode::Use).await? == GameDirCheck::Absent {
            return Ok(Vec::new());
        }
        let mut scan = discover_versions(self.game_dir()).await?;
        // 先算再隐藏：这两项要沿继承链走，隐藏的版本可能正是链上的一环。
        let javas = java_majors(&scan);
        let quick_plays = quick_play_supports(&scan);
        let mut chains = inheritance_chains(&scan);
        hide_base_versions(self.game_dir(), &mut scan).await;
        let mut entries: Vec<Entry> = scan
            .versions
            .into_iter()
            .map(|version| {
                let java = javas.get(&version.id).copied().flatten();
                let quick_play = quick_plays.get(&version.id).copied().flatten();
                let bases = chains
                    .remove(&version.id)
                    .expect("继承链按同一份扫描结果算，每个版本都有");
                Entry::Found(Box::new(version), java, quick_play, bases)
            })
            .chain(scan.broken.into_iter().map(Entry::Broken))
            .collect();
        entries.sort_by_cached_key(|entry| entry.id().to_lowercase());

        let game_dir = self.game_dir().to_path_buf();
        let policy = self.config().isolation_policy;
        let permits = Arc::new(Semaphore::new(LIST_CONCURRENCY));
        let total = entries.len();
        let mut set = JoinSet::new();
        for (index, entry) in entries.into_iter().enumerate() {
            let permits = permits.clone();
            let game_dir = game_dir.clone();
            set.spawn(async move {
                let _permit = permits.acquire_owned().await.expect("列表的信号量从不关闭");
                (index, summarize(&game_dir, policy, entry).await)
            });
        }
        let mut slots: Vec<Option<InstanceSummary>> = vec![None; total];
        while let Some(joined) = set.join_next().await {
            let (index, summary) = joined?;
            slots[index] = Some(summary);
        }
        Ok(slots
            .into_iter()
            .map(|slot| slot.expect("每个实例都有一份结果"))
            .collect())
    }

    /// 读取实例设置；没有自定义过时为默认值。
    pub async fn instance_settings(&self, id: &str) -> Result<VersionSettings> {
        let dir = self.existing_instance_dir(id).await?;
        Ok(VersionSettingsStore::for_version_dir(&dir).load().await?)
    }

    /// 整份写入实例设置；任一字段不合法报 [`InstanceError::InvalidSettings`]，不改动文件。保存后删掉
    /// 卡面图片目录里不再被引用的图片（玩家清除图片、换回方块时旧文件随之删掉）。
    ///
    /// `cover_image_hue` 不经这里写，给了也不算数：方块图片没换时沿用盘上记的，换掉或清掉时一起清空，
    /// 只有导入图片（[`Petalfall::import_cover_image`]）写它。
    ///
    /// 先以「使用」方式核对游戏目录的数据格式记号，被拒时原样报错、什么都不写：任务重试与列实例被拒后
    /// 留下的旧列表都不经过列实例，不能指望调用方核对过。
    pub async fn set_instance_settings(&self, id: &str, settings: &VersionSettings) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        // 调用方多半是拿读到的设置改了几项再整份写回：清掉方块图片时带着的旧色调不该让校验拒掉这次保存
        let settings = VersionSettings {
            cover_image_hue: None,
            ..settings.clone()
        };
        settings
            .validate()
            .map_err(|violation| InstanceError::InvalidSettings {
                field: violation.field,
                reason: violation.reason,
            })?;
        let dir = self.existing_instance_dir(id).await?;
        crate::cover_image::save_settings_and_prune(&dir, &settings).await
    }

    /// 读取实例的启动前后命令与环境变量；没设过时为默认值。
    pub async fn launch_hooks(&self, id: &str) -> Result<LaunchHooks> {
        let dir = self.existing_instance_dir(id).await?;
        Ok(LaunchHooksStore::for_version_dir(&dir).load().await?)
    }

    /// 整份写入实例的启动前后命令与环境变量；任一项不合法报 [`InstanceError::InvalidSettings`]，不改动文件。
    /// 与实例设置一样先以「使用」方式核对游戏目录的数据格式记号。
    pub async fn set_launch_hooks(&self, id: &str, hooks: &LaunchHooks) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        hooks
            .validate()
            .map_err(|violation| InstanceError::InvalidSettings {
                field: violation.field,
                reason: violation.reason,
            })?;
        let dir = self.existing_instance_dir(id).await?;
        Ok(LaunchHooksStore::for_version_dir(&dir).save(hooks).await?)
    }

    /// 版本 JSON 可用的实例；目录不在报未安装，JSON 缺失或损坏报 [`InstanceError::Broken`]。
    pub async fn instance_version(&self, id: &str) -> Result<DiscoveredVersion> {
        let dir = self.existing_instance_dir(id).await?;
        match probe_version(self.game_dir(), id).await? {
            VersionProbe::Found(version) => Ok(*version),
            VersionProbe::Broken(broken) => {
                tracing::warn!(id, dir = %dir.display(), reason = ?broken.reason, "实例版本 JSON 不可用");
                Err(InstanceError::Broken {
                    id: id.to_owned(),
                    reason: broken_reason_text(&broken.reason),
                }
                .into())
            }
        }
    }

    /// 实例的资源包、光影包与存档（从它的工作目录读）。
    pub async fn instance_content(&self, id: &str) -> Result<InstanceContent> {
        let resolved = self.resolve_working_dir(id).await?;
        Ok(read_instance_content(&resolved.working_dir).await?)
    }
}

fn not_installed(id: &str) -> CoreError {
    CoreError::VersionNotInstalled { id: id.to_owned() }
}

/// 损坏原因的中文说明，错误信息与诊断包用。实例列表交出去的是 [`BrokenReason`] 的种类与参数，句子由界面按语言写，
/// 简体中文那一份（`app/src/copy/instance-state.zh-CN.ts`）与这里逐字相同，改的时候两边一起改。
pub fn broken_reason_text(reason: &BrokenReason) -> String {
    match reason {
        BrokenReason::MissingJson => "缺少版本 JSON".to_owned(),
        BrokenReason::Parse { message, .. } => format!("版本 JSON 损坏：{message}"),
        BrokenReason::Unreadable(fault) => format!("无法读取版本 JSON：{}", fault.message),
    }
}

/// 读实例目录里的未完成标记，读不出来的带上是哪个文件、底层给的原因。没有标记为 `None`。
pub(crate) async fn read_marker(dir: &Path) -> Option<Readable<IncompleteMarker, FileFault>> {
    let store = MarkerStore::for_version_dir(dir);
    match store.load().await {
        Ok(marker) => marker.map(Readable::Read),
        Err(err) => Some(Readable::Unreadable(FileFault::new(store.path(), &err))),
    }
}

enum Entry {
    Found(
        Box<DiscoveredVersion>,
        Option<u32>,
        Option<QuickPlaySupport>,
        Vec<String>,
    ),
    Broken(BrokenVersion),
}

impl Entry {
    fn id(&self) -> &str {
        match self {
            Entry::Found(version, ..) => &version.id,
            Entry::Broken(broken) => &broken.id,
        }
    }
}

/// 一个实例的摘要。不返回 `Result`：读不出来的都标在这个实例上，一个实例不该让整张列表失败。
async fn summarize(
    game_dir: &Path,
    policy: petalfall_instance::IsolationPolicy,
    entry: Entry,
) -> InstanceSummary {
    let (id, dir) = match &entry {
        Entry::Found(version, ..) => (version.id.clone(), version.dir.clone()),
        Entry::Broken(broken) => (broken.id.clone(), broken.dir.clone()),
    };
    let settings = match VersionSettingsStore::for_version_dir(&dir).load().await {
        Ok(settings) => Readable::Read(settings),
        Err(err) => {
            let reason = FailureReason::from(&CoreError::from(err));
            tracing::warn!(id, error = %reason, "实例设置读不出来");
            Readable::Unreadable(reason)
        }
    };
    let incomplete = read_marker(&dir).await;
    if let Some(Readable::Unreadable(fault)) = &incomplete {
        tracing::warn!(id, error = %fault.message, "未完成标记读不出来");
    }
    // 整合包信息与崩溃记录是附属文件：读不出来只标在这一个实例上，和设置文件同一口径。
    let modpack = match read_instance_modpack(&dir).await {
        Ok(modpack) => Readable::Read(modpack),
        Err(err) => {
            let reason = FailureReason::from(&err);
            tracing::warn!(id, error = %reason, "整合包信息读不出来");
            Readable::Unreadable(reason)
        }
    };
    let signed_pack_path = dir
        .join(PETALFALL_META_DIR)
        .join(crate::pack_signed::BINDING_FILE);
    let signed_pack = match try_exists(&signed_pack_path).await {
        Ok(exists) => exists,
        Err(err) => {
            let reason = error_with_causes(&err);
            tracing::warn!(id, error = %reason, "签名整合包绑定探测失败");
            false
        }
    };
    let last_crash_at = match last_crash_at(&dir).await {
        Ok(at) => Readable::Read(at),
        Err(err) => {
            let reason = FailureReason::from(&err);
            tracing::warn!(id, error = %reason, "崩溃记录读不出来");
            Readable::Unreadable(reason)
        }
    };
    let mut dir_error = None;
    let created_at = match tokio::fs::metadata(&dir).await {
        // created() 报错只意味着这个文件系统不记录创建时间。
        Ok(meta) => meta.created().ok().and_then(unix_millis),
        Err(source) => {
            let reason = FailureReason::Io {
                path: dir.clone(),
                error: error_with_causes(&source),
            };
            tracing::warn!(id, error = %reason, "实例目录读不出来");
            dir_error = Some(reason);
            None
        }
    };

    let mut unrepairable = None;
    let version = match entry {
        Entry::Broken(broken) => {
            // 这一项只对版本 JSON 用不了的实例给出，所以只在这里多读安装记录：列表是热路径，完好的实例一个文件也
            // 不多读。读不出的标记当作没有，与补全同一口径。
            let previous = match &incomplete {
                Some(Readable::Read(marker)) => Some(marker),
                Some(Readable::Unreadable(_)) | None => None,
            };
            unrepairable =
                crate::instance_install::unrepairable(game_dir, &id, previous, &broken).await;
            InstanceVersion::Broken(broken.reason)
        }
        Entry::Found(version, java_major, quick_play, bases) => {
            let workdir = match &settings {
                Readable::Read(settings) => {
                    match workdir_facts(game_dir, &id, policy, settings, &version).await {
                        Ok(facts) => Some(facts),
                        Err(err) => {
                            let reason = FailureReason::from(&err);
                            tracing::warn!(id, error = %reason, "工作目录读不出来");
                            dir_error.get_or_insert(reason);
                            None
                        }
                    }
                }
                Readable::Unreadable(_) => None,
            };
            InstanceVersion::Ready(ReadyVersion {
                mc_version: identify_mc_version(&version.json).value,
                is_release: version.is_release(),
                release_type: version.json.release_type.clone(),
                loaders: version.loaders,
                java_major,
                quick_play,
                bases,
                mod_count: workdir.map(|facts| facts.mods),
                world_count: workdir.map(|facts| facts.worlds),
                resource_pack_count: workdir.map(|facts| facts.resource_packs),
                isolated: workdir.map(|facts| facts.isolated),
            })
        }
    };
    InstanceSummary {
        id,
        dir,
        version,
        settings,
        incomplete,
        created_at,
        dir_error,
        modpack,
        signed_pack,
        last_crash_at,
        unrepairable,
    }
}

/// 工作目录里列表要的 Mod 数、存档数、资源包数与隔离生效值。三个数同是 `u32`，按名字取，免得排错位置。
#[derive(Clone, Copy)]
struct WorkdirFacts {
    mods: u32,
    worlds: u32,
    resource_packs: u32,
    isolated: bool,
}

/// 任一项读不出就整组不给：列表把原因记进 `dir_error`，几个数一起为 `None`。
async fn workdir_facts(
    game_dir: &Path,
    id: &str,
    policy: petalfall_instance::IsolationPolicy,
    settings: &VersionSettings,
    version: &DiscoveredVersion,
) -> Result<WorkdirFacts> {
    let resolved = resolve_isolation(
        game_dir,
        id,
        policy,
        settings.isolation,
        version.has_mod_loader(),
        version.is_release(),
    )
    .await?;
    let mods = count_mod_files(&resolved.working_dir.join("mods")).await?;
    let worlds = count_worlds(&resolved.working_dir.join("saves")).await?;
    let resource_packs = count_resource_packs(&resolved.working_dir.join("resourcepacks")).await?;
    Ok(WorkdirFacts {
        mods,
        worlds,
        resource_packs,
        isolated: resolved.isolated,
    })
}

fn unix_millis(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
}

#[cfg(test)]
pub(crate) mod tests;
