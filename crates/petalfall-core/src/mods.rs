//! 实例内的 Mod：安装、更新、移除、启停与列表。
//!
//! 安装不是「下一个文件」这么简单：一次安装是一份计划（玩家选的那个 Mod + 它的必需前置，见
//! [`crate::deps`]），整份计划要么全部落盘、要么一个文件都不落。为此走三段式——先全部下到工作目录
//! 元数据目录下的暂存区，逐个校验完整性契约，全过之后才移进 `mods/`。半套安装比装不上更难排查：
//! 玩家拿到的是一个「装了却进不去」的实例，而缺的那一半没有任何记录可查。
//!
//! 落盘之后、报成功之前必须写卷宗（[`crate::ledger`]）与变更历史（[`crate::history`]）。卷宗是 Mod
//! 身份的唯一来源，历史是回滚的唯一凭据，报成功却没写等于凭空造出一批查无此人的 jar。
//!
//! 目标已被同一工程的旧版本占着时走更新路径：旧文件就地改名为 `<旧文件名>.old` 留在 `mods/`，
//! 新文件移入，历史记 [`HistoryEvent::Update`]。那个 `.old` 就是回滚的全部凭据，没有它「更新」就是
//! 一条单行道。启用状态是玩家对这个 Mod 的决定，换版本不改它：旧文件是停用态时新文件也以停用态落盘。
//!
//! 换掉旧文件只对玩家点名要装、要更新的那个 Mod 与作者钉了更新版本的前置。别的前置在实例里已有同一个 Mod
//! 时保留原来那份（见 [`kept_copy`]）：计划认不出的，下载后读得到 Mod 标识，在这里认。升级游戏版本时例外，见
//! [`Petalfall::update_mod_for_upgrade`]。
//!
//! 实例的 mods 目录随版本隔离判定走：隔离版本落到 `versions/<id>/mods`，共享版本落到游戏目录的
//! `mods`。判定读版本级隔离覆盖，与启动链路同一套输入，避免「装进去的 mod 启动时不生效」。
//!
//! 所有改动 mods 目录的操作都在该目录的写锁下进行，并在动第一个文件前探测占用（游戏运行时 jar 被
//! JVM 打开着，Windows 上既不能改名也不能删）。
//!
//! 会写实例的每个公开入口都先以「使用」方式核对游戏目录的数据格式记号，再解析实例、碰任何文件或发请求：
//! 任务中心的重试、列实例被拒之后前端留着的旧列表，都会不经列实例直接调进来，不能指望调用方核对过。
//!
//! 玩家拖进来的本地 jar 走 [`Petalfall::add_local_mods`]：同样先进暂存再移进 `mods/`、同样在写锁下、同样记
//! 历史，但没有平台版本可记，所以不写卷宗，也不顶替已有文件。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use petalfall_download::DownloadTask;
use petalfall_instance::{
    DiscoveredVersion, Disposer, PETALFALL_META_DIR, VersionSettingsStore, discover_version,
};
use petalfall_modplatform::{
    DISABLED_SUFFIX, ForgeDescriptor, InstalledMod, ModVersionInfo, Platform, disable_mod,
    enable_mod, parse_mod_metadata, scan_mods_dir_cached,
};
use serde::Serialize;

use crate::blocked::{BlockedFile, ClaimedCopy, place_claimed, single_blocked};
use crate::compat::instance_forge_descriptor;
use crate::data_format::GuardMode;
use crate::deps::{InstallPlan, PlannedItem, SkipNote};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;
use crate::history::HistoryEvent;
use crate::ledger::{Ledger, LedgerEntry, UpdateHold};
use crate::modfs::{
    MODS_DIR, ensure_not_held, is_plain_file_name, ledger_key, lock_mods_dir, now_unix,
    numbered_backup_name, present, refuse, try_exists,
};
use crate::resources::curseforge_fallback_url;

/// 暂存区目录名，位于 `<工作目录>/<元数据目录>/staging`。每次安装在其下另开一个独立子目录。
///
/// 与 mods 目录同处一个工作目录之下，「暂存 -> mods」必定是同卷改名，不会出现移到一半的半截文件。
/// 每次安装各用一个子目录：两个实例共享工作目录时并发安装同名文件，不会互相覆盖或删掉对方的暂存。
pub(crate) const STAGING_DIR: &str = "staging";

/// Mod 元数据缓存文件名，位于 `<工作目录>/<元数据目录>/`。
///
/// 解析一个 jar 的元数据要开一次 zip 并读完整份中央目录；mods 目录只在装/删 Mod 时才变。缓存是纯派生
/// 数据，删了只是下次慢一轮。所有扫 mods 目录的地方都从 [`InstanceDirs`] 取这条路径，拼错一处就是
/// 一份永远命不中的缓存，而且不会报任何错。
const MOD_METADATA_CACHE_FILE: &str = "mod-metadata-cache.json";

/// Mod 字节码索引缓存文件名，与元数据缓存同处一处。只在依赖检查挑出孤儿前置的候选时才读写（见
/// [`petalfall_modplatform::classrefs`]），同样是派生数据，删了只是下次重读一轮。
const MOD_CLASS_INDEX_CACHE_FILE: &str = "mod-class-index.json";

/// 被顶替的文件在卷宗里查无来源时，更新事件里记下的旧版本。
///
/// 手动丢进 `mods/` 的 jar 没有任何版本信息可继承。写一个明确的「未知」而不是编一个版本号——历史是
/// 证据，编造的证据比没有更坏。
const UNKNOWN_VERSION: &str = "未知";

/// 一次模组安装（或更新）的结果，描述的是玩家主动选的那个 Mod。
///
/// 本次连带装上的前置的落盘明细记在变更历史里，而不是塞进本结构——调用方要的是「我点的那个装到哪了」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModInstallOutcome {
    /// 落盘的模组文件名（磁盘上的原名，顶替了停用态的旧文件时带 `.disabled`）；它自己作为前置安装、实例里已有
    /// 而没装时是保留的那一份。
    pub file_name: String,
    /// 模组文件完整路径。
    pub path: PathBuf,
    /// 来源平台。
    pub platform: Platform,
    /// 这个版本要的必需前置里没有照办的，见 [`InstallPlan::unmet`]；另含落盘时没照办的作者钉的版本
    /// （[`SkipNote::KeptExisting`]）。
    pub skipped: Vec<SkipNote>,
    /// 计划要装、落盘前认出实例里已有同一个 Mod 而没装的前置（工程标识）。
    pub kept: Vec<String>,
}

/// 一个实例与 Mod 相关的全部目录，同源于一次隔离判定；外加读这些 jar 时看哪份描述文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstanceDirs {
    /// 运行工作目录。
    pub(crate) working_dir: PathBuf,
    /// `<工作目录>/mods`。
    pub(crate) mods_dir: PathBuf,
    /// mods 目录旁边那份元数据缓存的落点。
    pub(crate) metadata_cache: PathBuf,
    /// 字节码索引缓存的落点。
    pub(crate) class_index_cache: PathBuf,
    /// 实例的加载器读 jar 里的哪一份 Forge 系描述文件。
    pub(crate) descriptor: ForgeDescriptor,
}

impl InstanceDirs {
    /// 工作目录定了，mods 目录与元数据缓存的落点随之确定。启动链路已经按这一局的隔离算好工作目录，
    /// 从这里取，不再判一遍隔离。
    pub(crate) fn in_working_dir(version: &DiscoveredVersion, working_dir: PathBuf) -> Self {
        Self {
            descriptor: instance_forge_descriptor(version),
            mods_dir: working_dir.join(MODS_DIR),
            metadata_cache: working_dir
                .join(PETALFALL_META_DIR)
                .join(MOD_METADATA_CACHE_FILE),
            class_index_cache: working_dir
                .join(PETALFALL_META_DIR)
                .join(MOD_CLASS_INDEX_CACHE_FILE),
            working_dir,
        }
    }
}

/// 直接删除文件，不进回收站。升级回滚用它撤掉启动器在那次升级里自己装进来的前置：回滚就是要回到升级之前，
/// 这些文件随时能重新下载。
pub struct Unlink;

impl Disposer for Unlink {
    fn dispose(&self, path: &Path) -> petalfall_instance::Result<()> {
        std::fs::remove_file(path).map_err(|source| petalfall_instance::Error::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

/// 已装 Mod 在卷宗里的平台来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModSource {
    /// 来源平台。
    pub platform: Platform,
    /// 工程标识。
    pub project_id: String,
    /// 已装版本标识。
    pub version_id: String,
    /// 已装版本号；卷宗里没记为 `None`。
    pub version_number: Option<String>,
    /// 工程标题；卷宗里没记为 `None`。
    pub title: Option<String>,
    /// 作为谁的前置被带进来的（project_id）；玩家主动装的为 `None`。
    pub dependency_of: Option<String>,
    /// 这个 Mod 装进实例的时刻（unix 秒），取卷宗原值。
    pub installed_at: i64,
    /// 更新检查设置；没设置为 `None`（序列化为 `null`）。
    pub update_hold: Option<UpdateHold>,
}

/// 批量启停里一个文件的结果。
#[derive(Debug)]
pub struct ModToggleOutcome {
    /// 入参里的文件名，原样带回。
    pub file_name: String,
    /// 切换后的磁盘路径，或这一个文件失败的原因。
    pub result: Result<PathBuf>,
}

/// 添加本地 jar 时一个文件的结果。
#[derive(Debug)]
pub struct LocalModOutcome {
    /// 入参里的路径，原样带回。
    pub source: PathBuf,
    /// 落进 mods 目录的文件名，或这一个文件没加成的原因。
    pub result: Result<String>,
}

/// 本地 jar 为什么加不进实例。`Display` 是简体中文的那一句；种类与参数平铺在命令错误的 `detail` 里，别的界面语言
/// 按它写句子（`app/src/copy/backend-errors.*.ts`）。`file_name` 是要加的文件，`existing` 是实例里已有的那个。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum LocalModRefusal {
    #[error("{file_name} 不是 .jar 文件")]
    NotJar { file_name: String },
    #[error("{file_name} 不是可放入 mods 目录的文件名")]
    UnusableName { file_name: String },
    #[error("{file_name} 不是文件")]
    NotFile { file_name: String },
    #[error("{file_name} 是空文件")]
    Empty { file_name: String },
    /// 启用与停用的同名文件都算。
    #[error("mods 目录中已有 {file_name}。请先移除该文件再添加")]
    NameTaken { file_name: String },
    /// `mod_id` 相同。
    #[error("实例中已有同一个 Mod（{existing}）。请先移除该 Mod 再添加")]
    ModInstalled { existing: String },
}

/// 实例 Mod 列表的一项：磁盘扫描结果 + 卷宗 join 出的来源与图标。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceMod {
    /// 磁盘扫描结果（路径、文件名、启用态、大小、修改时刻、jar 内元数据）。
    #[serde(flatten)]
    pub installed: InstalledMod,
    /// 工程图标地址（平台给的远程图片）；来源不明或平台没给为 `None`。
    pub icon_url: Option<String>,
    /// 平台来源；卷宗里没有这个文件（手动丢进来、还没被识别）为 `None`。
    pub source: Option<ModSource>,
}

/// 一个进入下载队列的计划项：计划里的原始信息 + 它在暂存区的落点与完整性契约。
struct StagedItem {
    version: ModVersionInfo,
    title: Option<String>,
    icon_url: Option<String>,
    required_by: Option<String>,
    /// 见 [`PlannedItem::replaces`]。
    replaces: Option<String>,
    /// 见 [`PlannedItem::pinned_by`]。
    pinned_by: Option<String>,
    /// 平台给的文件名，也是最终落进 `mods/` 的名字。
    file_name: String,
    /// 下载任务，`dest` 指向暂存区。
    task: DownloadTask,
    /// 手动下载认领到的副本：有它时不下载，从这里复制进暂存区，任务只用来核对大小与哈希。
    claimed: Option<PathBuf>,
    /// 校验通过后的 SHA-1：平台声明了就是它，没声明就是对暂存文件的实测值。
    sha1: Option<String>,
}

/// 被本次安装顶替掉的旧文件。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Replaced {
    /// 旧文件的启用态文件名（卷宗的 join 键）。
    old_file: String,
    /// 旧文件对应的平台版本标识；卷宗里查不到时为 [`UNKNOWN_VERSION`]。
    from_version: String,
    /// 旧版本号；卷宗里没记为 `None`。
    from_version_number: Option<String>,
}

/// 一个文件真正落进 `mods/` 之后的事实，供随后写卷宗与历史。
struct Placement {
    /// 启用态文件名，卷宗与历史都按它记。
    file_name: String,
    /// 实际落盘的文件名：顶替的旧文件是停用态时比 `file_name` 多一个 `.disabled`。
    disk_name: String,
    version: ModVersionInfo,
    title: Option<String>,
    icon_url: Option<String>,
    sha1: Option<String>,
    required_by: Option<String>,
    /// 走更新路径时被备份掉的旧文件；新装为 `None`。
    replaced: Option<Replaced>,
    /// 旧文件实际改成的备份名，与 `replaced` 同为 `Some` 或同为 `None`。
    backup_file: Option<String>,
}

/// 计划里哪些项在实例里已有同一个 Mod 时保留原来那份，见 [`kept_copy`]。
#[derive(Clone, Copy)]
enum KeepExisting {
    /// 计划带进来的前置；主项是玩家点名安装或更新的，照旧换掉旧文件。
    Dependencies,
    /// 连主项在内：它自己就是作为前置安装的。
    All,
    /// 一项都不保留：升级游戏版本。
    Nothing,
}

impl KeepExisting {
    fn covers(self, item: &StagedItem) -> bool {
        match self {
            KeepExisting::Dependencies => item.required_by.is_some(),
            KeepExisting::All => true,
            KeepExisting::Nothing => false,
        }
    }
}

/// 一批文件落位的结果。
#[derive(Default)]
struct Committed {
    /// 玩家选的那一项此刻在磁盘上的文件名；它不在这一批里（已满足、不用下载）时为 `None`。
    main: Option<String>,
    /// 实例里已有、没有落盘的前置（工程标识）。
    kept: Vec<String>,
    /// 其中作者钉了版本、没有照办的说明。
    notes: Vec<SkipNote>,
}

impl Petalfall {
    /// 按安装计划把某平台上的一个模组版本（连同它的必需前置）安装到指定实例的 mods 目录。
    ///
    /// `project_id` / `mod_version_id` 的语义随平台而定：Modrinth 为工程 id/slug 与版本 id；CurseForge
    /// 为数字 modId 与 fileId（以十进制字符串传入）。
    ///
    /// 流程：[`Petalfall::plan_install`] 算出计划 -> 全部文件下到暂存区 -> 逐个校验 sha1/大小 -> 全过才
    /// 移入 `mods/` -> 写卷宗与变更历史 -> 报成功。校验没全过就一个文件都不移，清掉暂存并冒泡错误。
    /// 计划里 `already_satisfied` 的项直接跳过：同工程同版本的文件已经躺在 `mods/` 里。
    pub async fn install_mod(
        &self,
        version_id: &str,
        platform: Platform,
        project_id: &str,
        mod_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        self.install_as(
            version_id,
            platform,
            project_id,
            mod_version_id,
            KeepExisting::Dependencies,
            events,
        )
        .await
    }

    /// 与 [`Petalfall::install_mod`] 相同，只是这个 Mod 是作为别的 Mod 的前置装的（安装计划带进来的前置逐个安装时）：
    /// 实例里已有同一个 Mod 时保留原来那份，什么都不换，结果的 `kept` 里写着它。
    pub async fn install_dependency(
        &self,
        version_id: &str,
        platform: Platform,
        project_id: &str,
        mod_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        self.install_as(
            version_id,
            platform,
            project_id,
            mod_version_id,
            KeepExisting::All,
            events,
        )
        .await
    }

    async fn install_as(
        &self,
        version_id: &str,
        platform: Platform,
        project_id: &str,
        mod_version_id: &str,
        keep: KeepExisting,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        emit(
            events,
            CoreEvent::stage(format!(
                "准备从 {} 安装 Mod 到 {version_id}",
                platform.display_name()
            )),
        );
        let plan = self
            .plan_install(version_id, platform, project_id, mod_version_id, &[])
            .await?;
        self.install_planned(
            version_id,
            plan,
            (platform, project_id, mod_version_id),
            keep,
            events,
        )
        .await
    }

    /// 补装一个已装 Mod 缺的必需前置：按它装着的平台版本 `mod_version_id` 算安装计划，只安装计划里的前置，
    /// 主项一概不动。返回没有照办的必需前置说明，见 [`InstallPlan::unmet`]。
    ///
    /// 补装计划在确认时算好、任务稍后才执行，中间这个 Mod 可能已被更新、换了版本或移除。此时它的这一版已不在
    /// 实例里，什么都不装，只返回一条说明：照 [`Petalfall::install_mod`] 的口径继续，就会把它降回计划时的版本，
    /// 或把已移除的 Mod 当成新装重新装回来。
    pub async fn install_missing_dependencies(
        &self,
        version_id: &str,
        platform: Platform,
        project_id: &str,
        mod_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<Vec<SkipNote>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let plan = self
            .plan_install(version_id, platform, project_id, mod_version_id, &[])
            .await?;
        let Some(root) = plan.items.first() else {
            return Err(CoreError::ModVersionNotFound {
                platform: platform.display_name(),
                project_id: project_id.to_owned(),
                version_id: mod_version_id.to_owned(),
            });
        };
        if !root.already_satisfied {
            let name = root
                .title
                .clone()
                .unwrap_or_else(|| root.version.file_name.clone());
            emit(
                events,
                CoreEvent::warning(format!(
                    "{name} 在补装前已更换版本或已移除，未安装它缺少的前置"
                )),
            );
            return Ok(vec![SkipNote::RequirerChanged { name }]);
        }
        let outcome = self
            .install_planned(
                version_id,
                plan,
                (platform, project_id, mod_version_id),
                KeepExisting::Dependencies,
                events,
            )
            .await?;
        Ok(outcome.skipped)
    }

    /// 「全部更新」里的一项：`file_name` 此刻还在 mods 目录里就照 [`Petalfall::update_mod`] 更新，已不在就跳过，
    /// 返回 `None`。
    ///
    /// 一批更新按文件名逐个做，前面的 Mod 会把它钉了版本的前置一并换掉（更新 Iris 时换掉 Sodium），轮到那个前置时
    /// 入队时记的文件名已不存在。它刚换成要求方指定的版本，再往上更新要求方就不认了，所以不去追它现在的文件名。
    pub async fn update_mod_if_present(
        &self,
        version_id: &str,
        file_name: &str,
        mod_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<Option<ModInstallOutcome>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        mod_file_path(&dirs.mods_dir, file_name)?;
        if !present(&dirs.mods_dir, ledger_key(file_name)).await? {
            tracing::info!(
                version_id,
                file_name,
                "批量更新：此 Mod 已随其他 Mod 的更新换掉或已移除，跳过"
            );
            emit(
                events,
                CoreEvent::stage(format!("{file_name} 已不在 mods 目录中，跳过")),
            );
            return Ok(None);
        }
        self.update_mod(version_id, file_name, mod_version_id, events)
            .await
            .map(Some)
    }

    /// 把实例里某个已识别来源的 Mod 换成同工程的 `mod_version_id`（通常取自
    /// [`Petalfall::check_updates`] 给出的最新版）。
    ///
    /// 走与安装同一条管线：旧文件改名为 `.old` 留作回滚凭据，历史记一条更新事件，新版本声明的必需前置
    /// 一并补齐，补不齐的记进结果的 `skipped`。`file_name` 是列表里的磁盘文件名（禁用态带 `.disabled`
    /// 也认）。卷宗里没有这个文件的来源时拒绝：不知道它是哪个工程，就无从「更新」。
    pub async fn update_mod(
        &self,
        version_id: &str,
        file_name: &str,
        mod_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        self.update_as(
            version_id,
            file_name,
            mod_version_id,
            KeepExisting::Dependencies,
            events,
        )
        .await
    }

    /// 升级游戏版本时更新一个 Mod：与 [`Petalfall::update_mod`] 相同，只是计划认不出的前置不保留原来那份，照旧换成
    /// 计划里的版本。原来那份是升级前的游戏版本用的，没有适配版本的随后还会被停用，留着它，刚更新好的 Mod 就缺前置。
    pub(crate) async fn update_mod_for_upgrade(
        &self,
        version_id: &str,
        file_name: &str,
        mod_version_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        self.update_as(
            version_id,
            file_name,
            mod_version_id,
            KeepExisting::Nothing,
            events,
        )
        .await
    }

    async fn update_as(
        &self,
        version_id: &str,
        file_name: &str,
        mod_version_id: &str,
        keep: KeepExisting,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let path = mod_file_path(&dirs.mods_dir, file_name)?;
        let ledger = self.ledger_store(version_id).load().await?;
        let entry = ledger.find(ledger_key(file_name)).ok_or_else(|| {
            refuse(
                &path,
                std::io::ErrorKind::NotFound,
                format!("{file_name} 没有平台来源记录，无法自动更新。请先检查更新以识别此文件"),
            )
        })?;
        let (platform, project_id) = (entry.platform, entry.project_id.clone());
        emit(
            events,
            CoreEvent::stage(format!("准备将 {file_name} 更新到版本 {mod_version_id}")),
        );
        let plan = self
            .plan_install(version_id, platform, &project_id, mod_version_id, &[])
            .await?;
        self.install_planned(
            version_id,
            plan,
            (platform, &project_id, mod_version_id),
            keep,
            events,
        )
        .await
    }

    /// 把玩家拖进来的本地 jar 复制进实例的 mods 目录，逐个给出结果，顺序与入参一致。
    ///
    /// 本地文件没有平台版本可记，所以不写卷宗：列表里它就是「本地文件」，之后检查更新按哈希反查能补上身份。
    /// 历史照记一条安装事件。
    ///
    /// 已有同名文件或同一个 `mod_id` 时拒绝这一个，不走更新路径顶替：平台更新知道换的是哪两个版本，回滚才有
    /// 依据，本地文件是什么版本无从查考，玩家要换就先移除旧的。不判加载器对不对得上：描述文件只说明这个 jar
    /// 最先被哪种读法认出来，Quilt 读 Fabric 的 jar、老版 NeoForge 读 `mods.toml`、一个 jar 打多个加载器的描述
    /// 文件都是常态，判不准就不替玩家拒绝，与手动放进 mods 文件夹同一口径。
    ///
    /// 单个文件被拒不中断其余：一批里一个重名不该让另外几个也进不来。外层错误只来自实例解析不了、mods 目录
    /// 读不出，或文件已落盘而历史没写成。
    pub async fn add_local_mods(
        &self,
        version_id: &str,
        sources: &[PathBuf],
    ) -> Result<Vec<LocalModOutcome>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let _guard = lock_mods_dir(&dirs.mods_dir).await;
        let mut taken = installed_mod_ids(&dirs).await?;
        let staging_dir = new_staging_dir(&dirs.working_dir);

        let mut outcomes = Vec::with_capacity(sources.len());
        let mut added = Vec::new();
        for source in sources {
            let result = add_local_jar(&dirs.mods_dir, &staging_dir, &mut taken, source).await;
            if let Ok(file_name) = &result {
                added.push(file_name.clone());
            }
            outcomes.push(LocalModOutcome {
                source: source.clone(),
                result,
            });
        }
        discard_staging(&staging_dir, None).await;

        if !added.is_empty() {
            let at = now_unix();
            self.history_store(version_id)
                .append_with(at, |id| HistoryEvent::Install {
                    id,
                    at,
                    files: added,
                })
                .await?;
        }
        Ok(outcomes)
    }

    /// 列出指定实例的已装 Mod（含禁用态），并从卷宗 join 出平台来源与图标。
    ///
    /// 磁盘是权威：列表来自重扫 mods 目录，卷宗只补身份。目录尚不存在（从未装过 Mod）返回空列表；
    /// 真实 IO 故障（如权限不足）与卷宗损坏照常冒泡。
    ///
    /// 重扫会把 jar 元数据缓存写进工作目录下的启动器元数据目录，所以与改实例的入口一样先核对游戏目录的
    /// 数据格式记号。
    pub async fn list_mods(&self, version_id: &str) -> Result<Vec<InstanceMod>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let installed = scan_installed(&dirs).await?;
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        let ledger = self.ledger_store(version_id).load().await?;
        Ok(installed
            .into_iter()
            .map(|item| join_ledger(item, &ledger))
            .collect())
    }

    /// 启用或禁用指定实例里的某个模组，返回切换后的新路径。
    ///
    /// `file_name` 应为 [`Petalfall::list_mods`] 返回的磁盘文件名（禁用态带 `.disabled` 后缀）。启禁以文件
    /// 重命名实现，卷宗按启用态文件名记账，因此无需改写卷宗；目标名已存在会冒泡冲突错误。
    pub async fn set_mod_enabled(
        &self,
        version_id: &str,
        file_name: &str,
        enabled: bool,
    ) -> Result<PathBuf> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let _guard = lock_mods_dir(&dirs.mods_dir).await;
        toggle_locked(&dirs.mods_dir, file_name, enabled).await
    }

    /// 批量启用或禁用一组文件，逐个给出结果，顺序与入参一致。
    ///
    /// 单个文件失败（名字不合法、文件不在、被游戏占用、目标名已存在）只记在它那一项，不中断其余：
    /// 玩家勾了十个，一个被占用不该让另外九个也不动。外层错误只来自实例本身解析不了。mods 目录的写锁
    /// 整批只拿一次，批次中途不会插进别的改动。与单个启停一样不写历史。
    pub async fn set_mods_enabled(
        &self,
        version_id: &str,
        file_names: &[String],
        enabled: bool,
    ) -> Result<Vec<ModToggleOutcome>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let _guard = lock_mods_dir(&dirs.mods_dir).await;
        let mut outcomes = Vec::with_capacity(file_names.len());
        for file_name in file_names {
            outcomes.push(ModToggleOutcome {
                file_name: file_name.clone(),
                result: toggle_locked(&dirs.mods_dir, file_name, enabled).await,
            });
        }
        Ok(outcomes)
    }

    /// 设置某个 Mod 的更新检查：`Some` 为忽略或锁定版本，`None` 为恢复检查。
    ///
    /// `file_name` 是列表里的磁盘文件名，禁用态也认。只改卷宗、不碰 jar，所以游戏运行中也能做；值没变
    /// 时不落盘。文件不在 mods 目录里、或卷宗里没有它的平台来源（本地文件不参与更新检查）时拒绝。
    pub async fn set_mod_update_hold(
        &self,
        version_id: &str,
        file_name: &str,
        hold: Option<UpdateHold>,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let path = mod_file_path(&dirs.mods_dir, file_name)?;
        let key = ledger_key(file_name);
        let _guard = lock_mods_dir(&dirs.mods_dir).await;
        if !present(&dirs.mods_dir, key).await? {
            return Err(refuse(
                &path,
                std::io::ErrorKind::NotFound,
                format!("mods 目录里没有 {file_name}，可能已被移除"),
            ));
        }
        let store = self.ledger_store(version_id);
        let mut ledger = store.load().await?;
        let entry = ledger.find_mut(key).ok_or_else(|| {
            refuse(
                &path,
                std::io::ErrorKind::NotFound,
                format!("{file_name} 没有平台来源记录，无法设置更新检查"),
            )
        })?;
        if entry.update_hold == hold {
            return Ok(());
        }
        entry.update_hold = hold;
        store.save(&ledger).await
    }

    /// 从实例里移除一个 Mod 文件，摘掉它的卷宗条目，并在历史里记一条移除事件。文件交给 `disposer` 处置：Mod 页的
    /// 移除用系统回收站，删错了还能还原；升级回滚撤掉启动器自己装进来的前置时用 [`Unlink`] 直接删。
    ///
    /// 只删这一个文件：它当初带进来的前置可能也被别的 Mod 依赖着，启动器无从确知，不连带删除。
    /// 文件不在、名字不是 mods 目录里的模组文件、或文件正被占用时整体拒绝，什么都不改。
    pub async fn remove_mod(
        &self,
        version_id: &str,
        file_name: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dirs = self.resolved_dirs(version_id).await?;
        let mods_dir = &dirs.mods_dir;
        let path = mod_file_path(mods_dir, file_name)?;
        let _guard = lock_mods_dir(mods_dir).await;
        if !try_exists(&path).await? {
            return Err(refuse(
                &path,
                std::io::ErrorKind::NotFound,
                format!("mods 目录里没有 {file_name}，可能已被移除"),
            ));
        }
        ensure_not_held(vec![path.clone()]).await?;
        tokio::task::spawn_blocking(move || disposer.dispose(&path)).await??;

        let key = ledger_key(file_name);
        // 启用与禁用两份同时存在时只删了其中一份，另一份仍是这个工程的同一个文件，身份不能摘。
        if !present(mods_dir, key).await? {
            let store = self.ledger_store(version_id);
            let mut ledger = store.load().await?;
            if ledger.remove(key).is_some() {
                store.save(&ledger).await?;
            }
        }

        let at = now_unix();
        self.history_store(version_id)
            .append_with(at, |id| HistoryEvent::Remove {
                id,
                at,
                files: vec![file_name.to_owned()],
            })
            .await
    }

    /// 读一个已安装版本；版本目录不存在、缺 JSON、JSON 损坏或 id 带路径成分一律报
    /// [`CoreError::VersionNotInstalled`]。
    ///
    /// 只解析这一个版本：Mod 操作只关心目标实例，为它把全部版本 JSON 读一遍是纯粹的浪费。id 来自
    /// 前端，必须当作不可信输入——带分隔符或 `..` 的 id 会让后续拼出的卷宗、历史、mods 路径逃出
    /// `versions/`。
    pub(crate) async fn resolve_instance(&self, version_id: &str) -> Result<DiscoveredVersion> {
        probe_installed_version(self.game_dir(), version_id)
            .await?
            .ok_or_else(|| CoreError::VersionNotInstalled {
                id: version_id.to_owned(),
            })
    }

    /// 由版本事实与版本级隔离覆盖算出该实例的工作目录与 mods 目录。
    ///
    /// 隔离覆盖读自版本设置，与启动链路同一份输入；只按全局档位算会在玩家单独改过某个实例的隔离后，
    /// 把 Mod 装进一个启动时根本不读的目录。
    pub(crate) async fn instance_dirs(&self, version: &DiscoveredVersion) -> Result<InstanceDirs> {
        let settings = VersionSettingsStore::for_version_dir(&version.dir)
            .load()
            .await?;
        let resolved = self
            .resolve_working_dir_from(
                &version.id,
                settings.isolation,
                version.has_mod_loader(),
                version.is_release(),
            )
            .await?;
        Ok(InstanceDirs::in_working_dir(version, resolved.working_dir))
    }

    /// [`Petalfall::resolve_instance`] + [`Petalfall::instance_dirs`]。
    pub(crate) async fn resolved_dirs(&self, version_id: &str) -> Result<InstanceDirs> {
        let version = self.resolve_instance(version_id).await?;
        self.instance_dirs(&version).await
    }

    /// 某已安装版本的 mods 目录（测试里断言落点用）。
    #[cfg(test)]
    pub(crate) async fn resolve_mods_dir(&self, version_id: &str) -> Result<PathBuf> {
        Ok(self.resolved_dirs(version_id).await?.mods_dir)
    }

    /// 执行一份安装计划。`root` 只用于计划为空时给出可读的错误；`keep` 定哪些项保留实例里已有的那份。
    async fn install_planned(
        &self,
        version_id: &str,
        plan: InstallPlan,
        root: (Platform, &str, &str),
        keep: KeepExisting,
        events: Option<&EventSink>,
    ) -> Result<ModInstallOutcome> {
        let InstallPlan {
            items,
            unmet: mut skipped,
            ..
        } = plan;
        // plan_install 在结构上保证计划至少含主项。这里给错误而不是 panic：万一那条保证被后续改动
        // 打破，玩家该看到一句能读懂的失败，而不是整个命令被 panic 掀掉。
        let Some(main) = items.first() else {
            return Err(CoreError::ModVersionNotFound {
                platform: root.0.display_name(),
                project_id: root.1.to_owned(),
                version_id: root.2.to_owned(),
            });
        };
        let main_platform = main.version.platform;
        let main_project = main.version.project_id.clone();
        let main_planned_file = main.version.file_name.clone();

        let dirs = self.resolved_dirs(version_id).await?;
        let staging_dir = new_staging_dir(&dirs.working_dir);

        let total = items.len();
        let pending: Vec<PlannedItem> = items
            .into_iter()
            .filter(|item| !item.already_satisfied)
            .collect();
        // 列表与启停只认 .jar（见 mod_file_path），别的扩展名装进 mods 既列不出来也启停不了：主项与前置里有一个
        // 不是就整份拒绝，一个文件都不下。
        if let Some(item) = pending
            .iter()
            .find(|item| !item.version.file_name.ends_with(".jar"))
        {
            return Err(CoreError::ModFileUnsupported {
                platform: item.version.platform.display_name(),
                file_name: item.version.file_name.clone(),
            });
        }
        emit(
            events,
            CoreEvent::stage(format!(
                "安装计划共 {total} 项，其中 {} 个文件需要下载",
                pending.len()
            )),
        );

        let mut staged: Vec<StagedItem> = Vec::with_capacity(pending.len());
        let mut blocked: Vec<BlockedFile> = Vec::new();
        for item in pending {
            match self.stage_item(item, &staging_dir).await {
                Ok(item) => staged.push(item),
                // 一次报全：不让玩家手动下完一个、重试，才发现还有下一个。
                Err(CoreError::FileDistributionBlocked { files }) => blocked.extend(files),
                Err(err) => return Err(err),
            }
        }
        if !blocked.is_empty() {
            return Err(CoreError::FileDistributionBlocked { files: blocked });
        }
        ensure_unique_targets(&staged, &dirs.mods_dir)?;

        if let Err(err) = self.download_and_verify(&mut staged, events).await {
            discard_staging(&staging_dir, events).await;
            return Err(err);
        }

        // 落位与记账放进独立任务：命令层取消后会在宽限期满时丢弃本 future，若这一段跟着被丢弃，
        // 就会留下「文件已移进 mods、卷宗与历史还没写」的半截状态。下载阶段可以取消，落位阶段一旦
        // 开始必须走完。
        let petalfall = self.clone();
        let owned_version = version_id.to_owned();
        let owned_dirs = dirs.clone();
        let sink = events.cloned();
        let committed = tokio::spawn(async move {
            let outcome = petalfall
                .commit_staged(&owned_version, &owned_dirs, staged, keep, sink.as_ref())
                .await;
            discard_staging(&staging_dir, sink.as_ref()).await;
            outcome
        })
        .await??;

        // 主项已满足时没进下载队列，磁盘上那份就叫计划里的名字。
        let main_file = committed.main.unwrap_or(main_planned_file);
        let dest = dirs.mods_dir.join(&main_file);
        if !committed.kept.contains(&main_project) {
            emit(
                events,
                CoreEvent::stage(format!("Mod {main_file} 已安装到 {}", dest.display())),
            );
        }
        skipped.extend(committed.notes);
        Ok(ModInstallOutcome {
            file_name: main_file,
            path: dest,
            platform: main_platform,
            skipped,
            kept: committed.kept,
        })
    }

    /// 为一个计划项生成下载任务，落点在本次安装的暂存子目录。
    ///
    /// 地址依次取文件对象自带的、[`Self::fallback_download_task`] 补到的，都拿不到才用认领过的副本：设置
    /// `download_restricted_curseforge_files` 开着且拼出的 CDN 地址能下时直接下载，不再用认领过的副本。
    async fn stage_item(&self, item: PlannedItem, staging_dir: &Path) -> Result<StagedItem> {
        let PlannedItem {
            version,
            title,
            icon_url,
            required_by,
            replaces,
            pinned_by,
            ..
        } = item;
        let file_name = version.file_name.clone();
        // 文件名来自第三方平台，随后要拼暂存路径、`mods/` 落点与 `.old` 备份名；带路径成分的名字会让
        // 这三处一起写到目录外去，故在唯一入口处一次挡掉。
        if !is_plain_file_name(&file_name) {
            return Err(refuse(
                staging_dir,
                std::io::ErrorKind::InvalidInput,
                format!("平台返回的文件名 {file_name} 不是合法的纯文件名，已拒绝安装"),
            ));
        }
        let dest = staging_dir.join(&file_name);
        let (task, claimed) = match version.to_download_task(&dest) {
            Some(task) => match version.platform {
                Platform::CurseForge => {
                    let credential = self.curseforge_credential(&self.curseforge_client()?)?;
                    (task.with_credential(credential), None)
                }
                Platform::Modrinth => (task, None),
            },
            // 补到的地址挂不挂凭据由来源决定，在 fallback_download_task 里定好了。
            None => match self.fallback_download_task(&version, &dest).await {
                Ok(task) => (task, None),
                Err(err) => {
                    let (_, copy) = self.claimed_instead_of(err).await?;
                    // 这条任务不下载，地址只会出现在校验失败的报错里，写副本路径才对得上来源。
                    let source = copy.display().to_string();
                    (version.task_for_url(source, &dest), Some(copy))
                }
            },
        };
        Ok(StagedItem {
            sha1: version.sha1.clone(),
            version,
            title,
            icon_url,
            required_by,
            replaces,
            pinned_by,
            file_name,
            task,
            claimed,
        })
    }

    /// 版本自带直链为空时的兜底下载任务，落点是 `dest`。只有 CurseForge 会走到这里（禁止第三方分发的工程
    /// 不在文件对象里给直链）；Modrinth 版本没有文件时根本不会进入版本列表。
    ///
    /// 先问 download-url 端点，端点给的地址与文件对象自带的同等对待，任务挂 CDN 凭据。设置
    /// `download_restricted_curseforge_files` 开着时，端点也不给就按文件编号与文件名拼 CDN 地址并探测，能下才用，
    /// 这条任务不挂凭据（见 [`curseforge_fallback_url`]）；两种任务都带版本信息里的大小与 sha1。
    ///
    /// 拿不到能下的地址时报 [`CoreError::FileDistributionBlocked`]，与整合包导入、资源安装同一口径，落点是
    /// `mods/` 下的同名文件；探测本身出错（CDN 回 5xx、网络不通）照常报错，不当成受限。
    async fn fallback_download_task(
        &self,
        version: &ModVersionInfo,
        dest: &Path,
    ) -> Result<DownloadTask> {
        let not_found = || CoreError::ModVersionNotFound {
            platform: version.platform.display_name(),
            project_id: version.project_id.clone(),
            version_id: version.version_id.clone(),
        };
        match version.platform {
            Platform::CurseForge => {
                let mod_id: u32 = version.project_id.parse().map_err(|_| not_found())?;
                let file_id: u32 = version.version_id.parse().map_err(|_| not_found())?;
                let client = self.curseforge_client()?;
                let derive_restricted = self.config().download_restricted_curseforge_files;
                match curseforge_fallback_url(
                    &client,
                    mod_id,
                    file_id,
                    &version.file_name,
                    derive_restricted,
                )
                .await?
                {
                    Some(url) => Ok(url.into_task(
                        |url| version.task_for_url(url, dest),
                        &self.curseforge_credential(&client)?,
                    )),
                    // 版本信息里没有 fileFingerprint，只按 sha1 与大小认。
                    None => Err(single_blocked(&client, mod_id, |project| BlockedFile {
                        project_id: mod_id,
                        file_id,
                        file_name: version.file_name.clone(),
                        web_url: petalfall_modplatform::curseforge::file_page_url(project, file_id),
                        destination: format!("{MODS_DIR}/{}", version.file_name),
                        sha1: version.sha1.clone(),
                        fingerprint: 0,
                        size: version.file_size,
                    })
                    .await),
                }
            }
            Platform::Modrinth => Err(not_found()),
        }
    }

    /// 整批下载到暂存区，再逐个核对完整性契约。任一环节失败即整体失败。
    async fn download_and_verify(
        &self,
        staged: &mut [StagedItem],
        events: Option<&EventSink>,
    ) -> Result<()> {
        if staged.is_empty() {
            return Ok(());
        }
        let claimed: Vec<ClaimedCopy> = staged
            .iter()
            .filter_map(|item| {
                item.claimed.clone().map(|copy| ClaimedCopy {
                    staged: copy,
                    dest: item.task.dest.clone(),
                })
            })
            .collect();
        place_claimed(&claimed).await?;

        let tasks: Vec<DownloadTask> = staged
            .iter()
            .filter(|item| item.claimed.is_none())
            .map(|item| item.task.clone())
            .collect();
        if !tasks.is_empty() {
            let report = self
                .download_pool_reporting(events)
                .download_all(tasks, None)
                .await?;
            // 有失败即冒泡其最终错误（重试换源后仍失败），绝不当作成功。
            if let Some(failure) = report.failures.into_iter().next() {
                return Err(failure.error.into());
            }
        }

        let total = staged.len();
        for (index, item) in staged.iter_mut().enumerate() {
            verify_staged(&item.task).await?;
            if item.sha1.is_none() {
                // 平台没给 SHA-1 的文件（部分 CurseForge 老文件）记实测值：卷宗里的哈希是之后按
                // 哈希批量查更新的钥匙，留空就等于放弃这个文件的更新检查。
                item.sha1 = Some(petalfall_base::fs::sha1_hex(&item.task.dest).await?);
            }
            emit(
                events,
                CoreEvent::stage(format!(
                    "({}/{total}) {} 下载完成并通过校验",
                    index + 1,
                    item.file_name
                )),
            );
        }
        Ok(())
    }

    /// 在 mods 目录写锁下完成落位决策、占用检查、移入与记账。实例里已有同一个 Mod 的前置在这里退出这一批：
    /// 下载好的那份留在暂存区，随暂存区一起删掉。
    async fn commit_staged(
        &self,
        version_id: &str,
        dirs: &InstanceDirs,
        staged: Vec<StagedItem>,
        keep: KeepExisting,
        events: Option<&EventSink>,
    ) -> Result<Committed> {
        let mut committed = Committed::default();
        if staged.is_empty() {
            return Ok(committed);
        }
        let mods_dir = &dirs.mods_dir;
        let _guard = lock_mods_dir(mods_dir).await;

        // 落位决策全部先算清楚再动第一次盘：与已有文件的冲突、被占用的旧文件都必须在移动开始之前
        // 暴露，而不是移到一半才发现，那时候撤不回来。
        let ledger = self.ledger_store(version_id).load().await?;
        let mut placing = Vec::with_capacity(staged.len());
        let mut decisions = Vec::with_capacity(staged.len());
        for item in staged {
            if keep.covers(&item)
                && let Some(existing) = kept_copy(&ledger, dirs, &item).await?
            {
                tracing::info!(
                    version_id,
                    existing = %existing,
                    planned = %item.file_name,
                    "实例里已有这个前置，保留现有文件"
                );
                emit(
                    events,
                    CoreEvent::stage(format!(
                        "实例中已有 {existing}，未安装前置 {}",
                        item.file_name
                    )),
                );
                if item.required_by.is_none() {
                    committed.main = Some(existing);
                }
                let StagedItem {
                    version,
                    title,
                    pinned_by,
                    ..
                } = item;
                committed
                    .notes
                    .extend(pinned_by.map(|file_name| SkipNote::KeptExisting {
                        project: title.unwrap_or_else(|| version.project_id.clone()),
                        file_name,
                    }));
                committed.kept.push(version.project_id);
                continue;
            }
            decisions.push(plan_placement(&ledger, dirs, &item).await?);
            placing.push(item);
        }
        let touched: Vec<PathBuf> = decisions
            .iter()
            .flatten()
            .flat_map(|previous| {
                [
                    mods_dir.join(&previous.old_file),
                    mods_dir.join(format!("{}{DISABLED_SUFFIX}", previous.old_file)),
                ]
            })
            .collect();
        ensure_not_held(touched).await?;

        tokio::fs::create_dir_all(mods_dir)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: mods_dir.to_owned(),
                source,
            })?;

        let mut placements: Vec<Placement> = Vec::with_capacity(placing.len());
        let mut place_failure: Option<CoreError> = None;
        for (item, replaced) in placing.into_iter().zip(decisions) {
            match place_file(mods_dir, item, replaced).await {
                Ok(placement) => {
                    emit(events, CoreEvent::stage(describe_placement(&placement)));
                    placements.push(placement);
                }
                Err(err) => {
                    place_failure = Some(err);
                    break;
                }
            }
        }

        // 落位即便中途失败，已经躺进 mods 的文件也必须立刻拿到身份：磁盘上多出一批查不到来源的 jar，
        // 比这次安装失败本身糟得多。
        let recorded = self
            .record_placements(version_id, ledger, &placements)
            .await;
        for placement in &placements {
            self.invalidate_mod_versions(placement.version.platform, &placement.version.project_id);
        }

        if let Some(err) = place_failure {
            if let Err(record_err) = recorded {
                emit(
                    events,
                    CoreEvent::warning(format!("已落盘文件的卷宗/历史写入同样失败：{record_err}")),
                );
                tracing::error!(error = %record_err, "已落盘文件的卷宗/历史写入失败");
            }
            return Err(err);
        }
        recorded?;
        if let Some(main) = placements
            .into_iter()
            .find(|placement| placement.required_by.is_none())
        {
            committed.main = Some(main.disk_name);
        }
        Ok(committed)
    }

    /// 把已落盘的文件写进卷宗与变更历史。调用方持有 mods 目录写锁，`ledger` 是锁内读到的那份。
    ///
    /// 顺序是先卷宗后历史：卷宗决定「这个 jar 是谁」，历史只描述「发生过什么」。万一写到一半断电，
    /// 有身份没历史还能靠更新检查自愈，有历史没身份则连是哪个工程都说不出。
    async fn record_placements(
        &self,
        version_id: &str,
        mut ledger: Ledger,
        placements: &[Placement],
    ) -> Result<()> {
        if placements.is_empty() {
            return Ok(());
        }
        let at = now_unix();
        for placement in placements {
            // 改名式更新：旧文件名那条记录必须先摘掉，否则卷宗里会同时挂着新旧两个文件名，而磁盘上
            // 旧的那个已经变成 .old 备份了。
            let previous = match &placement.replaced {
                Some(replaced) if replaced.old_file != placement.file_name => {
                    ledger.remove(&replaced.old_file)
                }
                Some(_) => ledger.find(&placement.file_name).cloned(),
                None => None,
            };
            // 更新换的是版本不是 Mod：装进实例的时刻、是谁带进来的与玩家的更新设置都跟着这个 Mod 走，
            // 锁在原版本上的锁定改锁换上的版本。顶替来路不明的文件时没有旧记录可继承，按新装算。
            let (installed_at, dependency_of, update_hold) = match previous {
                Some(old) => (
                    old.installed_at,
                    old.installed_as_dependency_of,
                    old.update_hold.map(|hold| {
                        hold.after_switch(&old.version_id, &placement.version.version_id)
                    }),
                ),
                None => (at, placement.required_by.clone(), None),
            };
            ledger.upsert(LedgerEntry {
                file_name: placement.file_name.clone(),
                platform: placement.version.platform,
                project_id: placement.version.project_id.clone(),
                version_id: placement.version.version_id.clone(),
                version_number: Some(placement.version.version_number.clone()),
                title: placement.title.clone(),
                icon_url: placement.icon_url.clone(),
                sha1: placement.sha1.clone(),
                installed_at,
                installed_as_dependency_of: dependency_of,
                update_hold,
            });
        }
        self.ledger_store(version_id).save(&ledger).await?;

        let history = self.history_store(version_id);
        let fresh: Vec<String> = placements
            .iter()
            .filter(|p| p.replaced.is_none())
            .map(|p| p.file_name.clone())
            .collect();
        if !fresh.is_empty() {
            history
                .append_with(at, |id| HistoryEvent::Install {
                    id,
                    at,
                    files: fresh,
                })
                .await?;
        }
        // 更新逐条单记：回滚要的是「哪个文件从哪个版本换到了哪个版本」，一条批量事件表达不了这个。
        for placement in placements {
            let Some(replaced) = &placement.replaced else {
                continue;
            };
            history
                .append_with(at, |id| HistoryEvent::Update {
                    id,
                    at,
                    file_name: placement.file_name.clone(),
                    old_file: replaced.old_file.clone(),
                    backup_file: placement.backup_file.clone(),
                    from_version: replaced.from_version.clone(),
                    to_version: placement.version.version_id.clone(),
                    title: placement.title.clone(),
                    from_version_number: replaced.from_version_number.clone(),
                    to_version_number: Some(placement.version.version_number.clone()),
                })
                .await?;
        }
        Ok(())
    }
}

/// 只读一个版本目录：目录不存在、缺 JSON、JSON 损坏一律当作未安装（损坏版本本就不在已安装列表里）；
/// 只有真实 IO 故障冒泡。id 带路径成分直接判为未安装，拼出的卷宗、历史、mods 路径才逃不出 `versions/`。
async fn probe_installed_version(
    game_dir: &Path,
    version_id: &str,
) -> Result<Option<DiscoveredVersion>> {
    if !is_plain_file_name(version_id) {
        return Ok(None);
    }
    Ok(discover_version(game_dir, version_id).await?)
}

/// 扫描实例的 mods 目录（走元数据缓存）；目录还不存在返回空列表。
pub(crate) async fn scan_installed(dirs: &InstanceDirs) -> Result<Vec<InstalledMod>> {
    if !try_exists(&dirs.mods_dir).await? {
        return Ok(Vec::new());
    }
    Ok(scan_mods_dir_cached(&dirs.mods_dir, Some(&dirs.metadata_cache), dirs.descriptor).await?)
}

/// 把一条扫描结果与卷宗 join。
fn join_ledger(installed: InstalledMod, ledger: &Ledger) -> InstanceMod {
    let entry = ledger.find(ledger_key(&installed.file_name));
    InstanceMod {
        icon_url: entry.and_then(|e| e.icon_url.clone()),
        source: entry.map(|e| ModSource {
            platform: e.platform,
            project_id: e.project_id.clone(),
            version_id: e.version_id.clone(),
            version_number: e.version_number.clone(),
            title: e.title.clone(),
            dependency_of: e.installed_as_dependency_of.clone(),
            installed_at: e.installed_at,
            update_hold: e.update_hold.clone(),
        }),
        installed,
    }
}

/// 切换一个文件的启停。调用方持有 mods 目录写锁；单个与批量启停共用这一段，两条路径的校验与占用
/// 检查才不会走岔。
async fn toggle_locked(mods_dir: &Path, file_name: &str, enabled: bool) -> Result<PathBuf> {
    let path = mod_file_path(mods_dir, file_name)?;
    ensure_not_held(vec![path.clone()]).await?;
    let switched = if enabled {
        enable_mod(&path).await?
    } else {
        disable_mod(&path).await?
    };
    Ok(switched)
}

/// 前端传来的 mods 目录文件名 -> 完整路径，挡住任何不是「mods 目录里一个模组 jar」的名字。
///
/// 移除与启停只该作用于模组文件本身：放任任意文件名进来，`.old` 备份、配置文件乃至带 `..` 的路径都会
/// 被当成 Mod 删掉或改名。
pub(crate) fn mod_file_path(mods_dir: &Path, file_name: &str) -> Result<PathBuf> {
    if !is_plain_file_name(file_name) || !ledger_key(file_name).ends_with(".jar") {
        return Err(refuse(
            &mods_dir.join(file_name),
            std::io::ErrorKind::InvalidInput,
            format!("{file_name} 不是 mods 目录里的 Mod 文件名"),
        ));
    }
    Ok(mods_dir.join(file_name))
}

/// 计划里的多个文件不得写向同一个落点。
///
/// 两个不同工程的 jar 同名时，后者会覆盖前者，报告却说两个都装好了。这种冲突在触盘之前就能看出来，
/// 那就在触盘之前拒绝。
fn ensure_unique_targets(staged: &[StagedItem], mods_dir: &Path) -> Result<()> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(staged.len());
    for item in staged {
        if !seen.insert(item.file_name.as_str()) {
            return Err(refuse(
                &mods_dir.join(&item.file_name),
                std::io::ErrorKind::AlreadyExists,
                format!(
                    "计划中有多个工程需要写入同一个文件 {}，无法同时安装",
                    item.file_name
                ),
            ));
        }
    }
    Ok(())
}

/// 校验暂存文件确实符合平台声明的完整性契约。
///
/// 下载引擎在合并落盘时已经校过一遍；这里再校一次，是因为「能不能移进 mods」必须建立在「此刻暂存区
/// 里躺着的就是对的东西」之上。平台两样都没给时能验的只剩「不是个空壳」——0 字节的 jar 必然是错误页
/// 或断流，装进去只会在启动时报一句看不懂的异常。
async fn verify_staged(task: &DownloadTask) -> Result<()> {
    let meta =
        tokio::fs::metadata(&task.dest)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: task.dest.clone(),
                source,
            })?;
    if meta.len() == 0 {
        return Err(refuse(
            &task.dest,
            std::io::ErrorKind::InvalidData,
            format!("下载的文件为 0 字节，来源 {}", task.url),
        ));
    }
    if let Some(expected) = task.size
        && meta.len() != expected
    {
        return Err(petalfall_download::Error::SizeMismatch {
            url: task.url.clone(),
            expected,
            actual: meta.len(),
        }
        .into());
    }
    if let Some(sha1) = &task.sha1 {
        petalfall_base::fs::verify_sha1(&task.dest, sha1).await?;
    }
    Ok(())
}

/// 作为前置安装的文件，实例里已有同一个 Mod 时给出那一份的磁盘文件名：任何版本都不动，来自哪个平台、有没有来源
/// 记录都一样。作者钉的版本更新、计划里写明要换掉旧文件的不算。哪些项要问它见 [`KeepExisting`]。
///
/// 计划阶段只能拿文件名去对平台的版本列表，改过名的、平台上查不到那一版的认不出来；下载后有了 jar，才能按 Mod
/// 标识认。读不出标识的 jar 只剩文件名可认，同名就当成同一份。
async fn kept_copy(
    ledger: &Ledger,
    dirs: &InstanceDirs,
    item: &StagedItem,
) -> Result<Option<String>> {
    let mods_dir = &dirs.mods_dir;
    if item.replaces.is_some() {
        return Ok(None);
    }
    let version = &item.version;
    for entry in &ledger.entries {
        if entry.platform == version.platform
            && entry.project_id == version.project_id
            && let Some(on_disk) = disk_name(mods_dir, &entry.file_name).await?
        {
            return Ok(Some(on_disk));
        }
    }
    match mod_id_of(&item.task.dest).await {
        Some(mod_id) => Ok(installed_with_id(dirs, &mod_id)
            .await?
            .map(|jar| jar.file_name)),
        None => disk_name(mods_dir, &item.file_name).await,
    }
}

/// 启用态文件名在磁盘上的真实名字（停用态多一个后缀）；两种都不在为 `None`。
async fn disk_name(mods_dir: &Path, file_name: &str) -> Result<Option<String>> {
    for candidate in [
        file_name.to_owned(),
        format!("{file_name}{DISABLED_SUFFIX}"),
    ] {
        if try_exists(&mods_dir.join(&candidate)).await? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// 算出一个待落盘文件该怎么落：是新装，还是先把同一个 Mod 的旧文件备份掉再覆上去。
async fn plan_placement(
    ledger: &Ledger,
    dirs: &InstanceDirs,
    item: &StagedItem,
) -> Result<Option<Replaced>> {
    let mods_dir = &dirs.mods_dir;
    let replaced = find_previous(ledger, dirs, item).await?;

    // 改名式更新时目标名本该是空的；被别的文件占着说明那是另一个来路不明的 jar，直接改名过去会让它
    // 无声消失（Windows 的 rename 覆盖同名文件不报错）。
    if let Some(previous) = &replaced
        && previous.old_file != item.file_name
        && present(mods_dir, &item.file_name).await?
    {
        return Err(refuse(
            &mods_dir.join(&item.file_name),
            std::io::ErrorKind::AlreadyExists,
            format!(
                "mods 目录中已有文件 {}，该文件不属于本次更新的 {}。为避免覆盖，已中止安装",
                item.file_name, previous.old_file
            ),
        ));
    }
    Ok(replaced)
}

/// 在卷宗与磁盘里找这个 Mod 已装的旧文件。计划里写明了要换掉哪一份的，就是那一份。
///
/// 没写明的按三道判据依次放宽：
/// 一、卷宗里同平台同工程且文件还在磁盘上——文件名从 `sodium-0.5.jar` 换成 `sodium-0.6.jar` 也认得出。
///    只比 project_id 不够，两个平台的工程标识各自成命名空间，撞上就会把别人的 jar 当成旧版备份掉。
/// 二、目标文件名已经被占：那是玩家手动丢进来或别的启动器装的文件，版本无从查考，但绝不能就这么覆盖。
/// 三、jar 里的 `mod_id` 相同：同一个 Mod 从两个平台各装一次时前两道都判「没装过」，两个 jar 共存，
///    游戏启动即因重复 Mod 崩溃；`mod_id` 才是加载器眼中的唯一身份。
async fn find_previous(
    ledger: &Ledger,
    dirs: &InstanceDirs,
    item: &StagedItem,
) -> Result<Option<Replaced>> {
    let mods_dir = &dirs.mods_dir;
    if let Some(old_file) = &item.replaces
        && present(mods_dir, old_file).await?
    {
        return Ok(Some(replaced_from(ledger, old_file)));
    }
    let version = &item.version;
    for entry in &ledger.entries {
        if entry.platform != version.platform || entry.project_id != version.project_id {
            continue;
        }
        // 磁盘是权威：卷宗有记录但文件被玩家删了，那就是没装，本次按新装处理。
        if present(mods_dir, &entry.file_name).await? {
            return Ok(Some(Replaced {
                old_file: entry.file_name.clone(),
                from_version: entry.version_id.clone(),
                from_version_number: entry.version_number.clone(),
            }));
        }
    }
    if present(mods_dir, &item.file_name).await? {
        return Ok(Some(replaced_from(ledger, &item.file_name)));
    }
    let Some(mod_id) = mod_id_of(&item.task.dest).await else {
        return Ok(None);
    };
    Ok(installed_with_id(dirs, &mod_id)
        .await?
        .map(|jar| replaced_from(ledger, ledger_key(&jar.file_name))))
}

/// 要顶替的旧文件（启用态文件名）连同它在卷宗里的版本。
fn replaced_from(ledger: &Ledger, old_file: &str) -> Replaced {
    let known = ledger.find(old_file);
    Replaced {
        old_file: old_file.to_owned(),
        from_version: known
            .map(|e| e.version_id.clone())
            .unwrap_or_else(|| UNKNOWN_VERSION.to_owned()),
        from_version_number: known.and_then(|e| e.version_number.clone()),
    }
}

/// 按 `mod_id` 在 mods 目录里找同一个 Mod 的另一份拷贝（跨平台、跨来源）。
async fn installed_with_id(dirs: &InstanceDirs, mod_id: &str) -> Result<Option<InstalledMod>> {
    Ok(scan_installed(dirs).await?.into_iter().find(|jar| {
        jar.metadata
            .as_ref()
            .is_some_and(|meta| meta.mod_id == mod_id)
    }))
}

/// 读一个 jar 的 `mod_id`；没有可识别的描述文件返回 `None`。
///
/// 解析失败同样返回 `None`（记告警）：这道判据是额外收益，读不出元数据的 jar（损坏包、非标准打包）
/// 不该让整次安装失败——它已经通过了平台声明的完整性校验，本地文件则是玩家明确要放进来的。
async fn mod_id_of(path: &Path) -> Option<String> {
    match parse_mod_metadata(path).await {
        Ok(meta) => meta.map(|meta| meta.mod_id),
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "读取 jar 的 mod_id 失败，跳过按 mod_id 查重");
            None
        }
    }
}

/// 实例里已装 Mod 的 `mod_id` 到磁盘文件名（停用态也算：启用它时一样会和新文件撞）。
async fn installed_mod_ids(dirs: &InstanceDirs) -> Result<HashMap<String, String>> {
    Ok(scan_installed(dirs)
        .await?
        .into_iter()
        .filter_map(|item| Some((item.metadata?.mod_id, item.file_name)))
        .collect())
}

/// 本次改动独占的暂存子目录，见 [`STAGING_DIR`]。
pub(crate) fn new_staging_dir(working_dir: &Path) -> PathBuf {
    working_dir
        .join(PETALFALL_META_DIR)
        .join(STAGING_DIR)
        .join(format!("{}-{:08x}", now_unix(), fastrand::u32(..)))
}

fn local_refusal(source: &Path, reason: LocalModRefusal) -> CoreError {
    CoreError::LocalModRefused {
        path: source.to_owned(),
        reason,
    }
}

/// 本地文件落进 mods 目录时用的文件名：扩展名统一成小写 `.jar`，列表与启停只认这个写法，原样落盘就成了
/// mods 目录里一个看不见、摘不掉的文件。
fn local_jar_name(source: &Path) -> Result<String> {
    let name = source.file_name().map_or_else(
        || source.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let lowered = name.to_ascii_lowercase();
    let Some(stem) = lowered.strip_suffix(".jar") else {
        return Err(local_refusal(
            source,
            LocalModRefusal::NotJar { file_name: name },
        ));
    };
    let file_name = format!("{}.jar", &name[..stem.len()]);
    if !is_plain_file_name(&file_name) {
        return Err(local_refusal(
            source,
            LocalModRefusal::UnusableName { file_name: name },
        ));
    }
    Ok(file_name)
}

/// 把一个本地 jar 过完检查后移进 mods 目录，返回落盘的文件名。调用方持有 mods 目录写锁，`taken` 随之更新，
/// 同一批后面的文件才撞得上前面刚落盘的。
async fn add_local_jar(
    mods_dir: &Path,
    staging_dir: &Path,
    taken: &mut HashMap<String, String>,
    source: &Path,
) -> Result<String> {
    let file_name = local_jar_name(source)?;
    let meta = tokio::fs::metadata(source)
        .await
        .map_err(|err| petalfall_base::Error::Io {
            path: source.to_owned(),
            source: err,
        })?;
    if !meta.is_file() {
        return Err(local_refusal(
            source,
            LocalModRefusal::NotFile { file_name },
        ));
    }
    if meta.len() == 0 {
        return Err(local_refusal(source, LocalModRefusal::Empty { file_name }));
    }
    if present(mods_dir, &file_name).await? {
        return Err(local_refusal(
            source,
            LocalModRefusal::NameTaken { file_name },
        ));
    }
    let mod_id = mod_id_of(source).await;
    if let Some(existing) = mod_id.as_ref().and_then(|id| taken.get(id)) {
        return Err(local_refusal(
            source,
            LocalModRefusal::ModInstalled {
                existing: existing.clone(),
            },
        ));
    }

    let staged = staging_dir.join(&file_name);
    copy_as_new_file(source, &staged).await?;
    tokio::fs::create_dir_all(mods_dir)
        .await
        .map_err(|err| petalfall_base::Error::Io {
            path: mods_dir.to_owned(),
            source: err,
        })?;
    let dest = mods_dir.join(&file_name);
    tokio::fs::rename(&staged, &dest)
        .await
        .map_err(|err| petalfall_base::Error::Io {
            path: dest,
            source: err,
        })?;
    if let Some(id) = mod_id {
        taken.insert(id, file_name.clone());
    }
    Ok(file_name)
}

/// 逐字节写成一个新文件，不用 `fs::copy`：系统复制在 Windows 上把修改时刻一起带过来，而本地 Mod 的安装时间
/// 取的就是这个时刻，「新增」标注与按安装时间排序都会算错。
pub(crate) async fn copy_as_new_file(source: &Path, dest: &Path) -> Result<()> {
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|err| petalfall_base::Error::Io {
                path: dir.to_owned(),
                source: err,
            })?;
    }
    let mut reader =
        tokio::fs::File::open(source)
            .await
            .map_err(|err| petalfall_base::Error::Io {
                path: source.to_owned(),
                source: err,
            })?;
    let dest_error = |err| petalfall_base::Error::Io {
        path: dest.to_owned(),
        source: err,
    };
    let mut writer = tokio::fs::File::create(dest).await.map_err(dest_error)?;
    tokio::io::copy(&mut reader, &mut writer)
        .await
        .map_err(dest_error)?;
    writer.sync_all().await.map_err(dest_error)?;
    Ok(())
}

/// 把一个暂存文件移进 mods 目录，必要时先给旧文件留一份 `.old` 备份。
async fn place_file(
    mods_dir: &Path,
    item: StagedItem,
    replaced: Option<Replaced>,
) -> Result<Placement> {
    let (backup_file, was_disabled) = match &replaced {
        Some(previous) => {
            let (backup, was_disabled) = backup_previous(mods_dir, &previous.old_file).await?;
            (Some(backup), was_disabled)
        }
        None => (None, false),
    };
    let disk_name = if was_disabled {
        format!("{}{DISABLED_SUFFIX}", item.file_name)
    } else {
        item.file_name.clone()
    };
    let dest = mods_dir.join(&disk_name);
    tokio::fs::rename(&item.task.dest, &dest)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: dest.clone(),
            source,
        })?;
    Ok(Placement {
        file_name: item.file_name,
        disk_name,
        version: item.version,
        title: item.title,
        icon_url: item.icon_url,
        sha1: item.sha1,
        required_by: item.required_by,
        replaced,
        backup_file,
    })
}

/// 把旧文件改名为备份留在原目录，返回备份名与旧文件当时是否处于停用态；备份是回滚的全部凭据。
///
/// 备份名取 `<old_file>.old`，已被更早的一次更新占着时依次取 `<old_file>.2.old`、`.3.old`……：
/// rename 会悄无声息地覆盖同名文件，盖掉的正是更早那次更新唯一的回滚凭据。调用方持有 mods 目录
/// 写锁，选名与改名之间不会有本启动器的另一次写入插进来。
///
/// 启用态与禁用态两种名字都试：玩家把旧版禁用了是常见操作，只认启用态会在 mods 里留下一份没人管的
/// `<old_file>.disabled`，下次更新检查还会拿它当一个独立的已装 Mod 去查。
async fn backup_previous(mods_dir: &Path, old_file: &str) -> Result<(String, bool)> {
    let mut n = 1;
    let backup_file = loop {
        let candidate = numbered_backup_name(old_file, n);
        if !try_exists(&mods_dir.join(&candidate)).await? {
            break candidate;
        }
        n += 1;
    };
    let backup = mods_dir.join(&backup_file);
    for (candidate, disabled) in [
        (mods_dir.join(old_file), false),
        (mods_dir.join(format!("{old_file}{DISABLED_SUFFIX}")), true),
    ] {
        match tokio::fs::rename(&candidate, &backup).await {
            Ok(()) => return Ok((backup_file, disabled)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(petalfall_base::Error::Io {
                    path: candidate,
                    source,
                }
                .into());
            }
        }
    }
    // 判定阶段还看得见这个文件，真去改名时它没了：只可能是外部同时在动这个目录。这时候继续往下走会
    // 直接覆盖掉未知状态，不如停在这里。
    Err(refuse(
        &mods_dir.join(old_file),
        std::io::ErrorKind::NotFound,
        format!("待备份的旧文件 {old_file} 在备份前已不存在，已中止安装"),
    ))
}

/// 一个文件落位后发给 UI 的那句话。
fn describe_placement(placement: &Placement) -> String {
    match (&placement.replaced, &placement.backup_file) {
        (Some(previous), Some(backup)) => format!(
            "{} 已更新，旧版 {} 备份为 {backup}",
            placement.file_name, previous.old_file
        ),
        _ => format!("{} 已放入 mods 目录", placement.file_name),
    }
}

/// 删掉本次安装的暂存子目录。
///
/// 清理失败只发告警不冒泡：它既不该把「已经装好了」翻案成失败，也不该盖住真正的根因错误。
pub(crate) async fn discard_staging(staging_dir: &Path, events: Option<&EventSink>) {
    if let Err(err) = tokio::fs::remove_dir_all(staging_dir).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %staging_dir.display(), error = %err, "清理暂存目录失败");
        emit(
            events,
            CoreEvent::warning(format!(
                "清理暂存目录 {} 失败：{err}",
                staging_dir.display()
            )),
        );
    }
}

#[cfg(test)]
mod tests;
