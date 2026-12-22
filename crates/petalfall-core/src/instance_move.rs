//! 把实例移到其他游戏目录。
//!
//! 实例的位置由名字决定（`<游戏目录>/versions/<id>`），所以「移到别处」只有一种意思：换一个游戏目录。实例目录里的
//! 东西（设置、卷宗、日志、崩溃记录、回滚历史）整体带走；不在里面的三类要迁：游玩记录（全局文件里按游戏目录
//! 分账）、存档备份（`<游戏目录>/.petalfall/backups/instances/<id>`）与配置里的引用。共用的库、资源与继承链上的
//! 基底版本按游戏目录各一份，目标缺的从原目录补过去：Forge 处理器生成的文件下载不回来，不补就启动不了。
//!
//! 三段：预检（[`Petalfall::preview_instance_move`]）只读不写，把拦着这次移动的问题全列出来；执行
//! （[`Petalfall::move_instance_files`]）先补依赖，同卷一次改名提交，跨卷先复制进目标盘的暂存、读回比对，再两步
//! 改名提交；启动收尾（[`Petalfall::recover_instance_moves`]）按移动日志与盘面把中断的移动回滚或补完。提交之前
//! 原件一直在原位，失败与取消只删暂存；提交之后不再回头，记录迁移与清理失败只记跟进项。执行成功后的收尾与
//! 启动收尾是同一个函数，可以重入。调用方改好配置后经 [`Petalfall::confirm_instance_move`] 确认，日志这才删。
//!
//! 提交那一刻原备份（跨卷时连同原件）按 token 改名进原游戏目录的 `.petalfall/moving/<token>`，之后只按这个路径
//! 处理它们，再也不按实例 id 去动原游戏目录：收尾可能推迟到下次启动，那时原目录里可能已经有了同名的新实例，
//! 按 id 删备份、迁游玩记录就会删掉、搬走它的。

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use petalfall_base::error_with_causes;
use petalfall_download::CancellationToken;
use petalfall_instance::{
    SCREENSHOTS_DIR, VERSIONS_DIR, discover_versions, is_backup_file_name, is_safe_instance_id,
    list_version_dirs,
};
use serde::Serialize;
use tokio::sync::{RwLock, RwLockReadGuard};

use crate::InstanceError;
use crate::data_format::{GameDirCheck, GuardMode, StampProblem};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, DownloadProgress, EventSink, InstallPhase, emit};
use crate::facade::Petalfall;
use crate::failure::{FailureReason, display_path};
use crate::folders::{DIR_PROBE_TIMEOUT, same_path, validate_game_dir};
use crate::instances::{
    blocking_dependents, forget_base_versions_in, forget_unlanded_base_versions_in,
    record_base_versions_in,
};
use crate::move_copy::{
    CopyControl, Sha1Digest, TreeScan, available_space, copy_file, copy_tree, flush_dir,
    remove_tree, rename_no_replace, same_volume, scan_tree, verify_tree,
};
use crate::move_deps::{DependencyFile, DependencyPlan, plan_dependencies};
use crate::move_journal::{self, JournalEntry, MoveJournal, MoveStage};
use crate::screenshots::is_shared_screenshots_link;
use crate::world_backup::{instance_backups_dir_in, merge_staged_backups};

mod recovery;
mod transfer;

#[allow(unused_imports)]
use self::recovery::*;
pub(crate) use self::transfer::StepProgress;
#[allow(unused_imports)]
use self::transfer::*;

/// 拦着一次移动的问题。预检把它们全列出来给界面；执行前重新预检，遇到的第一个报
/// [`CoreError::InstanceMoveBlocked`](crate::CoreError::InstanceMoveBlocked)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveBlocker {
    /// 目标就是实例现在所在的游戏目录。
    SameDirectory,
    /// 目标游戏目录在实例目录里面。
    TargetInsideSource,
    /// 目标里已有同名（不分大小写）的版本目录，含隐藏的依赖版本目录。
    NameTaken,
    /// 别的实例经 `inheritsFrom` 依赖它；启动器自己落下、没人用的依赖版本目录不算（`blocking_dependents`）。
    HasDependents(Vec<String>),
    /// 实例目录或它的备份目录里有符号链接、目录联接（相对实例目录或备份目录的路径）。复制会把链接指向的
    /// 内容复制一份，删原件时又可能顺着链接删到别处。启动前建的共用截图联接不算，它不随实例走。
    Links(Vec<PathBuf>),
    /// 目标里已有同名、却不能当成同一个基底复用的版本目录，挡着要带过去的基底版本。
    BaseConflict(Vec<BaseConflict>),
    /// 目标盘空间不够：这次要写的字节加上余量，与目标盘剩余的字节。
    InsufficientSpace { needed: u64, available: u64 },
    /// 同名（不分大小写）实例有一次移动还没彻底完成（没收拾完，或调用方还没确认），它的源或目标就是这次的源或
    /// 目标，完成前不能再移。
    Pending,
    /// 请求发起时实例所在的游戏目录不是现在的当前目录：同名实例在别的游戏目录里是另一个实例，不能按旧请求移它。
    SourceChanged,
    /// 目标游戏目录的数据格式记号比这一版的号大：它被更新的落樱用过，这一版不往里写。`path` 是目标游戏目录，
    /// `found` 是记号里的号，`supported` 是这一版的号，`written_by` 是记号里 `written_by` 的原文（没有或不是字符串
    /// 时为 `None`）。记号可能出自别人的机器，要显示版本先经 [`crate::data_format::trusted_written_by`] 净化。
    DataTooNew {
        path: PathBuf,
        found: u32,
        supported: u32,
        written_by: Option<String>,
    },
    /// 目标游戏目录的数据格式记号读不懂。`path` 是目标游戏目录，`reason` 只描述出了什么错，不照抄文件内容。
    DataFormatUnreadable { path: PathBuf, reason: StampProblem },
}

impl fmt::Display for MoveBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MoveBlocker::SameDirectory => f.write_str("目标与实例当前所在的游戏目录相同"),
            MoveBlocker::TargetInsideSource => f.write_str("目标游戏目录位于实例目录内"),
            MoveBlocker::NameTaken => f.write_str("目标游戏目录中已存在同名版本"),
            MoveBlocker::HasDependents(ids) => {
                write!(f, "被其他实例依赖：{}", ids.join("、"))
            }
            MoveBlocker::Links(paths) => {
                let listed: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                write!(f, "目录中包含链接：{}", listed.join("、"))
            }
            MoveBlocker::BaseConflict(conflicts) => {
                let listed: Vec<String> = conflicts
                    .iter()
                    .map(|c| format!("{}（{}）", c.dir.display(), c.reason))
                    .collect();
                write!(
                    f,
                    "目标中的同名版本目录与实例依赖的版本冲突：{}",
                    listed.join("、")
                )
            }
            MoveBlocker::InsufficientSpace { needed, available } => {
                write!(f, "目标盘空间不足：需 {needed} 字节，剩 {available} 字节")
            }
            MoveBlocker::Pending => f.write_str("上一次移动尚未完成"),
            MoveBlocker::SourceChanged => f.write_str("当前游戏目录已更改，与发起移动时不同"),
            // 记号里的版本与号不进给人看的文字：同 CoreError::GameDirDataTooNew。
            MoveBlocker::DataTooNew { .. } => {
                f.write_str("目标游戏目录已被更高版本的落樱使用，当前版本无法移入")
            }
            MoveBlocker::DataFormatUnreadable { reason, .. } => {
                write!(f, "无法解析目标游戏目录中的数据格式记录：{reason}")
            }
        }
    }
}

/// 目标里挡着一个基底版本的同名目录：要带过去的基底版本放不进去，又不能当成同一个复用。不替玩家删，报清是哪个
/// 目录、为什么挡，以及玩家能不能在界面里处理它。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseConflict {
    /// 要带过去的基底版本（`inheritsFrom` 里的写法）。
    pub id: String,
    /// 目标里挡路的目录，`<目标游戏目录>/versions/<id>`。
    pub dir: PathBuf,
    pub reason: BaseConflictReason,
    /// 目标的实例库列不列它。不列的是启动器早先落下、没当实例用过的依赖版本目录，界面里找不到，只能到文件夹里处理。
    pub listed: bool,
    /// 目标里靠它运行、要玩家先处理的版本，与删除、改名前拦着的是同一份名单。不为空时删掉或改名它，那些版本就
    /// 启动不了。
    pub dependents: Vec<String>,
}

/// 目标里的同名目录为什么不能当成要带过去的基底复用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseConflictReason {
    /// 版本 JSON 读得懂，与要带过去的不是同一个版本。
    Differs,
    /// 目录里没有版本 JSON，多半是装到一半或复制到一半留下的。
    MissingJson,
    /// 版本 JSON 读不懂。
    UnreadableJson,
}

impl fmt::Display for BaseConflictReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BaseConflictReason::Differs => "内容不同",
            BaseConflictReason::MissingJson => "缺少版本 JSON",
            BaseConflictReason::UnreadableJson => "无法解析版本 JSON",
        })
    }
}

/// 移动前的预检结果，不写盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePreview {
    pub id: String,
    /// 实例现在所在的游戏目录。
    pub source_game_dir: PathBuf,
    /// 要移去的游戏目录（可能还不存在，执行时建）。
    pub target_game_dir: PathBuf,
    /// 两个游戏目录在同一个卷上：实例目录与备份直接改名过去，不复制。
    pub same_volume: bool,
    /// 实例目录的字节与文件数。
    pub instance_bytes: u64,
    pub instance_files: u64,
    /// 随实例带走的备份（`instances/<id>`）的字节与份数。
    pub backup_bytes: u64,
    pub backup_count: u32,
    /// 要补到目标的共用文件（库、资源、日志配置、处理器产物）的个数与字节，不含基底版本。
    pub dependency_files: u64,
    pub dependency_bytes: u64,
    /// 目标里没有、要带过去的基底版本，由近及远。
    pub bases_to_copy: Vec<String>,
    /// 目标里已有、内容相同直接用的基底版本。
    pub reused_bases: Vec<String>,
    /// 原目录里也缺的共用文件数；下次启动时由补全下载。
    pub missing_in_source: u64,
    /// 这次要写进目标盘的字节（不含余量）。
    pub required_bytes: u64,
    /// 目标盘剩余的字节。
    pub available_bytes: u64,
    /// 是否隔离。不隔离时存档、Mod 与游戏设置在原游戏目录根下和别的实例共用，不跟着走。
    pub isolated: bool,
    /// 拦着这次移动的问题；为空才能移。
    pub blockers: Vec<MoveBlocker>,
}

/// 一次移动的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRequest {
    pub id: String,
    /// 发起时实例所在的游戏目录。执行时当前目录已经不是它就报 [`MoveBlocker::SourceChanged`]。
    pub source_game_dir: PathBuf,
    pub target_game_dir: PathBuf,
}

/// 移动已经完成，但没跟过去、要提示玩家的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveFollowUp {
    /// 游玩记录没挪过去：迁移出错时下次启动再迁；原游戏目录里已经有了同名的新实例时不再迁，原账下这个名字的记录
    /// 分不清是谁的，留给新实例。
    PlayRecords(MoveFollowUpReason),
    /// 备份没全部挪过去：原备份按这次移动收在原游戏目录的 `.petalfall/moving/<token>/backups`（原因里带着路径），
    /// 没并过去之前不删。
    WorldBackups(MoveFollowUpReason),
    /// 目标游戏目录的依赖版本记录里没能去掉它：那边同名的陈旧记录会把没有实例痕迹的它当成依赖版本、不在实例库里
    /// 列出。日志停在已提交，下次启动再去。
    BaseRecord(MoveFollowUpReason),
    /// 移动留下的旧文件没删干净（路径），下次启动时再清。
    Cleanup {
        path: PathBuf,
        reason: MoveFollowUpReason,
    },
}

/// 一条跟进项的原因：种类加参数，界面按当前语言写成句子（`app/src/copy/backend-reasons.ts`）。`Display` 是简体中文的
/// 同一句，日志也用它。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveFollowUpReason {
    /// 这一步出了错。
    #[error("{cause}")]
    Failed { cause: FailureReason },
    /// 原游戏目录里已经有了同名的新实例，`path` 是它的目录。
    #[error(
        "原游戏目录中已存在同名的新实例（{path}）。该名称下的游玩记录无法区分归属，已保留在原游戏目录"
    )]
    SourceReused {
        #[serde(serialize_with = "display_path")]
        path: PathBuf,
    },
    /// 同卷：原备份还有没并进目标的。
    #[error("原备份未全部合并到目标，仍保留在 {original}{}", after_colon(cause))]
    BackupsNotMerged {
        #[serde(serialize_with = "display_path")]
        original: PathBuf,
        cause: Option<FailureReason>,
    },
    /// 跨卷：暂存里的副本还有没并进目标的，`staged` 是暂存里的备份目录。
    #[error(
        "暂存中仍有未合并到目标的备份（{staged}），原备份保留在 {original}{}",
        after_colon(cause)
    )]
    StagedBackupsNotMerged {
        #[serde(serialize_with = "display_path")]
        staged: PathBuf,
        #[serde(serialize_with = "display_path")]
        original: PathBuf,
        cause: Option<FailureReason>,
    },
    #[error("原备份未复制副本，保留在 {original}")]
    BackupsNotCopied {
        #[serde(serialize_with = "display_path")]
        original: PathBuf,
    },
    /// `target` 是目标里它的备份目录。
    #[error("目标中没有此备份（{target}），原备份保留在 {original}")]
    BackupsMissing {
        #[serde(serialize_with = "display_path")]
        target: PathBuf,
        #[serde(serialize_with = "display_path")]
        original: PathBuf,
    },
    #[error("无法访问目标中的备份（{cause}），原备份保留在 {original}")]
    BackupsUnreachable {
        cause: FailureReason,
        #[serde(serialize_with = "display_path")]
        original: PathBuf,
    },
    #[error("目标中的备份未能写入磁盘，原备份将保留到下次启动时删除：{cause}")]
    BackupsUnflushed { cause: FailureReason },
    #[error("目标中的实例未能写入磁盘，原件将保留到下次启动时删除：{cause}")]
    InstanceUnflushed { cause: FailureReason },
    #[error("目标中没有此实例，已保留原件")]
    InstanceMissing,
    #[error("无法访问目标中的实例（{cause}），已保留原件")]
    InstanceUnreachable { cause: FailureReason },
    /// 目标里没有实例，暂存里的副本不删。
    #[error("目标中没有此实例，暂存中的副本可能是唯一的一份，未删除")]
    StagedMaybeOnly,
    /// 目标看不了，暂存里的副本不删。
    #[error("无法访问目标中的实例（{cause}），未删除暂存中的副本")]
    StagedUndecided { cause: FailureReason },
    #[error("不是本次移动放入的内容，未删除")]
    NotFromMove,
}

impl From<&CoreError> for MoveFollowUpReason {
    fn from(err: &CoreError) -> Self {
        Self::Failed {
            cause: FailureReason::from(err),
        }
    }
}

fn after_colon(cause: &Option<FailureReason>) -> String {
    match cause {
        Some(cause) => format!("：{cause}"),
        None => String::new(),
    }
}

/// 一次完成的移动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveOutcome {
    pub id: String,
    pub source_game_dir: PathBuf,
    pub target_game_dir: PathBuf,
    /// 为空即全部跟过去了。
    pub follow_ups: Vec<MoveFollowUp>,
    /// 这次移动的日志编号。调用方把配置改好、落了盘，再经 [`Petalfall::confirm_instance_move`] 确认；确认之前
    /// 日志留着，进程在中间退出时启动收尾会再交出一次 [`MoveRecovery::Completed`]。
    pub token: String,
    /// 能不能去掉原游戏目录在配置里对它的引用：原目录里此后又有了同名的新实例时为假，那些引用是新实例的。执行
    /// 的结果恒为真。
    pub forget_source_refs: bool,
}

/// 启动时收尾一份中断的移动的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveRecovery {
    /// 提交前就中断了：暂存已删，实例还在原游戏目录。
    RolledBack {
        id: String,
        source_game_dir: PathBuf,
        target_game_dir: PathBuf,
    },
    /// 提交已经完成、调用方还没确认：补做了记录迁移与清理。调用方据此改配置（按
    /// [`MoveOutcome::forget_source_refs`] 决定去不去掉原游戏目录的引用），落了盘再确认。
    Completed(MoveOutcome),
    /// 调用方早已确认（配置当时已经改过），这次补完了剩下的记录迁移或残留清理，什么都不剩了。调用方不要再改配置：
    /// 原游戏目录里此后可能有了同名的新实例。
    Settled {
        id: String,
        source_game_dir: PathBuf,
        target_game_dir: PathBuf,
    },
    /// 有目录访问不到、收尾中途出错、有事没做成（残留删不掉、记录没迁上），或盘面与日志对不上不敢动（`reason` 里
    /// 带着各处路径）。日志还在的下次启动再试。
    Deferred { id: String, reason: String },
}

// ---- 执行环境 ----

/// 目标盘写完之后至少还要剩下的字节：盘写满时游戏的存档与日志都会写坏。
pub(crate) const SPACE_MARGIN: u64 = 256 * 1024 * 1024;
/// 字节进度事件的最小间隔，与下载进度的节流一致。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// 补共用文件时同时复制的文件数：资源对象是几千个小文件，每个都要落盘再读回比对，一个接一个太慢。
const DEPENDENCY_WORKERS: usize = 4;

/// 执行与启动收尾之间的门：执行占读锁（几个实例可以同时移），启动收尾占写锁。启动收尾在后台跑，这时玩家已经
/// 能点移动；不隔开的话，收尾会把正在进行的那次移动的日志当成中断的，回滚掉它的暂存甚至原件。
static MOVE_GATE: RwLock<()> = RwLock::const_new(());

/// 预检与执行里随环境而定的几项。生产全部自动判断；测试强制走跨卷的复制路径、改写目标盘的剩余空间、往复制与
/// 刷盘里注入故障。
#[derive(Clone, Default)]
pub(crate) struct MoveEnv {
    volume: VolumeMode,
    #[cfg(test)]
    available_space: Option<u64>,
    #[cfg(test)]
    fault: Option<SharedFault>,
    /// 刷盘前以要刷的目录调用；返回 Err 时这次刷盘以它失败。
    #[cfg(test)]
    flush_fault: Option<SharedFault>,
}

/// 测试注入的钩子（写后钩子见 [`CopyControl::with_fault`]）。要带进阻塞线程，所以是 `Arc` 且 `Send`。
#[cfg(test)]
type SharedFault = Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>;

/// 同卷与否怎么定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum VolumeMode {
    /// 按两个游戏目录所在的卷判断。
    #[default]
    Auto,
    /// 同卷也按跨卷复制。
    #[cfg(test)]
    CrossVolume,
}

impl MoveEnv {
    fn same_volume(&self, detected: bool) -> bool {
        match self.volume {
            VolumeMode::Auto => detected,
            #[cfg(test)]
            VolumeMode::CrossVolume => false,
        }
    }

    fn available_space(&self, detected: u64) -> u64 {
        #[cfg(test)]
        if let Some(space) = self.available_space {
            return space;
        }
        detected
    }

    fn control<'a>(
        &'a self,
        cancel: Option<&'a CancellationToken>,
        progress: &'a (dyn Fn(u64, u64) + Sync),
    ) -> CopyControl<'a> {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            return CopyControl::new(cancel, progress).with_fault(fault.as_ref());
        }
        CopyControl::new(cancel, progress)
    }

    /// 把目录刷到盘上（阻塞）。
    fn flush_dir(&self, path: &Path) -> Result<()> {
        #[cfg(test)]
        if let Some(fault) = &self.flush_fault {
            fault(path).map_err(|source| io_error(path, source))?;
        }
        flush_dir(path)
    }
}

// ---- 预检 ----

/// 预检的结论：预览交给界面，其余交给执行接着用。
struct Inspection {
    preview: MovePreview,
    plan: DependencyPlan,
    instance_dir: PathBuf,
    backups_dir: PathBuf,
}

/// 预检里在阻塞线程上做的盘点。
struct Footprint {
    instance: TreeScan,
    /// 实例名下的备份目录不在时为 `None`。
    backups: Option<TreeScan>,
    /// 拦着移动的链接，见 [`link_paths`]。
    links: Vec<PathBuf>,
    same_volume: bool,
    available: u64,
}

impl Petalfall {
    /// 预检，不写盘。源是当前游戏目录，目标可以还不存在。实例不在报 [`CoreError::VersionNotInstalled`]，目标路径
    /// 不合法或暂时连不上报 [`CoreError::InvalidGameDirectory`]，版本 JSON 坏了照实报错；拦着移动的问题全列进
    /// [`MovePreview::blockers`]，目标的数据格式记号比这一版新、读不懂也在其中。
    ///
    /// 源目录先以「使用」方式核对数据格式记号（与列实例一样，号低时把记号抬上来，这是唯一可能的写）：被更新的落樱
    /// 用过、记号读不懂时整次报 [`CoreError::GameDirDataTooNew`] 或 [`CoreError::DataFormatUnreadable`]。这是源目录
    /// 本身不能动，不是这次移动的拦截项。
    pub async fn preview_instance_move(
        &self,
        id: &str,
        target_game_dir: &Path,
    ) -> Result<MovePreview> {
        self.guard_game_dir(GuardMode::Use).await?;
        Ok(self
            .inspect_move(id, target_game_dir, &MoveEnv::default())
            .await?
            .preview)
    }

    /// 执行。请求里的源目录已经不是当前目录报 [`MoveBlocker::SourceChanged`]；再重新预检，有拦截项报
    /// [`CoreError::InstanceMoveBlocked`]（第一个）。`events` 推步骤与进度；取消看门面快照上的令牌，提交开始后
    /// 不再理会。只处理文件与记录，配置里的引用由调用方随后经 [`Petalfall::forget_moved_instance`] 改掉并落盘，
    /// 再经 [`Petalfall::confirm_instance_move`] 确认。
    ///
    /// 提交之前失败或取消时原件不动、暂存与日志删掉再报错；提交之后的记录迁移与清理失败记进
    /// [`MoveOutcome::follow_ups`]，照常返回成功。
    ///
    /// 写日志之前以「使用」方式核对目标游戏目录的数据格式记号：被拒时报 [`CoreError::GameDirDataTooNew`] 或
    /// [`CoreError::DataFormatUnreadable`]，原件不动、不留日志。源目录（当前游戏目录）在最前面同样核对一次，被拒时
    /// 同样整次报错：任务中心重试移动不经列实例，不能指望调用方已经核对过。
    pub async fn move_instance_files(
        &self,
        request: &MoveRequest,
        events: Option<EventSink>,
    ) -> Result<MoveOutcome> {
        self.move_instance_files_with(request, events, &MoveEnv::default())
            .await
    }

    /// 启动时按移动日志收尾：提交前中断的回滚，提交了的补完记录迁移与清理。读不懂的日志改名成 `.broken` 留着，
    /// 接着收下一份；一份收不了（目录访问不到、出错、盘面对不上）记为 [`MoveRecovery::Deferred`]，日志留着下次再试。
    /// 只有读不了日志目录本身才报错。
    pub async fn recover_instance_moves(&self) -> Result<Vec<MoveRecovery>> {
        let _gate = MOVE_GATE.write().await;
        let env = MoveEnv::default();
        let mut recovered = Vec::new();
        for entry in move_journal::list(self.data_dir()).await? {
            match entry {
                JournalEntry::Read(journal) => {
                    recovered.push(self.recover_move(journal, &env).await)
                }
                JournalEntry::Unreadable { path, reason } => {
                    tracing::warn!(path = %path.display(), reason, "移动日志读不懂，改名留着");
                    if let Err(err) = move_journal::quarantine(&path).await {
                        let error = error_with_causes(&err);
                        tracing::warn!(path = %path.display(), %error, "读不懂的移动日志改名失败");
                    }
                }
            }
        }
        Ok(recovered)
    }

    /// 调用方把移动后的配置改好、落了盘之后确认（`token` 即 [`MoveOutcome::token`]）：记下已确认；记录收拾完了、
    /// 旧目录与暂存也都不在了就删掉日志，否则写回日志，留给启动收尾接着做。`token` 不是移动日志的编号（带路径
    /// 分隔符之类）报错；日志已经不在算成功（重复确认）。与执行一样占门的读那一侧：启动收尾正在改日志时等它。
    pub async fn confirm_instance_move(&self, token: &str) -> Result<()> {
        let _gate = MOVE_GATE.read().await;
        let Some(mut journal) = move_journal::read(self.data_dir(), token).await? else {
            return Ok(());
        };
        journal.config_done = true;
        let mut leftovers = path_exists(&journal.old_dir).await?;
        if let Some(staging) = &journal.staging_dir {
            leftovers |= path_exists(staging).await?;
        }
        if journal.stage == MoveStage::Settled && !leftovers {
            move_journal::remove(self.data_dir(), token).await
        } else {
            move_journal::write(self.data_dir(), &journal).await
        }
    }

    async fn inspect_move(&self, id: &str, target: &Path, env: &MoveEnv) -> Result<Inspection> {
        let target = validate_game_dir(&target.to_string_lossy())?;
        // 预检不写盘，只判断；目标还不在照常往下，执行时建好目录再以「使用」方式核对一次。暂时连不上整次报错。
        let data_format = match self.guard_game_dir_at(&target, GuardMode::Inspect).await? {
            GameDirCheck::TooNew {
                path,
                found,
                supported,
                written_by,
            } => Some(MoveBlocker::DataTooNew {
                path,
                found,
                supported,
                written_by,
            }),
            GameDirCheck::Unreadable { path, reason } => {
                Some(MoveBlocker::DataFormatUnreadable { path, reason })
            }
            GameDirCheck::Absent | GameDirCheck::Ready => None,
        };
        let source = self.game_dir().to_path_buf();
        let instance_dir = self.existing_instance_dir(id).await?;
        // Windows 上大小写不同的 id 也打得开目录；照它改名会改掉实例名的大小写，记录与备份也就对不上了。
        if !has_entry_named(&source.join(VERSIONS_DIR), id).await? {
            return Err(CoreError::VersionNotInstalled { id: id.to_owned() });
        }
        let backups_dir = instance_backups_dir_in(&source, id);
        let footprint = tokio::task::spawn_blocking({
            let (id, instance_dir, backups_dir, source, target) = (
                id.to_owned(),
                instance_dir.clone(),
                backups_dir.clone(),
                source.clone(),
                target.clone(),
            );
            move || take_footprint(&id, &instance_dir, &backups_dir, &source, &target)
        });
        let plan = plan_dependencies(&source, &target, id, self.runtime()).await?;
        let dependents = blocking_dependents(&source, &discover_versions(&source).await?, id).await;
        let name_taken = name_taken(&target, id).await?;
        let isolated = self.resolve_working_dir(id).await?.isolated;
        let pending = move_journal::is_held(self.data_dir(), id, &source, &target).await?;
        let indexed_backups = self.instance_backup_count(id).await;
        let footprint = footprint.await??;

        let backup_count = match indexed_backups {
            Ok(count) => count,
            Err(CoreError::Instance(InstanceError::BackupIndexInvalid { path, reason })) => {
                // 清单读不懂只影响这个数字，同删除预览：改数盘上的备份文件，不让移动对话框打不开。
                tracing::warn!(id, path = %path.display(), reason, "备份清单读不懂，移动预检改数盘上的备份文件");
                footprint.backups.as_ref().map_or(0, count_backup_files)
            }
            Err(err) => return Err(err),
        };
        let same_volume = env.same_volume(footprint.same_volume);
        let available_bytes = env.available_space(footprint.available);
        let backup_bytes = footprint
            .backups
            .as_ref()
            .map_or(0, |scan| scan.total_bytes);
        let dependency_bytes = plan.files.iter().map(|file| file.size).sum();
        let required_bytes = plan.total_bytes()
            + if same_volume {
                0
            } else {
                footprint.instance.total_bytes + backup_bytes
            };

        let same_dir = lexical_key(&source) == lexical_key(&target);
        let mut blockers = Vec::new();
        // 目标目录整个不能写，排在最前：执行时报的是第一个拦截项。
        blockers.extend(data_format);
        if same_dir {
            blockers.push(MoveBlocker::SameDirectory);
        }
        if is_within(&target, &instance_dir) {
            blockers.push(MoveBlocker::TargetInsideSource);
        }
        // 目标就是源时，「同名」的正是它自己，再报一遍只会让人困惑。
        if name_taken && !same_dir {
            blockers.push(MoveBlocker::NameTaken);
        }
        if !dependents.is_empty() {
            blockers.push(MoveBlocker::HasDependents(dependents));
        }
        if !footprint.links.is_empty() {
            blockers.push(MoveBlocker::Links(footprint.links));
        }
        if !plan.conflicting_bases.is_empty() {
            blockers.push(MoveBlocker::BaseConflict(plan.conflicting_bases.clone()));
        }
        let needed = required_bytes.saturating_add(SPACE_MARGIN);
        if available_bytes < needed {
            blockers.push(MoveBlocker::InsufficientSpace {
                needed,
                available: available_bytes,
            });
        }
        if pending {
            blockers.push(MoveBlocker::Pending);
        }

        let preview = MovePreview {
            id: id.to_owned(),
            source_game_dir: source,
            target_game_dir: target,
            same_volume,
            instance_bytes: footprint.instance.total_bytes,
            instance_files: footprint.instance.files.len() as u64,
            backup_bytes,
            backup_count,
            dependency_files: plan.file_count(),
            dependency_bytes,
            bases_to_copy: plan.bases.iter().map(|base| base.id.clone()).collect(),
            reused_bases: plan.reused_bases.clone(),
            missing_in_source: plan.missing_in_source,
            required_bytes,
            available_bytes,
            isolated,
            blockers,
        };
        Ok(Inspection {
            preview,
            plan,
            instance_dir,
            backups_dir,
        })
    }
}

fn take_footprint(
    id: &str,
    instance_dir: &Path,
    backups_dir: &Path,
    source: &Path,
    target: &Path,
) -> Result<Footprint> {
    let instance = scan_tree(instance_dir)?;
    let backups = scan_if_present(backups_dir)?;
    let links = link_paths(
        id,
        &instance,
        backups.as_ref(),
        source,
        instance_dir,
        backups_dir,
    )?;
    Ok(Footprint {
        instance,
        backups,
        links,
        same_volume: same_volume(source, target)?,
        available: available_space(target)?,
    })
}

/// 目标里有没有同名（不分大小写）的版本目录，含点开头之外的隐藏依赖版本目录；同名的文件或链接也算占着。
async fn name_taken(target: &Path, id: &str) -> Result<bool> {
    let key = id.to_lowercase();
    if list_version_dirs(target)
        .await?
        .is_some_and(|names| names.iter().any(|name| name.to_lowercase() == key))
    {
        return Ok(true);
    }
    path_exists(&target.join(VERSIONS_DIR).join(id)).await
}

/// `dir` 下有没有名字一字不差（大小写也算）的一项，目录、文件、链接都算；`dir` 不存在为没有。
async fn has_entry_named(dir: &Path, name: &str) -> Result<bool> {
    let mut read = match tokio::fs::read_dir(dir).await {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io_error(dir, source)),
    };
    while let Some(entry) = read
        .next_entry()
        .await
        .map_err(|source| io_error(dir, source))?
    {
        if entry.file_name() == name {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 实例目录里的链接（相对实例目录，实例目录本身是链接时记作实例 id），加上备份目录里的链接（相对游戏目录，以
/// `.petalfall/backups/...` 开头，与实例目录里的区分开；备份目录本身是链接时就是这个前缀）。启动前建的共用截图联接
/// 不算：跨卷时不复制它，同卷提交时先把它收起来。阻塞函数。
fn link_paths(
    id: &str,
    instance: &TreeScan,
    backups: Option<&TreeScan>,
    source: &Path,
    instance_dir: &Path,
    backups_dir: &Path,
) -> Result<Vec<PathBuf>> {
    let shared_screenshots = is_shared_screenshots_link(source, instance_dir)?;
    // 空的相对路径是根目录本身；`join("")` 会多出一个末尾分隔符，所以单独处理。
    let mut links: Vec<PathBuf> = instance
        .links
        .iter()
        .filter(|rel| !(shared_screenshots && rel.as_path() == Path::new(SCREENSHOTS_DIR)))
        .map(|rel| {
            if rel.as_os_str().is_empty() {
                PathBuf::from(id)
            } else {
                rel.clone()
            }
        })
        .collect();
    if let Some(scan) = backups {
        let prefix = backups_dir.strip_prefix(source).unwrap_or(backups_dir);
        links.extend(scan.links.iter().map(|rel| {
            if rel.as_os_str().is_empty() {
                prefix.to_path_buf()
            } else {
                prefix.join(rel)
            }
        }));
    }
    Ok(links)
}

/// 备份目录（`instances/<id>`）下各存档目录里按文件名认得出的备份文件数，不读清单。
fn count_backup_files(scan: &TreeScan) -> u32 {
    scan.files
        .iter()
        .filter(|file| {
            let mut parts = file.rel.components();
            matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(Component::Normal(_)), Some(Component::Normal(name)), None)
                    if name.to_str().is_some_and(is_backup_file_name)
            )
        })
        .count() as u32
}

/// 路径按字面规整成可比较的键：盘符与各段不分大小写，`/` 与 `\` 一样，去掉 `.`、按 `..` 回退一级、去掉末尾分隔符。
/// 不走 `canonicalize`：目标可能还不存在。
fn lexical_key(path: &Path) -> String {
    let mut prefix = String::new();
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => {
                prefix = match p.kind() {
                    Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                        format!("{}:", char::from(drive).to_ascii_lowercase())
                    }
                    _ => p.as_os_str().to_string_lossy().to_lowercase(),
                }
            }
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().to_lowercase()),
        }
    }
    format!("{prefix}\\{}", parts.join("\\"))
}

/// `path` 是不是 `dir` 本身或在它里面（[`lexical_key`] 口径）。
fn is_within(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (lexical_key(path), lexical_key(dir));
    path == dir || path.starts_with(&format!("{}\\", dir.trim_end_matches('\\')))
}

fn scan_if_present(dir: &Path) -> Result<Option<TreeScan>> {
    if path_exists_blocking(dir)? {
        Ok(Some(scan_tree(dir)?))
    } else {
        Ok(None)
    }
}

/// 路径上有没有东西（不跟随链接：悬空的链接也算有）。
fn path_exists_blocking(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

async fn path_exists(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

#[cfg(test)]
mod tests;
